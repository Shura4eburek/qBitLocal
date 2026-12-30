//! Outgoing shares: import of a file/folder as a collection, the provider-side gate
//! (pause/stop/modified-source checks, upload statistics) and the invite of a share.
//!
//! Layout of a share: a `HashSeq` collection whose names are relative paths with `/`.
//! The top-level component is always the file or folder name, so a single file is a
//! collection of one item (`movie.mkv`) and a folder is `Photos/a/b.jpg`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

use iroh::EndpointId;
use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh_blobs::api::Store as BlobStore;
use iroh_blobs::api::TempTag;
use iroh_blobs::api::blobs::{AddPathOptions, BlobStatus};
use iroh_blobs::api::proto::{AddProgressItem, ImportMode};
use iroh_blobs::format::collection::Collection;
use iroh_blobs::hashseq::HashSeq;
use iroh_blobs::provider::events::{
    AbortReason, ConnectMode, EventMask, EventSender, ObserveMode, ProviderMessage, RequestMode,
    ThrottleMode,
};
use iroh_blobs::{BlobFormat, Hash};
use n0_future::StreamExt;
use serde::{Deserialize, Serialize};

use crate::events::{CoreEvent, EventBus, PeerInfo, PeerState, ProgressBatcher, ProgressItem, TransferKind};
use crate::hello::{Hello, Reply};
use crate::limits::{Admit, Gate};
use crate::invite::InviteV1;
use crate::invite_file::{FileListV1, InviteFile};
use crate::store::{ShareRecord, ShareState, Store};
use crate::{CoreError, Node, Result, blocking, id_from_hex, id_to_hex, ierr, now_secs, run_db};

/// How often the sources of a share are re-checked while it is being served.
const RECHECK_EVERY: Duration = Duration::from_secs(10);
const PERSIST_EVERY: Duration = Duration::from_secs(5);
const MANIFEST_DIR: &str = "share-manifests";
/// A receiver without traffic for this long is shown as idle.
const PEER_IDLE_AFTER: Duration = Duration::from_secs(10);

pub(crate) fn share_tag(id: &[u8; 32]) -> String {
    format!("qbl/share/{}", id_to_hex(id))
}

pub(crate) fn seed_tag(id: &[u8; 32]) -> String {
    format!("qbl/seed/{}", id_to_hex(id))
}

/// A source file with the data needed to notice that it changed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct FileStamp {
    /// Name inside the collection.
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ns: u128,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    files: Vec<FileStamp>,
}

fn mtime_ns(md: &fs::Metadata) -> u128 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or_default()
}

fn stamp(name: String, path: PathBuf, md: &fs::Metadata) -> FileStamp {
    FileStamp {
        name,
        path,
        size: md.len(),
        mtime_ns: mtime_ns(md),
    }
}

pub(crate) struct Scan {
    pub name: String,
    pub files: Vec<FileStamp>,
}

fn bad_name(path: &Path) -> CoreError {
    CoreError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        format!("name is not valid UTF-8: {}", path.display()),
    ))
}

/// Lists the files of `path` (blocking).
pub(crate) fn scan_path(path: &Path) -> Result<Scan> {
    let md = fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => CoreError::NotFound(path.display().to_string()),
        _ => CoreError::Io(e),
    })?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| bad_name(path))?
        .to_owned();
    let mut files = Vec::new();
    if md.is_file() {
        files.push(stamp(name.clone(), path.to_path_buf(), &md));
    } else if md.is_dir() {
        walk(path, &name, &mut files)?;
        files.sort_by(|a, b| a.name.cmp(&b.name));
    } else {
        return Err(CoreError::NotFound(format!(
            "not a file or folder: {}",
            path.display()
        )));
    }
    Ok(Scan { name, files })
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<FileStamp>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_name = entry.file_name();
        let file_name = file_name.to_str().ok_or_else(|| bad_name(&path))?;
        // Symlinks are skipped: they can point out of the folder or form loops.
        let ty = entry.file_type()?;
        let name = format!("{prefix}/{file_name}");
        if ty.is_dir() {
            walk(&path, &name, out)?;
        } else if ty.is_file() {
            let md = entry.metadata()?;
            out.push(stamp(name, path, &md));
        }
    }
    Ok(())
}

/// `Err(reason)` if a channel blob's source file disappeared, changed, or became a symlink (blocking).
pub(crate) fn check_blob_stamp(s: &FileStamp) -> std::result::Result<(), String> {
    match fs::symlink_metadata(&s.path) {
        Ok(md) if md.file_type().is_symlink() => {
            Err(format!("source file is a symlink: {}", s.name))
        }
        Ok(md) if md.is_file() && md.len() == s.size && mtime_ns(&md) == s.mtime_ns => Ok(()),
        Ok(_) => Err(format!("source file was modified: {}", s.name)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("source file was removed: {}", s.name))
        }
        Err(e) => Err(format!("source file is unreadable: {}: {e}", s.name)),
    }
}

/// `Err(reason)` if a source file disappeared or changed (blocking).
pub(crate) fn check_stamps(stamps: &[FileStamp]) -> std::result::Result<(), String> {
    for s in stamps {
        match fs::metadata(&s.path) {
            Ok(md) if md.len() == s.size && mtime_ns(&md) == s.mtime_ns => {}
            Ok(_) => return Err(format!("source file was modified: {}", s.name)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!("source file was removed: {}", s.name));
            }
            Err(e) => return Err(format!("source file is unreadable: {}: {e}", s.name)),
        }
    }
    Ok(())
}

/// Imports files without copying (`TryReference`) and stores them as a collection.
/// The returned temp tag protects the collection (and so its files) until it is tagged.
/// `progress` receives the number of bytes hashed so far.
pub(crate) async fn import_collection(
    store: &BlobStore,
    items: &[FileStamp],
    progress: impl Fn(u64),
) -> Result<TempTag> {
    let batch = store.blobs().batch().await.map_err(ierr)?;
    let mut tags = Vec::with_capacity(items.len());
    let mut entries = Vec::with_capacity(items.len());
    let mut base = 0u64;
    for item in items {
        let mut stream = batch
            .add_path_with_opts(AddPathOptions {
                path: item.path.clone(),
                format: BlobFormat::Raw,
                mode: ImportMode::TryReference,
            })
            .stream()
            .await;
        let mut done = None;
        while let Some(update) = stream.next().await {
            match update {
                AddProgressItem::OutboardProgress(offset) => progress(base + offset),
                AddProgressItem::Done(tt) => done = Some(tt),
                AddProgressItem::Error(e) => return Err(CoreError::Io(e)),
                _ => {}
            }
        }
        let tt = done.ok_or_else(|| CoreError::Internal("import ended without result".into()))?;
        entries.push((item.name.clone(), tt.hash()));
        tags.push(tt);
        base += item.size;
        progress(base);
    }
    let collection: Collection = entries.into_iter().collect();
    collection.store(store).await.map_err(ierr)
}

/// Hashes of the hash sequence of `root` (meta blob and files).
pub(crate) async fn load_members(store: &BlobStore, root: Hash) -> Result<HashSet<Hash>> {
    let bytes = store.blobs().get_bytes(root).await.map_err(ierr)?;
    let seq = HashSeq::try_from(bytes).map_err(ierr)?;
    Ok(seq.iter().collect())
}

/// A receiver of a share as seen by the provider.
pub(crate) struct SharePeer {
    pub id: EndpointId,
    /// Bytes per second.
    pub up_rate: u64,
    pub state: PeerState,
    /// 0.0..=1.0: what the peer had when it said hello plus what we sent since.
    pub progress: Option<f32>,
}

/// Blob protocol handler that remembers connections so that idle ones can be closed.
#[derive(Clone)]
pub(crate) struct BlobsGate {
    pub store: BlobStore,
    pub events: EventSender,
    pub provider: Arc<Provider>,
}

impl std::fmt::Debug for BlobsGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BlobsGate")
    }
}

impl ProtocolHandler for BlobsGate {
    async fn accept(&self, conn: Connection) -> std::result::Result<(), AcceptError> {
        let id = conn.stable_id() as u64;
        self.provider.track(id, conn.clone());
        // A peer that asked for a share we are still downloading gets our partial copy.
        let store = self
            .provider
            .store_for(&conn.remote_id())
            .unwrap_or_else(|| self.store.clone());
        iroh_blobs::provider::handle_connection(conn, store, self.events.clone()).await;
        self.provider.untrack(id);
        Ok(())
    }
}

pub(crate) fn state_name(state: &ShareState) -> (&'static str, Option<String>) {
    match state {
        ShareState::Preparing { .. } => ("Preparing", None),
        ShareState::Active => ("Active", None),
        ShareState::Paused => ("Paused", None),
        ShareState::Stopped => ("Stopped", None),
        ShareState::Error { reason } => ("Error", Some(reason.clone())),
    }
}

struct Live {
    rec: ShareRecord,
    stamps: Vec<FileStamp>,
    /// Seeds (completed downloads) are served but have no record in the database.
    persist: bool,
    last_check: Instant,
    last_uploaded: u64,
    last_tick: Instant,
    last_persist: Instant,
    rate: u64,
    dirty: bool,
}

/// A blob connection of a receiver.
/// How long a measured round-trip time is shown without a fresh measurement.
const RTT_TTL: Duration = Duration::from_secs(30 * 60);

/// Round-trip time of the selected path of a connection, in ms.
pub(crate) fn conn_rtt(conn: &Connection) -> Option<u32> {
    conn.paths()
        .iter()
        .find(|p| p.is_selected())
        .map(|p| p.rtt().as_millis().min(u128::from(u32::MAX)) as u32)
}

struct Conn {
    peer: Option<EndpointId>,
    /// Kept to close the connection when it idles (set by [`BlobsGate`]).
    handle: Option<Connection>,
    last_active: Instant,
    sent: u64,
    last_sent: u64,
    rate: u64,
}

impl Conn {
    fn new(peer: Option<EndpointId>) -> Self {
        Self {
            peer,
            handle: None,
            last_active: Instant::now(),
            sent: 0,
            last_sent: 0,
            rate: 0,
        }
    }
}

/// Limits from the settings (hot-updated).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ConnLimits {
    /// 0 = unlimited.
    pub max_connections_total: u32,
    /// 0 = unlimited.
    pub max_peers_per_share: u32,
    pub idle_disconnect: Duration,
}

impl Default for ConnLimits {
    fn default() -> Self {
        Self {
            max_connections_total: 0,
            max_peers_per_share: 0,
            idle_disconnect: Duration::from_secs(5 * 60),
        }
    }
}

/// State of a raw blob served to one update channel.
#[derive(Default)]
struct ChannelBlob {
    /// Stored in `FsStore` as a current document (no external file stamp needed).
    doc: bool,
    /// External file imported by reference, checked periodically.
    file: Option<(FileStamp, Instant)>,
}

/// A raw blob served to the members of update channels.
struct Provided {
    /// Channel rooms (`RoomSecret::channel_room`) that serve it.
    channels: HashMap<[u8; 16], ChannelBlob>,
}

/// Whether a peer is online in a channel room.
pub(crate) type OnlineCheck = Box<dyn Fn(&[u8; 16], &EndpointId) -> bool + Send + Sync>;

/// Outcome of a blob request check.
enum Verdict {
    Serve,
    Denied,
    Busy,
}

#[derive(Default)]
struct State {
    shares: HashMap<Hash, Live>,
    /// Meta blob / file hash -> root of the share it belongs to.
    members: HashMap<Hash, Hash>,
    /// (connection, request) -> root.
    requests: HashMap<(u64, u64), Hash>,
    conns: HashMap<u64, Conn>,
    gate: Gate,
    /// Nicknames learned through `qbl/hello`.
    nicknames: HashMap<EndpointId, String>,
    /// Last measured round-trip time of peers (ms) and when.
    rtts: HashMap<EndpointId, (u32, Instant)>,
    limits: ConnLimits,
    nickname: String,
    /// Downloads in progress served to the swarm from their own store.
    partial: HashMap<Hash, BlobStore>,
    /// The share each peer asked about last (routes its blob connection).
    /// Share each peer asked about; `None` once it asked about several (its blob
    /// connection is then served from the main store only).
    hello_root: HashMap<EndpointId, Option<Hash>>,
    /// Shares we stopped as the original sender (proof for late seeds).
    stopped: HashSet<Hash>,
    /// Bytes sent per (peer, share).
    sent_by: HashMap<(EndpointId, Hash), u64>,
    /// Raw blobs of update channels (specs/003-channel-docs-blobs research R4).
    provided: HashMap<Hash, Provided>,
    /// (bytes the peer had at hello, `sent_by` at that moment).
    peer_base: HashMap<(EndpointId, Hash), (u64, u64)>,
}

impl State {
    /// Distinct peers with an open connection that requested `root`.
    fn active_peers(&self, root: Hash) -> HashSet<EndpointId> {
        self.requests
            .iter()
            .filter(|(_, r)| **r == root)
            .filter_map(|((conn, _), _)| self.conns.get(conn).and_then(|c| c.peer))
            .collect()
    }
}

/// Provider-side state: which hashes may be served, upload counters.
pub(crate) struct Provider {
    state: Mutex<State>,
    persist_lock: tokio::sync::Mutex<()>,
    db: Arc<Store>,
    bus: EventBus,
    progress: ProgressBatcher,
    /// Global upload limit, applied on every chunk the provider sends.
    pub(crate) upload: Arc<crate::limits::RateLimiter>,
    /// Set by the node once the rooms exist.
    online: std::sync::OnceLock<OnlineCheck>,
}

impl Provider {
    pub(crate) fn new(db: Arc<Store>, bus: EventBus, progress: ProgressBatcher) -> Self {
        Self {
            state: Mutex::new(State::default()),
            persist_lock: tokio::sync::Mutex::new(()),
            db,
            bus,
            progress,
            upload: Arc::default(),
            online: std::sync::OnceLock::new(),
        }
    }

    pub(crate) fn set_online_check(&self, check: OnlineCheck) {
        let _ = self.online.set(check);
    }

    /// Serves `hash` to the online members of the channel room `channel`. `file` = the
    /// source of a blob imported by reference (re-checked before serving); `None` = a
    /// current document stored in `FsStore`.
    pub(crate) fn provide_blob(&self, hash: Hash, channel: [u8; 16], file: Option<(PathBuf, u64, u128)>) {
        let mut st = self.lock();
        let p = st.provided.entry(hash).or_insert_with(|| Provided {
            channels: HashMap::new(),
        });
        let entry = p.channels.entry(channel).or_default();
        match file {
            None => entry.doc = true,
            Some((path, size, mtime_ns)) => {
                entry.file = Some((
                    FileStamp {
                        name: path.to_string_lossy().into_owned(),
                        path,
                        size,
                        mtime_ns,
                    },
                    Instant::now(),
                ));
            }
        }
    }

    /// Whether any channel on this node still serves `hash`.
    pub(crate) fn has_provided_blob(&self, hash: &Hash) -> bool {
        self.lock().provided.contains_key(hash)
    }

    /// Total bytes sent to any peer for `hash` (tests: verify resume did not re-fetch).
    pub(crate) fn sent_bytes_of(&self, hash: Hash) -> u64 {
        self.lock()
            .sent_by
            .iter()
            .filter(|((_, r), _)| *r == hash)
            .map(|(_, v)| *v)
            .sum()
    }

    /// Stops serving `hash` as a document of `channel`.
    pub(crate) fn unprovide_doc_blob(&self, hash: &Hash, channel: &[u8; 16]) {
        self.unprovide_channel_part(hash, channel, true);
    }

    /// Stops serving `hash` as a file of `channel`.
    pub(crate) fn unprovide_file_blob(&self, hash: &Hash, channel: &[u8; 16]) {
        self.unprovide_channel_part(hash, channel, false);
    }

    fn unprovide_channel_part(&self, hash: &Hash, channel: &[u8; 16], is_doc: bool) {
        let mut st = self.lock();
        let empty = if let Some(p) = st.provided.get_mut(hash) {
            if let Some(entry) = p.channels.get_mut(channel) {
                if is_doc {
                    entry.doc = false;
                } else {
                    entry.file = None;
                }
                if !entry.doc && entry.file.is_none() {
                    p.channels.remove(channel);
                }
            }
            p.channels.is_empty()
        } else {
            false
        };
        if empty {
            st.provided.remove(hash);
            st.gate.forget_share(*hash);
        }
    }

    /// A request for a channel blob: the peer must be online in one of its channels.
    async fn authorize_channel(&self, conn: u64, request: u64, hash: Hash) -> Verdict {
        struct Entry {
            channel: [u8; 16],
            doc: bool,
            file: Option<(FileStamp, bool)>,
        }
        let (peer, entries) = {
            let st = self.lock();
            let peer = st.conns.get(&conn).and_then(|c| c.peer);
            let Some(p) = st.provided.get(&hash) else {
                return Verdict::Denied;
            };
            let entries: Vec<Entry> = p
                .channels
                .iter()
                .map(|(c, b)| Entry {
                    channel: *c,
                    doc: b.doc,
                    file: b.file.as_ref().map(|(f, at)| (f.clone(), at.elapsed() >= RECHECK_EVERY)),
                })
                .collect();
            (peer, entries)
        };
        let Some(peer) = peer else { return Verdict::Denied };
        let Some(online) = self.online.get() else { return Verdict::Denied };
        let online_entries: Vec<_> = entries.into_iter().filter(|e| online(&e.channel, &peer)).collect();
        if online_entries.is_empty() {
            return Verdict::Denied;
        }
        let has_doc = online_entries.iter().any(|e| e.doc);
        let mut valid_channels: Vec<[u8; 16]> = Vec::new();
        if has_doc {
            valid_channels.extend(online_entries.into_iter().map(|e| e.channel));
        } else {
            let mut to_check = Vec::new();
            {
                let mut st = self.lock();
                if let Some(p) = st.provided.get_mut(&hash) {
                    for e in online_entries {
                        match e.file {
                            Some((stamp, true)) => {
                                if let Some((_, at)) = p.channels.get_mut(&e.channel).and_then(|b| b.file.as_mut()) {
                                    *at = Instant::now();
                                }
                                to_check.push((e.channel, stamp));
                            }
                            Some((_, false)) => valid_channels.push(e.channel),
                            None => {}
                        }
                    }
                }
            }
            for (c, stamp) in to_check {
                let verdict = blocking(move || Ok(check_blob_stamp(&stamp)))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                match verdict {
                    Ok(()) => valid_channels.push(c),
                    Err(reason) => {
                        tracing::info!(%hash, reason, "blob.source.changed");
                        self.unprovide_file_blob(&hash, &c);
                    }
                }
            }
        }
        if valid_channels.is_empty() {
            return Verdict::Denied;
        }
        let mut st = self.lock();
        let still_served = st
            .provided
            .get(&hash)
            .is_some_and(|p| valid_channels.iter().any(|c| p.channels.contains_key(c)));
        if !still_served {
            return Verdict::Denied;
        }
        let active = st.active_peers(hash);
        let max = st.limits.max_peers_per_share;
        if !st.gate.may_request(hash, peer, &active, max, Instant::now()) {
            return Verdict::Busy;
        }
        st.gate.activated(hash, peer);
        if let Some(c) = st.conns.get_mut(&conn) {
            c.last_active = Instant::now();
        }
        st.requests.insert((conn, request), hash);
        Verdict::Serve
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Provider hooks of iroh-blobs: only hashes of served shares are answered.
    pub(crate) fn spawn_events(self: &Arc<Self>) -> EventSender {
        let mask = EventMask {
            connected: ConnectMode::Intercept,
            get: RequestMode::Intercept,
            get_many: RequestMode::Disabled,
            push: RequestMode::Disabled,
            observe: ObserveMode::Disabled,
            throttle: ThrottleMode::Intercept,
        };
        let (tx, mut rx) = EventSender::channel(256, mask);
        let this = self.clone();
        // Ends when the blobs protocol (the sender side) is dropped.
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                match msg {
                    ProviderMessage::ClientConnected(m) => {
                        let admitted = this.on_connected(m.connection_id, m.endpoint_id);
                        let answer = if admitted { Ok(()) } else { Err(AbortReason::RateLimited) };
                        m.tx.send(answer).await.ok();
                    }
                    ProviderMessage::ConnectionClosed(m) => {
                        let mut st = this.lock();
                        st.conns.remove(&m.connection_id);
                        st.requests.retain(|(conn, _), _| *conn != m.connection_id);
                    }
                    ProviderMessage::GetRequestReceived(m) => {
                        let this = this.clone();
                        tokio::spawn(async move {
                            let verdict = this
                                .authorize(m.connection_id, m.request_id, m.request.hash)
                                .await;
                            let answer = match verdict {
                                Verdict::Serve => Ok(()),
                                Verdict::Denied => Err(AbortReason::Permission),
                                Verdict::Busy => Err(AbortReason::RateLimited),
                            };
                            m.tx.send(answer).await.ok();
                        });
                    }
                    ProviderMessage::Throttle(m) => {
                        this.on_sent(m.connection_id, m.request_id, m.size);
                        if this.upload.rate() == 0 {
                            m.tx.send(Ok(())).await.ok();
                        } else {
                            let limiter = this.upload.clone();
                            tokio::spawn(async move {
                                limiter.acquire(m.size).await;
                                m.tx.send(Ok(())).await.ok();
                            });
                        }
                    }
                    _ => {}
                }
            }
        });
        tx
    }

    pub(crate) fn set_limits(&self, limits: ConnLimits) {
        self.lock().limits = limits;
    }

    pub(crate) fn set_nickname(&self, nickname: &str) {
        self.lock().nickname = nickname.to_owned();
    }

    /// Serves the partial copy of a download in progress to the swarm.
    pub(crate) fn serve_partial(&self, root: &[u8; 32], store: BlobStore) {
        self.lock().partial.insert(Hash::from_bytes(*root), store);
    }

    pub(crate) fn unserve_partial(&self, root: &[u8; 32]) {
        let root = Hash::from_bytes(*root);
        let mut st = self.lock();
        st.partial.remove(&root);
        if !st.shares.contains_key(&root) {
            st.sent_by.retain(|(_, r), _| *r != root);
            st.peer_base.retain(|(_, r), _| *r != root);
        }
    }

    /// Store for the blob connection of `peer`: the partial copy when the share it asked
    /// about is a download in progress here (and not served completely).
    fn store_for(&self, peer: &EndpointId) -> Option<BlobStore> {
        let st = self.lock();
        let root = st.hello_root.get(peer)?.as_ref()?;
        if st.shares.contains_key(root) {
            return None;
        }
        st.partial.get(root).cloned()
    }

    /// Roots we serve completely (active shares and seeds) or partially.
    pub(crate) fn served_roots(&self) -> Vec<[u8; 32]> {
        let st = self.lock();
        st.shares
            .iter()
            .filter(|(_, l)| l.rec.state == ShareState::Active)
            .map(|(h, _)| *h.as_bytes())
            .chain(st.partial.keys().map(|h| *h.as_bytes()))
            .collect()
    }

    /// We stopped `root` as its original sender.
    pub(crate) fn is_stopped(&self, root: &[u8; 32]) -> bool {
        self.lock().stopped.contains(&Hash::from_bytes(*root))
    }

    pub(crate) fn mark_stopped(&self, root: &[u8; 32]) {
        self.lock().stopped.insert(Hash::from_bytes(*root));
    }

    pub(crate) fn nickname_of(&self, peer: &EndpointId) -> Option<String> {
        self.lock().nicknames.get(peer).cloned()
    }

    /// Remembers the round-trip time of a connection to `peer` (hello exchanges).
    pub(crate) fn record_rtt(&self, peer: EndpointId, conn: &Connection) {
        if let Some(ms) = conn_rtt(conn) {
            self.lock().rtts.insert(peer, (ms, Instant::now()));
        }
    }

    pub(crate) fn set_rtt(&self, peer: EndpointId, ms: u32) {
        self.lock().rtts.insert(peer, (ms, Instant::now()));
    }

    /// Round-trip time to `peer`: from a live blob connection, else the last measured one
    /// (forgotten after [`RTT_TTL`]).
    pub(crate) fn rtt_of(&self, peer: &EndpointId) -> Option<u32> {
        let st = self.lock();
        st.conns
            .values()
            .filter(|c| c.peer.as_ref() == Some(peer))
            .find_map(|c| c.handle.as_ref().and_then(conn_rtt))
            .or_else(|| {
                st.rtts
                    .get(peer)
                    .filter(|(_, at)| at.elapsed() < RTT_TTL)
                    .map(|(ms, _)| *ms)
            })
    }

    pub(crate) fn remember_nickname(&self, peer: EndpointId, nickname: &str) {
        let nick: String = nickname.chars().take(64).collect();
        self.lock().nicknames.insert(peer, nick);
    }

    /// Global connection limit: a peer that is already connected may open more.
    fn on_connected(&self, conn: u64, peer: Option<EndpointId>) -> bool {
        let mut st = self.lock();
        let max = st.limits.max_connections_total;
        if max > 0 {
            // The entry of this very connection may exist already (see `track`).
            let others: HashSet<EndpointId> = st
                .conns
                .iter()
                .filter(|(id, _)| **id != conn)
                .filter_map(|(_, c)| c.peer)
                .filter(|p| Some(*p) != peer)
                .collect();
            let known = peer.is_some_and(|p| {
                st.conns
                    .iter()
                    .any(|(id, c)| *id != conn && c.peer == Some(p))
            });
            if !known && others.len() >= max as usize {
                return false;
            }
        }
        let handle = st.conns.remove(&conn).and_then(|c| c.handle);
        let mut entry = Conn::new(peer);
        entry.handle = handle;
        st.conns.insert(conn, entry);
        true
    }

    /// `qbl/hello` from `peer`.
    pub(crate) fn on_hello(&self, peer: EndpointId, hello: &Hello) -> Reply {
        self.remember_nickname(peer, &hello.nickname);
        let mut st = self.lock();
        let nickname = st.nickname.clone();
        let Some(root) = hello.root.map(Hash::from_bytes) else {
            return Reply::Welcome { nickname };
        };
        let served = st
            .shares
            .get(&root)
            .is_some_and(|l| l.rec.state == ShareState::Active)
            || st.partial.contains_key(&root);
        if hello.probe {
            return if served {
                Reply::Welcome { nickname }
            } else {
                Reply::NotServed { nickname }
            };
        }
        // One blob connection per peer carries every request: a partial store can only
        // be used while the peer wants nothing else from us.
        st.hello_root
            .entry(peer)
            .and_modify(|r| {
                if *r != Some(root) {
                    *r = None;
                }
            })
            .or_insert(Some(root));
        let sent = st.sent_by.get(&(peer, root)).copied().unwrap_or(0);
        st.peer_base.insert((peer, root), (hello.have, sent));
        if !served {
            return Reply::NotServed { nickname };
        }
        let active = st.active_peers(root);
        let max = st.limits.max_peers_per_share;
        match st.gate.admit(root, peer, &active, max, Instant::now()) {
            Admit::Welcome => Reply::Welcome { nickname },
            Admit::Busy(queue_pos) => Reply::Busy { nickname, queue_pos },
        }
    }

    /// Called by [`BlobsGate`] for every accepted blob connection.
    fn track(&self, conn: u64, handle: Connection) {
        let mut st = self.lock();
        let peer = Some(handle.remote_id());
        st.conns
            .entry(conn)
            .or_insert_with(|| Conn::new(peer))
            .handle = Some(handle);
    }

    fn untrack(&self, conn: u64) {
        let mut st = self.lock();
        let peer = st.conns.remove(&conn).and_then(|c| c.peer);
        st.requests.retain(|(c, _), _| *c != conn);
        // The peer's last connection is gone: forget which share it asked about.
        if let Some(peer) = peer
            && !st.conns.values().any(|c| c.peer == Some(peer))
        {
            st.hello_root.remove(&peer);
        }
    }

    /// Decides whether a request for `hash` is served and remembers it for statistics.
    async fn authorize(&self, conn: u64, request: u64, hash: Hash) -> Verdict {
        enum Lookup {
            Share(Hash, Option<Vec<FileStamp>>),
            Channel,
            Done(Verdict),
        }
        let lookup = {
            let mut st = self.lock();
            let partial = !st.shares.contains_key(&hash) && st.partial.contains_key(&hash);
            let root = if st.shares.contains_key(&hash) || partial {
                Some(hash)
            } else {
                st.members.get(&hash).copied()
            };
            let active = root.is_some_and(|r| {
                st.shares.get(&r).is_some_and(|live| live.rec.state == ShareState::Active)
                    || (partial && r == hash)
            });
            match root.filter(|_| active) {
                None => {
                    // Fall back to channel blobs even if the same hash belongs to a paused/stopped share.
                    if st.provided.contains_key(&hash) {
                        Lookup::Channel
                    } else {
                        Lookup::Done(Verdict::Denied)
                    }
                }
                Some(root) => {
                    let mut busy = false;
                    if let Some(peer) = st.conns.get(&conn).and_then(|c| c.peer) {
                        let active = st.active_peers(root);
                        let max = st.limits.max_peers_per_share;
                        if !st.gate.may_request(root, peer, &active, max, Instant::now()) {
                            busy = true;
                        } else {
                            st.gate.activated(root, peer);
                        }
                    }
                    if busy {
                        Lookup::Done(Verdict::Busy)
                    } else {
                        if let Some(c) = st.conns.get_mut(&conn) {
                            c.last_active = Instant::now();
                        }
                        match st.shares.get_mut(&root) {
                            None => {
                                // A partial download: no source files to recheck.
                                st.requests.insert((conn, request), root);
                                Lookup::Done(Verdict::Serve)
                            }
                            Some(live) => {
                                let recheck = if !live.stamps.is_empty() && live.last_check.elapsed() >= RECHECK_EVERY {
                                    live.last_check = Instant::now();
                                    Some(live.stamps.clone())
                                } else {
                                    None
                                };
                                Lookup::Share(root, recheck)
                            }
                        }
                    }
                }
            }
        };
        let (root, recheck) = match lookup {
            Lookup::Share(r, rec) => (r, rec),
            Lookup::Channel => return self.authorize_channel(conn, request, hash).await,
            Lookup::Done(v) => return v,
        };
        if let Some(stamps) = recheck {
            let verdict = blocking(move || Ok(check_stamps(&stamps)))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            if let Err(reason) = verdict {
                self.set_state(root.as_bytes(), ShareState::Error { reason })
                    .await;
                return Verdict::Denied;
            }
        }
        self.lock().requests.insert((conn, request), root);
        Verdict::Serve
    }

    fn on_sent(&self, conn: u64, request: u64, size: u64) {
        let mut st = self.lock();
        if let Some(c) = st.conns.get_mut(&conn) {
            c.sent += size;
            c.last_active = Instant::now();
        }
        let Some(root) = st.requests.get(&(conn, request)).copied() else {
            return;
        };
        if let Some(peer) = st.conns.get(&conn).and_then(|c| c.peer) {
            *st.sent_by.entry((peer, root)).or_default() += size;
        }
        if let Some(live) = st.shares.get_mut(&root) {
            live.rec.uploaded_bytes += size;
            live.dirty = true;
        }
    }

    /// Starts serving a share.
    pub(crate) fn insert(
        &self,
        rec: ShareRecord,
        members: HashSet<Hash>,
        stamps: Vec<FileStamp>,
        persist: bool,
    ) {
        let root = Hash::from_bytes(rec.id);
        let now = Instant::now();
        let mut st = self.lock();
        st.stopped.remove(&root);
        for m in members {
            st.members.insert(m, root);
        }
        let last_uploaded = rec.uploaded_bytes;
        st.shares.insert(
            root,
            Live {
                rec,
                stamps,
                persist,
                last_check: now,
                last_uploaded,
                last_tick: now,
                last_persist: now,
                rate: 0,
                dirty: false,
            },
        );
    }

    /// Stops serving; returns the record at that moment.
    pub(crate) fn remove(&self, id: &[u8; 32]) -> Option<ShareRecord> {
        let root = Hash::from_bytes(*id);
        let mut st = self.lock();
        st.members.retain(|_, r| *r != root);
        st.requests.retain(|_, r| *r != root);
        st.gate.forget_share(root);
        st.sent_by.retain(|(_, r), _| *r != root);
        st.peer_base.retain(|(_, r), _| *r != root);
        st.shares.remove(&root).map(|l| l.rec)
    }

    pub(crate) fn state_of(&self, id: &[u8; 32]) -> Option<ShareState> {
        self.lock()
            .shares
            .get(&Hash::from_bytes(*id))
            .map(|l| l.rec.state.clone())
    }

    /// Live byte counter (the database is updated every few seconds).
    pub(crate) fn uploaded(&self, id: &[u8; 32]) -> Option<u64> {
        self.lock()
            .shares
            .get(&Hash::from_bytes(*id))
            .map(|l| l.rec.uploaded_bytes)
    }

    /// Receivers of a share: connected ones (with upload rate and idle flag), then the queue.
    pub(crate) fn peers(&self, id: &[u8; 32]) -> Vec<SharePeer> {
        let root = Hash::from_bytes(*id);
        let st = self.lock();
        let now = Instant::now();
        let total = st.shares.get(&root).map_or(0, |l| l.rec.total_size);
        let progress = |peer: EndpointId| -> Option<f32> {
            if total == 0 {
                return None;
            }
            let (have, base) = st.peer_base.get(&(peer, root)).copied()?;
            let sent = st.sent_by.get(&(peer, root)).copied().unwrap_or(0);
            let got = have.saturating_add(sent.saturating_sub(base));
            Some((got as f64 / total as f64).min(1.0) as f32)
        };
        let mut by_peer: HashMap<EndpointId, SharePeer> = HashMap::new();
        for ((conn, _), r) in &st.requests {
            if *r != root {
                continue;
            }
            let Some(c) = st.conns.get(conn) else { continue };
            let Some(peer) = c.peer else { continue };
            let e = by_peer.entry(peer).or_insert(SharePeer {
                id: peer,
                up_rate: 0,
                state: PeerState::Idle,
                progress: progress(peer),
            });
            e.up_rate += c.rate;
            if now.duration_since(c.last_active) < PEER_IDLE_AFTER {
                e.state = PeerState::Active;
            }
        }
        let mut out: Vec<SharePeer> = by_peer.into_values().collect();
        out.sort_by_key(|p| p.id);
        for peer in st.gate.queued(root, now) {
            if !out.iter().any(|p| p.id == peer) {
                out.push(SharePeer {
                    id: peer,
                    up_rate: 0,
                    state: PeerState::Queued,
                    progress: progress(peer),
                });
            }
        }
        out
    }

    /// Changes the state of a served share, persists it and notifies the UI.
    pub(crate) async fn set_state(&self, id: &[u8; 32], state: ShareState) {
        {
            let mut st = self.lock();
            let Some(live) = st.shares.get_mut(&Hash::from_bytes(*id)) else {
                return;
            };
            if live.rec.state == state {
                return;
            }
            live.rec.state = state.clone();
            live.dirty = true;
        }
        self.emit_state(id, &state);
        self.persist(id).await;
    }

    pub(crate) fn emit_state(&self, id: &[u8; 32], state: &ShareState) {
        let (name, error) = state_name(state);
        self.bus.emit(CoreEvent::TransferState {
            id: id_to_hex(id),
            state: name.to_owned(),
            error,
        });
    }

    /// Writes the current record of a persistent share. Writes are serialized so that an
    /// older snapshot never overwrites a newer one.
    pub(crate) async fn persist(&self, id: &[u8; 32]) {
        let _guard = self.persist_lock.lock().await;
        let rec = {
            let mut st = self.lock();
            match st.shares.get_mut(&Hash::from_bytes(*id)) {
                Some(live) if live.persist => {
                    live.dirty = false;
                    live.last_persist = Instant::now();
                    live.rec.clone()
                }
                _ => return,
            }
        };
        if let Err(e) = run_db(self.db.clone(), move |db| db.put_share(&rec)).await {
            tracing::warn!("cannot save share: {e}");
        }
    }

    /// Once per second: upload rates, progress events, periodic persistence.
    pub(crate) async fn tick(&self) {
        let mut to_persist = Vec::new();
        {
            let mut st = self.lock();
            let idle_limit = st.limits.idle_disconnect;
            let now = Instant::now();
            for c in st.conns.values_mut() {
                c.rate = c.sent.saturating_sub(c.last_sent);
                c.last_sent = c.sent;
                if now.duration_since(c.last_active) >= idle_limit
                    && let Some(h) = c.handle.take() {
                        tracing::debug!("closing an idle connection of {:?}", c.peer);
                        h.close(0u32.into(), b"idle");
                    }
            }
            let mut peers: HashMap<Hash, HashSet<u64>> = HashMap::new();
            for ((conn, _), root) in &st.requests {
                peers.entry(*root).or_default().insert(*conn);
            }
            let now = Instant::now();
            for (root, live) in st.shares.iter_mut() {
                if !live.persist {
                    continue;
                }
                let secs = now.duration_since(live.last_tick).as_secs_f64().max(0.001);
                let delta = live.rec.uploaded_bytes.saturating_sub(live.last_uploaded);
                let previous_rate = live.rate;
                live.rate = (delta as f64 / secs) as u64;
                live.last_uploaded = live.rec.uploaded_bytes;
                live.last_tick = now;
                if delta > 0 || previous_rate > 0 {
                    let (state, _) = state_name(&live.rec.state);
                    self.progress.update(ProgressItem {
                        id: id_to_hex(&live.rec.id),
                        kind: TransferKind::Share,
                        state: state.to_owned(),
                        done: live.rec.uploaded_bytes,
                        total: live.rec.total_size,
                        down_rate: 0,
                        up_rate: live.rate,
                        eta_s: None,
                        peers: peers.get(root).map_or(0, |p| p.len() as u32),
                    });
                }
                if live.dirty && (delta == 0 || live.last_persist.elapsed() >= PERSIST_EVERY) {
                    to_persist.push(live.rec.id);
                }
            }
        }
        for id in to_persist {
            self.persist(&id).await;
        }
    }

    /// Writes every dirty record (shutdown).
    pub(crate) async fn flush(&self) {
        let ids: Vec<[u8; 32]> = self
            .lock()
            .shares
            .values()
            .filter(|l| l.persist && l.dirty)
            .map(|l| l.rec.id)
            .collect();
        for id in ids {
            self.persist(&id).await;
        }
    }
}

fn manifest_path(data_dir: &Path, id: &[u8; 32]) -> PathBuf {
    data_dir.join(MANIFEST_DIR).join(format!("{}.json", id_to_hex(id)))
}

fn write_manifest(data_dir: &Path, id: &[u8; 32], files: &[FileStamp]) -> Result<()> {
    let path = manifest_path(data_dir, id);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let bytes = serde_json::to_vec(&Manifest {
        files: files.to_vec(),
    })
    .map_err(ierr)?;
    crate::settings::write_atomic(&path, &bytes)
}

fn read_manifest(data_dir: &Path, id: &[u8; 32]) -> Vec<FileStamp> {
    fs::read(manifest_path(data_dir, id))
        .ok()
        .and_then(|b| serde_json::from_slice::<Manifest>(&b).ok())
        .map(|m| m.files)
        .unwrap_or_default()
}

impl Node {
    /// Imports a file or folder and starts serving it.
    ///
    /// Deviation from contracts/ipc.md: the call returns when the import is finished
    /// (the id of a share is the root hash, unknown before). While it runs, `Preparing`
    /// progress is emitted with the id `pending:<path>`.
    pub async fn create_share(&self, path: impl AsRef<Path>) -> Result<ShareRecord> {
        let inner = &self.inner;
        let path = std::path::absolute(path.as_ref())?;
        let started = now_secs();
        let scan = {
            let path = path.clone();
            blocking(move || scan_path(&path)).await?
        };
        if scan.files.is_empty() {
            return Err(CoreError::NotFound("nothing to share: no files".into()));
        }
        let total: u64 = scan.files.iter().map(|f| f.size).sum();
        let pending = format!("pending:{}", path.display());
        let report = {
            let (progress, pending) = (inner.progress.clone(), pending.clone());
            move |done: u64| {
                progress.update(ProgressItem {
                    id: pending.clone(),
                    kind: TransferKind::Share,
                    state: "Preparing".into(),
                    done,
                    total,
                    down_rate: 0,
                    up_rate: 0,
                    eta_s: None,
                    peers: 0,
                });
            }
        };
        report(0);
        inner.bus.emit(CoreEvent::TransferState {
            id: pending.clone(),
            state: "Preparing".into(),
            error: None,
        });
        let token = inner.cancel.child_token();
        inner
            .preparing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path.clone(), token.clone());
        let imported = tokio::select! {
            _ = token.cancelled() => None,
            tt = import_collection(inner.blobs.as_ref(), &scan.files, report) => Some(tt),
        };
        inner
            .preparing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&path);
        let Some(tt) = imported else {
            if inner.cancel.is_cancelled() {
                return Err(CoreError::Internal("node is shutting down".into()));
            }
            // The imported blobs have no tag: the store drops them.
            inner.bus.emit(CoreEvent::TransferState {
                id: pending,
                state: "Cancelled".into(),
                error: None,
            });
            return Err(CoreError::Cancelled);
        };
        let tt = tt?;
        let root = tt.hash();
        let id = *root.as_bytes();
        inner
            .blobs
            .tags()
            .set(share_tag(&id), tt.hash_and_format())
            .await
            .map_err(ierr)?;
        let members = load_members(inner.blobs.as_ref(), root).await?;
        drop(tt);

        let old = inner.db(move |db| db.get_share(&id)).await?;
        let rec = ShareRecord {
            id,
            name: scan.name,
            source_path: path,
            total_size: total,
            file_count: u32::try_from(scan.files.len()).unwrap_or(u32::MAX),
            created_at: started,
            state: ShareState::Active,
            uploaded_bytes: old.map_or(0, |o| o.uploaded_bytes),
        };
        {
            let (dir, files, rec) = (inner.data_dir.clone(), scan.files.clone(), rec.clone());
            inner
                .db(move |db| {
                    write_manifest(&dir, &rec.id, &files)?;
                    db.put_share(&rec)
                })
                .await?;
        }
        inner.provider.remove(&id);
        inner.provider.insert(rec.clone(), members, scan.files, true);
        inner.provider.emit_state(&id, &ShareState::Active);
        inner.swarm.join(id, self.endpoint_id(), Vec::new()).await;
        crate::announce_share(inner, id);
        Ok(rec)
    }

    /// Cancels the preparation of a share from `path` (hashing in `create_share`);
    /// `false` = nothing is being prepared from it.
    pub fn cancel_share_create(&self, path: impl AsRef<Path>) -> bool {
        let Ok(path) = std::path::absolute(path.as_ref()) else {
            return false;
        };
        let token = self
            .inner
            .preparing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&path)
            .cloned();
        token.map(|t| t.cancel()).is_some()
    }

    /// Shares, newest first; `uploaded_bytes` is the live counter.
    pub async fn list_shares(&self) -> Result<Vec<ShareRecord>> {
        let mut list = self.inner.db(|db| db.list_shares()).await?;
        for rec in &mut list {
            if let Some(n) = self.inner.provider.uploaded(&rec.id) {
                rec.uploaded_bytes = n;
            }
        }
        list.sort_by_key(|r| std::cmp::Reverse(r.created_at));
        Ok(list)
    }

    async fn share_record(&self, id: &str) -> Result<ShareRecord> {
        let id = id_from_hex(id)?;
        let mut rec = self
            .inner
            .db(move |db| db.get_share(&id))
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("share {}", id_to_hex(&id))))?;
        if let Some(n) = self.inner.provider.uploaded(&id) {
            rec.uploaded_bytes = n;
        }
        Ok(rec)
    }

    pub async fn pause_share(&self, id: &str) -> Result<()> {
        let rec = self.share_record(id).await?;
        match self.inner.provider.state_of(&rec.id) {
            Some(ShareState::Active) => {
                self.inner.provider.set_state(&rec.id, ShareState::Paused).await;
                Ok(())
            }
            Some(ShareState::Paused) => Ok(()),
            _ => Err(CoreError::Internal(format!(
                "cannot pause a share in state {:?}",
                rec.state
            ))),
        }
    }

    /// Resumes a paused share; a share in `Error` is re-checked first.
    pub async fn resume_share(&self, id: &str) -> Result<()> {
        let rec = self.share_record(id).await?;
        let provider = &self.inner.provider;
        match provider.state_of(&rec.id) {
            Some(ShareState::Active) => Ok(()),
            Some(ShareState::Paused | ShareState::Error { .. }) => {
                let dir = self.inner.data_dir.clone();
                let rid = rec.id;
                let verdict = blocking(move || Ok(check_stamps(&read_manifest(&dir, &rid)))).await?;
                let state = match verdict {
                    Ok(()) => ShareState::Active,
                    Err(reason) => ShareState::Error { reason },
                };
                provider.set_state(&rec.id, state).await;
                Ok(())
            }
            _ => Err(CoreError::Internal(format!(
                "cannot resume a share in state {:?}",
                rec.state
            ))),
        }
    }

    /// Final: the tag is deleted and requests for the share are rejected from now on.
    pub async fn stop_share(&self, id: &str) -> Result<()> {
        let mut rec = self.share_record(id).await?;
        if rec.state == ShareState::Stopped {
            return Ok(());
        }
        self.inner.provider.remove(&rec.id);
        self.inner.provider.mark_stopped(&rec.id);
        // Tell the swarm before leaving it; give the message a moment to spread.
        self.inner.swarm.join(rec.id, self.endpoint_id(), Vec::new()).await;
        self.inner.swarm.broadcast_stopped(&rec.id).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.inner.swarm.leave(&rec.id).await;
        self.inner
            .blobs
            .tags()
            .delete(share_tag(&rec.id))
            .await
            .map_err(ierr)?;
        rec.state = ShareState::Stopped;
        let saved = rec.clone();
        self.inner.db(move |db| db.put_share(&saved)).await?;
        self.inner.provider.emit_state(&rec.id, &ShareState::Stopped);
        Ok(())
    }

    /// Invite of a share with this node as the only provider.
    pub async fn share_invite(&self, id: &str) -> Result<InviteV1> {
        let rec = self.share_record(id).await?;
        if rec.state == ShareState::Stopped {
            return Err(CoreError::Internal("the share is stopped".into()));
        }
        Ok(InviteV1::new(
            rec.id,
            rec.name,
            rec.total_size,
            rec.file_count,
            vec![self.endpoint_addr()],
            now_secs(),
        ))
    }

    /// Invite as text (`qbl1...`), the `share_invite` command payload.
    pub async fn share_invite_text(&self, id: &str) -> Result<String> {
        Ok(self.share_invite(id).await?.encode())
    }

    /// Writes the `.qbl` file: the invite and the file list, so that the receiver sees the
    /// files without asking this node. A list that does not fit is left out.
    pub async fn save_invite(&self, id: &str, path: impl AsRef<Path>) -> Result<()> {
        let invite = self.share_invite(id).await?;
        let contents = match self.invite_with_list(&invite).await {
            Ok(contents) => contents,
            Err(e) => {
                tracing::warn!("invite saved without the file list: {e}");
                invite.to_file_contents()
            }
        };
        let path = path.as_ref().to_path_buf();
        blocking(move || crate::settings::write_atomic(&path, contents.as_bytes())).await
    }

    async fn invite_with_list(&self, invite: &InviteV1) -> Result<String> {
        let invite = invite.clone();
        let store: &BlobStore = self.inner.blobs.as_ref();
        let root = Hash::from_bytes(invite.root_hash);
        let hash_seq = store.blobs().get_bytes(root).await.map_err(ierr)?;
        let seq = HashSeq::try_from(hash_seq.clone()).map_err(ierr)?;
        let meta_hash = seq
            .get(0)
            .ok_or_else(|| CoreError::Internal("empty collection".into()))?;
        let meta = store.blobs().get_bytes(meta_hash).await.map_err(ierr)?;

        // The manifest has the sizes; the store is asked only when it does not fit.
        let files_in_seq = seq.len() - 1;
        let (data_dir, rid, names_blob) = (self.inner.data_dir.clone(), invite.root_hash, meta.clone());
        let known = blocking(move || {
            let names = crate::invite_file::names_of(&names_blob, files_in_seq)?;
            let files = read_manifest(&data_dir, &rid);
            let same = files.len() == names.len() && files.iter().zip(&names).all(|(f, n)| f.name == *n);
            Ok(same.then(|| files.iter().map(|f| f.size).collect::<Vec<u64>>()))
        })
        .await?;
        let sizes = match known {
            Some(sizes) => sizes,
            None => {
                let mut sizes = Vec::with_capacity(seq.len());
                for hash in seq.iter().skip(1) {
                    match store.blobs().status(hash).await.map_err(ierr)? {
                        BlobStatus::Complete { size } => sizes.push(size),
                        _ => return Err(CoreError::Internal("a shared file is missing".into())),
                    }
                }
                sizes
            }
        };
        blocking(move || {
            let list = FileListV1::new(hash_seq.to_vec(), meta.to_vec(), sizes, &invite)?;
            InviteFile::write(&invite, &list)
        })
        .await
    }

    /// Source files of an `Error` share can be inspected through the record state.
    pub(crate) async fn restore_shares(&self) -> Result<()> {
        let inner = &self.inner;
        let list = inner.db(|db| db.list_shares()).await?;
        for mut rec in list {
            match rec.state {
                ShareState::Stopped => {
                    inner.provider.mark_stopped(&rec.id);
                    continue;
                }
                ShareState::Preparing { .. } => {
                    rec.state = ShareState::Error {
                        reason: "preparation was interrupted".into(),
                    };
                }
                _ => {}
            }
            let root = Hash::from_bytes(rec.id);
            let members = match load_members(inner.blobs.as_ref(), root).await {
                Ok(m) => m,
                Err(e) => {
                    rec.state = ShareState::Error {
                        reason: format!("share data is missing: {e}"),
                    };
                    HashSet::new()
                }
            };
            let (dir, id) = (inner.data_dir.clone(), rec.id);
            let stamps = blocking(move || Ok(read_manifest(&dir, &id))).await?;
            if rec.state == ShareState::Active {
                let s = stamps.clone();
                if let Err(reason) = blocking(move || Ok(check_stamps(&s))).await? {
                    rec.state = ShareState::Error { reason };
                }
            }
            let saved = rec.clone();
            inner.db(move |db| db.put_share(&saved)).await?;
            let id = rec.id;
            let active = rec.state == ShareState::Active;
            inner.provider.insert(rec, members, stamps, true);
            inner.swarm.join(id, self.endpoint_id(), Vec::new()).await;
            if active {
                crate::announce_share(inner, id);
            }
        }
        Ok(())
    }

    /// Peers currently fetching a share (for `peers_of`).
    pub(crate) async fn share_peers(&self, id: &[u8; 32]) -> Vec<PeerInfo> {
        let mut out = Vec::new();
        let provider = &self.inner.provider;
        for peer in provider.peers(id) {
            out.push(PeerInfo {
                endpoint_id: peer.id.to_string(),
                nickname: provider.nickname_of(&peer.id),
                conn_type: crate::conn_type(&self.inner, peer.id).await,
                rtt_ms: provider.rtt_of(&peer.id),
                down_rate: 0,
                up_rate: peer.up_rate,
                progress: peer.progress,
                state: peer.state,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_names_use_slashes_and_stamps_detect_changes() {
        let dir = tempfile::tempdir().expect("tmp");
        let root = dir.path().join("Photos");
        fs::create_dir_all(root.join("sub")).expect("mkdir");
        fs::write(root.join("a.txt"), b"hello").expect("write");
        fs::write(root.join("sub").join("б.txt"), b"x").expect("write");
        let scan = scan_path(&root).expect("scan");
        assert_eq!(scan.name, "Photos");
        let names: Vec<_> = scan.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Photos/a.txt", "Photos/sub/б.txt"]);
        assert!(check_stamps(&scan.files).is_ok());

        fs::write(root.join("a.txt"), b"hello!").expect("write");
        assert!(check_stamps(&scan.files).is_err());
        fs::remove_file(root.join("sub").join("б.txt")).expect("rm");
        assert!(check_stamps(&scan.files[1..]).unwrap_err().contains("removed"));
    }

    #[test]
    fn single_file_is_a_one_item_collection() {
        let dir = tempfile::tempdir().expect("tmp");
        let f = dir.path().join("movie.mkv");
        fs::write(&f, b"data").expect("write");
        let scan = scan_path(&f).expect("scan");
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].name, "movie.mkv");
        assert!(matches!(
            scan_path(&dir.path().join("nope")),
            Err(CoreError::NotFound(_))
        ));
    }
}
