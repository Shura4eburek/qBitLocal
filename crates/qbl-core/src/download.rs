//! Incoming downloads.
//!
//! Every download has its own `FsStore` in `<target_dir>/.qbl-store/<id>` (same volume as the
//! target, so the final export is a rename). Deviation from the brief: one store per
//! download instead of one per target dir, because an `FsStore` is exclusive and several
//! downloads into the default folder must run at the same time.
//!
//! Seeding: iroh serves a single store per node, so a completed download is re-imported
//! (`TryReference`, i.e. re-hashed, no copy) into the shares store in the background and
//! served from there while `keep_seeding_after_complete` is on and the whole share was
//! downloaded. The seed lives until the download is removed.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use iroh::{Endpoint, EndpointId};
use iroh_blobs::api::Store as BlobStore;
use iroh_blobs::api::blobs::{BlobStatus, ExportMode, ExportOptions};
use iroh_blobs::api::downloader::{DownloadProgressItem, Shuffled};
use iroh_blobs::format::collection::Collection;
use iroh_blobs::protocol::{ChunkRanges, ChunkRangesExt, GetRequest};
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::store::mem::MemStore;
use iroh_blobs::Hash;
use n0_future::StreamExt;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::events::{CoreEvent, PeerInfo, PeerState, ProgressItem, TransferKind};
use crate::invite::InviteV1;
use crate::invite_file::{FileListV1, InviteFile, too_deep};
use crate::share::{FileStamp, import_collection, load_members, seed_tag};
use crate::store::{DownloadRecord, DownloadState, ShareRecord, ShareState};
use crate::{
    CoreError, DownloadRuntime, Inner, Node, Result, blocking, existing_ancestor, id_from_hex,
    id_to_hex, ierr, now_secs,
};

/// The metadata download (file list and the last chunk of every file, for sizes) is
/// given up only when nothing arrives for this long: for ~100k files it is hundreds of MB.
const META_IDLE: Duration = Duration::from_secs(30);
const INSPECT_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// How often a queued receiver asks the providers again.
const QUEUE_POLL: Duration = Duration::from_secs(2);
const PERSIST_EVERY: Duration = Duration::from_secs(2);
const STORE_DIR: &str = ".qbl-store";
const EXPORTED_MARKER: &str = "exported.txt";
const MANIFEST_DIR: &str = "download-manifests";
const LIST_DIR: &str = "download-lists";
/// Bytes over the claimed sizes that are not yet a reason to distrust them.
const SIZE_SLACK: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
}

/// `invite_inspect` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InvitePreview {
    pub root_hash: String,
    pub name: String,
    pub size: u64,
    /// Number of files according to the invite; known even without the list.
    pub file_count: u32,
    /// Empty and `files_known == false` when the provider is offline or the list of a
    /// large share did not arrive in time.
    pub files: Vec<FileEntry>,
    pub files_known: bool,
    /// The `.qbl` file has a list, but it is damaged or belongs to another share.
    pub list_rejected: bool,
}

/// A file of the collection with the size reported by the provider.
#[derive(Debug, Clone)]
pub(crate) struct FileMeta {
    pub name: String,
    pub hash: Hash,
    pub size: u64,
}

// ---------------------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------------------

const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

fn is_reserved(stem: &str) -> bool {
    let up = stem.to_ascii_uppercase();
    if RESERVED.contains(&up.as_str()) {
        return true;
    }
    ["COM", "LPT"].iter().any(|p| {
        up.strip_prefix(p)
            .is_some_and(|n| n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9'))
    })
}

/// Makes one path component valid on Windows (and so everywhere).
pub(crate) fn sanitize_component(comp: &str) -> String {
    let mut s: String = comp
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = s.trim_end_matches(['.', ' ']).len();
    s.truncate(trimmed);
    if s.is_empty() {
        return "_".into();
    }
    let stem = s.split('.').next().unwrap_or_default().trim_end();
    if is_reserved(stem) {
        s.insert(0, '_');
    }
    s
}

/// Relative target path for a collection name. Rejects absolute names, empty components,
/// `.` and `..`; every component is sanitized.
pub(crate) fn safe_relative(name: &str) -> Result<PathBuf> {
    let unsafe_name = || CoreError::InvalidInvite(format!("unsafe file name in share: {name:?}"));
    if name.is_empty() {
        return Err(unsafe_name());
    }
    let mut out = PathBuf::new();
    for comp in name.split('/') {
        if comp.is_empty() || comp == "." || comp == ".." {
            return Err(unsafe_name());
        }
        out.push(sanitize_component(comp));
    }
    Ok(out)
}

/// Target paths for all names: safe, inside `base`, unique (case-insensitive).
pub(crate) fn plan_export(base: &Path, names: &[&str]) -> Result<Vec<PathBuf>> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let rel = safe_relative(name)?;
        let mut candidate = base.join(&rel);
        let mut n = 1u32;
        while !seen.insert(candidate.to_string_lossy().to_lowercase()) {
            let stem = rel.file_stem().and_then(|s| s.to_str()).unwrap_or("_");
            let ext = rel
                .extension()
                .and_then(|s| s.to_str())
                .map(|e| format!(".{e}"))
                .unwrap_or_default();
            candidate = base.join(rel.with_file_name(format!("{stem}_{n}{ext}")));
            n += 1;
        }
        if !candidate.starts_with(base) {
            return Err(CoreError::InvalidInvite(format!("unsafe file name: {name:?}")));
        }
        out.push(candidate);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// Fetching metadata
// ---------------------------------------------------------------------------------------

/// Root and meta blob: the file list. Sizes are fetched separately (`fetch_sizes`).
fn meta_request(root: Hash) -> GetRequest {
    GetRequest::builder()
        .root(ChunkRanges::all())
        .offset(1, ChunkRanges::all())
        .build(root)
}

/// Tag of the blob with the verified file sizes (little-endian u64 each), one per store.
const SIZES_TAG: &str = "qbl-sizes";

async fn stored_sizes(store: &BlobStore) -> std::result::Result<Option<Vec<u64>>, String> {
    let Some(tag) = store.tags().get(SIZES_TAG).await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let bytes = store.blobs().get_bytes(tag.hash).await.map_err(|e| e.to_string())?;
    Ok(Some(
        bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| u64::from_le_bytes(*c))
            .collect(),
    ))
}

async fn store_sizes(store: &BlobStore, sizes: &[u64]) -> std::result::Result<(), String> {
    let bytes: Vec<u8> = sizes.iter().flat_map(|s| s.to_le_bytes()).collect();
    let tag = store.add_bytes(bytes).await.map_err(|e| e.to_string())?;
    store
        .tags()
        .set(SIZES_TAG, tag.hash_and_format())
        .await
        .map_err(|e| e.to_string())
}

/// File list and sizes are both here.
async fn meta_is_local(store: &BlobStore, root: Hash) -> std::result::Result<bool, String> {
    let list = store
        .remote()
        .local_for_request(meta_request(root))
        .await
        .map_err(|e| e.to_string())?
        .is_complete();
    Ok(list && stored_sizes(store).await?.is_some())
}

/// Verified size of every file: the last chunk of each one, read from the stream and not
/// stored. Storing it would write at the end of an empty file, and NTFS fills everything
/// before that offset with zeros first (minutes for a share of hundreds of GB).
async fn fetch_sizes(
    endpoint: &Endpoint,
    root: Hash,
    hashes: &[Hash],
    providers: &[EndpointId],
) -> std::result::Result<Vec<u64>, String> {
    let mut last = String::from("no providers");
    for peer in providers {
        match fetch_sizes_from(endpoint, *peer, root, hashes).await {
            Ok(sizes) => return Ok(sizes),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn idle<T, E: std::fmt::Display>(
    f: impl std::future::Future<Output = std::result::Result<T, E>>,
) -> std::result::Result<T, String> {
    match tokio::time::timeout(META_IDLE, f).await {
        Err(_) => Err("timeout".into()),
        Ok(r) => r.map_err(|e| e.to_string()),
    }
}

async fn fetch_sizes_from(
    endpoint: &Endpoint,
    peer: EndpointId,
    root: Hash,
    hashes: &[Hash],
) -> std::result::Result<Vec<u64>, String> {
    use iroh_blobs::get::fsm::{self, ConnectedNext, EndBlobNext};
    if hashes.is_empty() {
        return Ok(Vec::new());
    }
    let conn = idle(endpoint.connect(peer, iroh_blobs::ALPN)).await?;
    // Offset 1 is the meta blob, files start at offset 2.
    let req = GetRequest::builder()
        .offset(2, ChunkRanges::last_chunk())
        .build_open(root);
    let result = async {
        let connected = idle(fsm::start(conn.clone(), req, Default::default()).next()).await?;
        let mut child = match idle(connected.next()).await? {
            ConnectedNext::StartChild(c) => c,
            _ => return Err("unexpected response".to_string()),
        };
        let mut sizes = Vec::with_capacity(hashes.len());
        loop {
            let i = (child.offset() as usize).checked_sub(2).ok_or("unexpected offset")?;
            if i != sizes.len() || i >= hashes.len() {
                return Err("unexpected offset".into());
            }
            let (content, size) = idle(child.next(hashes[i]).next()).await?;
            // Draining verifies the last chunk, which proves the size.
            let end = idle(content.drain()).await?;
            sizes.push(size);
            if sizes.len() == hashes.len() {
                break;
            }
            child = match end.next() {
                EndBlobNext::MoreChildren(c) => c,
                EndBlobNext::Closing(_) => return Err("incomplete".into()),
            };
        }
        Ok(sizes)
    }
    .await;
    conn.close(0u32.into(), b"done");
    result
}

/// What to download: everything, or the selected files plus the collection itself.
fn content_request(root: Hash, selected: Option<&[u32]>) -> GetRequest {
    match selected {
        None => GetRequest::all(root),
        Some(sel) => {
            let mut b = GetRequest::builder()
                .root(ChunkRanges::all())
                .offset(1, ChunkRanges::all());
            for i in sel {
                b = b.offset(2 + u64::from(*i), ChunkRanges::all());
            }
            b.build(root)
        }
    }
}

/// Bytes a partial copy must be ahead of us before its prefix is fetched from it.
const MIN_PREFIX: u64 = 4 * 1024 * 1024;
/// Chunk group of the iroh-blobs outboard (16 KiB = 16 chunks of 1 KiB).
const GROUP_CHUNKS: u64 = 16;

/// Request for what a partial copy that announced `peer_have` bytes holds (SC-005): it
/// downloads the files in order, so it has the first files complete and a prefix of the
/// next one. The prefix is cut to whole chunk groups minus one, and never includes the
/// tail of a file (its size proof comes from a complete source). `None` = nothing to ask.
fn prefix_request(
    root: Hash,
    sizes: &[u64],
    selected: Option<&[u32]>,
    peer_have: u64,
) -> Option<GetRequest> {
    let mut b = GetRequest::builder()
        .root(ChunkRanges::all())
        .offset(1, ChunkRanges::all());
    let mut left = peer_have;
    let mut any = false;
    for (i, size) in sizes.iter().enumerate() {
        if left == 0 {
            break;
        }
        let wanted = selected.is_none_or(|s| s.contains(&(i as u32)));
        let take = left.min(*size);
        // The peer's own selection is unknown: count only the files we want too.
        if !wanted {
            continue;
        }
        left -= take;
        if take == *size {
            b = b.offset(2 + i as u64, ChunkRanges::all());
            any = true;
        } else {
            let groups = (take / 1024 / GROUP_CHUNKS).saturating_sub(1);
            if groups > 0 {
                b = b.offset(2 + i as u64, ChunkRanges::chunks(0..groups * GROUP_CHUNKS));
                any = true;
            }
        }
    }
    any.then(|| b.build(root))
}

/// Network part: collection and sizes into `store`. The error text is for the UI.
async fn pull_meta(
    store: &BlobStore,
    endpoint: &Endpoint,
    root: Hash,
    providers: &[EndpointId],
) -> std::result::Result<(), String> {
    let req = meta_request(root);
    let local = store
        .remote()
        .local_for_request(req.clone())
        .await
        .map_err(|e| e.to_string())?;
    if !local.is_complete() {
        let mut stream = store
            .downloader(endpoint)
            .download(req.clone(), Shuffled::new(providers.to_vec()))
            .stream()
            .await
            .map_err(|e| e.to_string())?;
        loop {
            match tokio::time::timeout(META_IDLE, stream.next()).await {
                Err(_) => return Err("timeout".into()),
                Ok(None) => break,
                Ok(Some(DownloadProgressItem::Error(e))) => return Err(e.to_string()),
                Ok(Some(DownloadProgressItem::DownloadError)) => {
                    return Err("download failed".into());
                }
                Ok(Some(_)) => {}
            }
        }
        let local = store
            .remote()
            .local_for_request(req)
            .await
            .map_err(|e| e.to_string())?;
        if !local.is_complete() {
            return Err("incomplete".into());
        }
    }
    if stored_sizes(store).await?.is_none() {
        let collection = Collection::load(root, store).await.map_err(|e| e.to_string())?;
        let hashes: Vec<Hash> = collection.iter().map(|(_, h)| *h).collect();
        let sizes = fetch_sizes(endpoint, root, &hashes, providers).await?;
        store_sizes(store, &sizes).await?;
    }
    Ok(())
}

async fn parse_invite(text: &str) -> Result<InviteFile> {
    let text = text.to_owned();
    // Unpacking and hashing the list of a large share takes a while.
    blocking(move || InviteFile::parse(&text)).await
}

fn files_of(list: &FileListV1) -> Result<Vec<FileMeta>> {
    Ok(list
        .files()?
        .into_iter()
        .map(|(name, hash, size)| FileMeta { name, hash, size })
        .collect())
}

/// File list of a download started from a `.qbl` file with a list.
fn list_path(data_dir: &Path, id: &[u8; 32]) -> PathBuf {
    data_dir.join(LIST_DIR).join(id_to_hex(id))
}

async fn load_files(store: &BlobStore, root: Hash) -> Result<Vec<FileMeta>> {
    let collection = Collection::load(root, store)
        .await
        .map_err(|e| CoreError::InvalidInvite(format!("not a collection: {e}")))?;
    let sizes = stored_sizes(store)
        .await
        .map_err(CoreError::Internal)?
        .ok_or_else(|| CoreError::Internal("file sizes are missing".into()))?;
    if sizes.len() != collection.len() {
        return Err(CoreError::Internal("file sizes do not match the list".into()));
    }
    let mut out = Vec::with_capacity(collection.len());
    for ((name, hash), size) in collection.iter().zip(sizes) {
        out.push(FileMeta {
            name: name.clone(),
            hash: *hash,
            size,
        });
    }
    Ok(out)
}

fn store_dir(target_dir: &Path, id: &[u8; 32]) -> PathBuf {
    target_dir.join(STORE_DIR).join(id_to_hex(id))
}

fn manifest_path(data_dir: &Path, id: &[u8; 32]) -> PathBuf {
    data_dir.join(MANIFEST_DIR).join(format!("{}.json", id_to_hex(id)))
}

#[derive(Serialize, Deserialize)]
struct ExportedFile {
    /// Name in the collection.
    name: String,
    path: PathBuf,
    size: u64,
}

#[derive(Serialize, Deserialize)]
struct DownloadManifest {
    files: Vec<ExportedFile>,
}

pub(crate) fn download_state_name(state: &DownloadState) -> (&'static str, Option<String>) {
    match state {
        DownloadState::Queued => ("Queued", None),
        DownloadState::Connecting => ("Connecting", None),
        DownloadState::Downloading => ("Downloading", None),
        DownloadState::Paused => ("Paused", None),
        DownloadState::WaitingForPeers => ("WaitingForPeers", None),
        DownloadState::Verifying => ("Verifying", None),
        DownloadState::Exporting => ("Exporting", None),
        DownloadState::Completed => ("Completed", None),
        DownloadState::Error { reason } => ("Error", Some(reason.clone())),
    }
}

// ---------------------------------------------------------------------------------------
// The download task
// ---------------------------------------------------------------------------------------

enum Outcome {
    /// Cancelled (pause, remove, shutdown).
    Stopped,
    /// More data than the sizes of the `.qbl` file allow.
    SizesWrong,
    Exported(Vec<ExportedFile>),
}

struct Meter {
    last: Instant,
    last_done: u64,
    rate: f64,
}

impl Meter {
    fn new(done: u64) -> Self {
        Self {
            last: Instant::now(),
            last_done: done,
            rate: 0.0,
        }
    }

    /// Bytes per second, smoothed; refreshed at most twice a second.
    fn update(&mut self, done: u64) -> u64 {
        let dt = self.last.elapsed().as_secs_f64();
        if dt >= 0.5 {
            let inst = done.saturating_sub(self.last_done) as f64 / dt;
            self.rate = if self.rate == 0.0 { inst } else { 0.6 * self.rate + 0.4 * inst };
            self.last = Instant::now();
            self.last_done = done;
        }
        self.rate as u64
    }
}

/// Free space for the files of a download (or the test override).
pub(crate) async fn free_space(inner: &Inner, target: &Path) -> Result<u64> {
    if let Some(v) = &inner.free_space {
        return Ok(v.load(Ordering::Relaxed));
    }
    let target = target.to_path_buf();
    blocking(move || fs4::available_space(existing_ancestor(&target)).map_err(CoreError::Io)).await
}

struct Ctx {
    inner: Arc<Inner>,
    id: [u8; 32],
    cancel: CancellationToken,
    live: Arc<AtomicU64>,
    /// Position in a provider queue while `Queued`, 0 otherwise.
    queue_pos: Arc<AtomicU32>,
    /// Peers from the rendezvous record of the share and when it was read.
    found: Arc<std::sync::Mutex<(Option<Instant>, Vec<EndpointId>)>>,
    /// Swarm peers that welcomed us but gave nothing (e.g. a partial copy without the
    /// ranges we need): not asked again until the instant.
    cooldown: std::sync::Mutex<HashMap<EndpointId, Instant>>,
    /// Best place in the queues of busy providers from the last pick, kept while other
    /// peers are tried: shown as `queue_pos` again if they give nothing.
    held_pos: AtomicU32,
}

/// How long a swarm peer that gave nothing is skipped.
const PEER_COOLDOWN: Duration = Duration::from_secs(60);

/// How often the rendezvous record of a share is read while nobody serves it.
const RESOLVE_EVERY: Duration = Duration::from_secs(30);
/// How often a receiver re-announces how much it has.
const HAVE_EVERY: Duration = Duration::from_secs(3);

/// Which providers can serve us right now (asked through `qbl/hello`).
enum Pick {
    Ready(Vec<EndpointId>),
    /// Every reachable provider is busy (best position is in `queue_pos`).
    Queued,
    Nobody,
}

async fn run(
    inner: Arc<Inner>,
    id: [u8; 32],
    cancel: CancellationToken,
    live: Arc<AtomicU64>,
    queue_pos: Arc<AtomicU32>,
) {
    let cx = Ctx {
        inner: inner.clone(),
        id,
        cancel,
        live,
        queue_pos,
        found: Arc::new(std::sync::Mutex::new((None, Vec::new()))),
        cooldown: std::sync::Mutex::new(HashMap::new()),
        held_pos: AtomicU32::new(0),
    };
    if let Err(e) = cx.drive().await
        && !cx.cancel.is_cancelled() {
            tracing::warn!("download {} failed: {e}", id_to_hex(&id));
            let _ = cx
                .set_state(DownloadState::Error {
                    reason: e.to_string(),
                })
                .await;
        }
    inner.downloads().remove(&id);
}

impl Ctx {
    async fn record(&self) -> Result<DownloadRecord> {
        let id = self.id;
        self.inner
            .db(move |db| db.get_download(&id))
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("download {}", id_to_hex(&id))))
    }

    /// Read-modify-write of the record.
    async fn update(&self, f: impl FnOnce(&mut DownloadRecord) + Send + 'static) -> Result<()> {
        let id = self.id;
        self.inner
            .db(move |db| {
                if let Some(mut rec) = db.get_download(&id)? {
                    f(&mut rec);
                    db.put_download(&rec)?;
                }
                Ok(())
            })
            .await
    }

    async fn set_state(&self, state: DownloadState) -> Result<()> {
        let (name, error) = download_state_name(&state);
        let ev = CoreEvent::TransferState {
            id: id_to_hex(&self.id),
            state: name.to_owned(),
            error,
        };
        self.update(move |r| r.state = state).await?;
        self.inner.bus.emit(ev);
        Ok(())
    }

    fn progress(&self, state: &str, done: u64, total: u64, rate: u64, peers: u32) {
        let eta_s = (rate > 0).then(|| total.saturating_sub(done) / rate);
        self.inner.progress.update(ProgressItem {
            id: id_to_hex(&self.id),
            kind: TransferKind::Download,
            state: state.to_owned(),
            done,
            total,
            down_rate: rate,
            up_rate: 0,
            eta_s,
            peers,
        });
    }

    /// Sleeps `delay` unless cancelled or a new seed shows up; `false` = cancelled.
    async fn wait(&self, delay: Duration) -> bool {
        let changed = self.inner.swarm.changed(&self.id);
        let seed = async {
            match changed {
                Some(n) => n.notified().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = self.cancel.cancelled() => false,
            _ = tokio::time::sleep(delay) => true,
            _ = seed => true,
        }
    }

    /// Asks the invite providers and the seeds of the swarm whether they serve us now.
    async fn pick(&self, invite_providers: &[EndpointId]) -> Pick {
        let inner = &self.inner;
        let me = inner.endpoint.id();
        let swarm_peers = inner.swarm.providers(&self.id);
        let found = self.found_peers(swarm_peers.is_empty());
        // Receivers with the most data first, the original sender last: spreads the load
        // and lets a later receiver take what an earlier one already has (FR-008).
        let mut candidates: Vec<EndpointId> = Vec::new();
        let origin = invite_providers.first().copied();
        let cooled: Vec<EndpointId> = {
            let mut c = self.cooldown.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let now = Instant::now();
            c.retain(|_, until| *until > now);
            c.keys().copied().collect()
        };
        for p in swarm_peers
            .into_iter()
            .chain(invite_providers.iter().skip(1).copied())
            .chain(found)
            .chain(origin)
        {
            if p != me && !candidates.contains(&p) && !cooled.contains(&p) {
                candidates.push(p);
            }
        }
        let nickname = inner.nickname();
        let have = self.live.load(Ordering::Relaxed);
        let mut asks = tokio::task::JoinSet::new();
        for (i, p) in candidates.into_iter().enumerate() {
            let (endpoint, nickname, root) = (inner.endpoint.clone(), nickname.clone(), self.id);
            asks.spawn(async move {
                (i, p, crate::hello::ask(&endpoint, p, &nickname, Some(root), have, false).await)
            });
        }
        let mut replies: Vec<_> = asks.join_all().await;
        replies.sort_by_key(|(i, _, _)| *i);
        let mut ready = Vec::new();
        let mut best_pos: Option<u32> = None;
        for (_, peer, reply) in replies {
            let Some((reply, rtt)) = reply else { continue };
            inner.provider.remember_nickname(peer, reply.nickname());
            if let Some(ms) = rtt {
                inner.provider.set_rtt(peer, ms);
            }
            match reply {
                crate::hello::Reply::Welcome { .. } => ready.push(peer),
                crate::hello::Reply::Busy { queue_pos, .. } => {
                    best_pos = Some(best_pos.map_or(queue_pos, |b| b.min(queue_pos)));
                }
                crate::hello::Reply::NotServed { .. } | crate::hello::Reply::Stopped { .. } => {}
            }
        }
        // A queue place is kept while other peers serve us: if they turn out to have
        // nothing we need, we are still queued at the busy ones.
        self.held_pos.store(best_pos.unwrap_or(0), Ordering::Relaxed);
        if !ready.is_empty() {
            self.queue_pos.store(0, Ordering::Relaxed);
            Pick::Ready(ready)
        } else if let Some(pos) = best_pos {
            self.queue_pos.store(pos, Ordering::Relaxed);
            Pick::Queued
        } else {
            self.queue_pos.store(0, Ordering::Relaxed);
            Pick::Nobody
        }
    }

    /// Peers of the rendezvous record of the share, re-read at most every
    /// [`RESOLVE_EVERY`] and only when the swarm knows nobody (`refresh`). Lets a receiver
    /// find seeds when the original sender is offline.
    /// The cached peers; a stale cache is refreshed in background (a pkarr lookup can
    /// take seconds and must not delay asking the known providers).
    fn found_peers(&self, refresh: bool) -> Vec<EndpointId> {
        let cached = {
            let mut f = self.found.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let stale = f.0.is_none_or(|t| t.elapsed() >= RESOLVE_EVERY);
            if !(refresh && stale) {
                return f.1.clone();
            }
            f.0 = Some(Instant::now());
            f.1.clone()
        };
        let Some(r) = self.inner.rendezvous.clone() else {
            return cached;
        };
        let (inner, id, found, cancel) = (self.inner.clone(), self.id, self.found.clone(), self.cancel.clone());
        self.inner.tasks.spawn(async move {
            let spot = crate::rendezvous::Spot::share(&id);
            let peers = tokio::select! {
                _ = cancel.cancelled() => return,
                p = r.resolve(&spot) => p,
            };
            inner.swarm.add_peers(&id, peers.clone()).await;
            found.lock().unwrap_or_else(std::sync::PoisonError::into_inner).1 = peers;
        });
        cached
    }

    /// Waits after a failed `pick`; `false` = cancelled.
    async fn wait_for_slot(&self, pick: &Pick, backoff: &mut Duration, done: u64, total: u64) -> Result<bool> {
        match pick {
            Pick::Queued => {
                self.set_state(DownloadState::Queued).await?;
                self.progress("Queued", done, total, 0, 0);
                Ok(self.wait(QUEUE_POLL).await)
            }
            _ => {
                self.set_state(DownloadState::WaitingForPeers).await?;
                self.progress("WaitingForPeers", done, total, 0, 0);
                let delay = *backoff;
                *backoff = (*backoff * 2).min(MAX_BACKOFF);
                Ok(self.wait(delay).await)
            }
        }
    }

    async fn drive(&self) -> Result<()> {
        let rec = self.record().await?;
        let invite = InviteV1::decode(&rec.invite)?;
        for p in &invite.providers {
            self.inner.lookup.add_endpoint_info(p.clone());
        }
        let providers: Vec<EndpointId> = invite.providers.iter().map(|p| p.id).collect();
        let root = Hash::from_bytes(self.id);
        if let Some(origin) = providers.first() {
            self.inner
                .swarm
                .join(self.id, *origin, providers.clone())
                .await;
        }
        let dir = store_dir(&rec.target_dir, &self.id);
        let store = FsStore::load(&dir)
            .await
            .map_err(|e| CoreError::Internal(format!("open download store: {e}")))?;
        if let Err(e) = self.apply_list(store.as_ref(), root, &invite).await {
            // Not fatal: the list is fetched from the provider as for a link.
            tracing::warn!("saved file list: {e}");
        }
        // While downloading, the verified part is served to the swarm from this store.
        if self.inner.serve_partial {
            self.inner.provider.serve_partial(&self.id, store.as_ref().clone());
            crate::announce_share(&self.inner, self.id);
        }
        let mut res = self.transfer(&rec, root, &providers, &store, &dir).await;
        if matches!(res, Ok(Outcome::SizesWrong)) {
            tracing::warn!("the sizes in the .qbl file are wrong, asking the sender");
            res = match self.forget_sizes(store.as_ref()).await {
                Ok(()) => self.transfer(&rec, root, &providers, &store, &dir).await,
                Err(e) => Err(e),
            };
        }
        self.inner.provider.unserve_partial(&self.id);
        // Always close the store: it flushes the partial data that makes resume possible.
        let _ = store.shutdown().await;
        self.queue_pos.store(0, Ordering::Relaxed);
        if !matches!(res, Ok(Outcome::Exported(_))) {
            self.inner.swarm.leave(&self.id).await;
        }
        match res? {
            Outcome::Stopped => Ok(()),
            Outcome::SizesWrong => Err(CoreError::Internal("file sizes do not match".into())),
            Outcome::Exported(files) => self.finish(&rec, &invite, root, files, &dir).await,
        }
    }

    /// Puts the list saved by `start_download` into the download store, so that the
    /// metadata step has nothing to fetch.
    async fn apply_list(&self, store: &BlobStore, root: Hash, invite: &InviteV1) -> Result<()> {
        let path = list_path(&self.inner.data_dir, &self.id);
        let packed = match tokio::fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if meta_is_local(store, root).await.map_err(CoreError::Internal)? {
            return Ok(());
        }
        let invite = invite.clone();
        let (hash_seq, meta, sizes) =
            blocking(move || Ok(FileListV1::unpack(&packed, &invite)?.into_parts())).await?;
        store.add_bytes(meta).await.map_err(ierr)?;
        store.add_bytes(hash_seq).await.map_err(ierr)?;
        store_sizes(store, &sizes).await.map_err(CoreError::Internal)
    }

    /// Drops the sizes claimed by the `.qbl` file: the next metadata step gets proven ones.
    async fn forget_sizes(&self, store: &BlobStore) -> Result<()> {
        match tokio::fs::remove_file(list_path(&self.inner.data_dir, &self.id)).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        store.tags().delete(SIZES_TAG).await.map_err(ierr)?;
        Ok(())
    }

    async fn transfer(
        &self,
        rec: &DownloadRecord,
        root: Hash,
        providers: &[EndpointId],
        store: &FsStore,
        dir: &Path,
    ) -> Result<Outcome> {
        let store: &BlobStore = store.as_ref();
        let endpoint = &self.inner.endpoint;
        let mut backoff = Duration::from_secs(1);

        // 1. Collection and sizes.
        self.set_state(DownloadState::Connecting).await?;
        let files = loop {
            let meta_local = meta_is_local(store, root).await.map_err(CoreError::Internal)?;
            let pick = if meta_local {
                Pick::Ready(Vec::new())
            } else {
                tokio::select! {
                    _ = self.cancel.cancelled() => return Ok(Outcome::Stopped),
                    p = self.pick(providers) => p,
                }
            };
            if let Pick::Ready(ready) = &pick {
                let pulled = tokio::select! {
                    _ = self.cancel.cancelled() => return Ok(Outcome::Stopped),
                    r = pull_meta(store, endpoint, root, ready) => r,
                };
                match pulled {
                    Ok(()) => break load_files(store, root).await?,
                    Err(e) => tracing::debug!("metadata: {e}"),
                }
            }
            if !self.wait_for_slot(&pick, &mut backoff, 0, 0).await? {
                return Ok(Outcome::Stopped);
            }
        };

        let selected: Vec<u32> = match &rec.selected {
            Some(s) => s.clone(),
            None => (0..files.len() as u32).collect(),
        };
        if selected.iter().any(|i| *i as usize >= files.len()) {
            return Err(CoreError::InvalidInvite("selected file does not exist".into()));
        }
        let total: u64 = selected.iter().map(|i| files[*i as usize].size).sum();
        self.update(move |r| r.total_bytes = total).await?;
        let request = content_request(root, rec.selected.as_deref());
        // Sizes from a `.qbl` file are only claimed. The speed limit and the free space
        // checks rely on them, so receiving more than they allow stops the attempt.
        let claimed = tokio::fs::try_exists(list_path(&self.inner.data_dir, &self.id)).await?;
        let service: u64 = files.iter().map(|f| f.name.len() as u64 + 64).sum();
        let most = if claimed { total.saturating_add(service).saturating_add(SIZE_SLACK) } else { u64::MAX };

        // 2. Content.
        let mut meter = Meter::new(0);
        let mut last_persist = Instant::now();
        let mut last_have: Option<Instant> = None;
        loop {
            if self.cancel.is_cancelled() {
                return Ok(Outcome::Stopped);
            }
            let local = store
                .remote()
                .local_for_request(request.clone())
                .await
                .map_err(ierr)?;
            let raw_have = local.local_bytes();
            if raw_have > most {
                return Ok(Outcome::SizesWrong);
            }
            let have = raw_have.min(total);
            self.live.store(have, Ordering::Relaxed);
            if local.is_complete() {
                break;
            }
            let remaining = total.saturating_sub(have);
            let available = free_space(&self.inner, &rec.target_dir).await?;
            if available < remaining {
                self.update(move |r| r.downloaded_bytes = have).await?;
                self.set_state(DownloadState::Paused).await?;
                self.inner.bus.emit(CoreEvent::TransferState {
                    id: id_to_hex(&self.id),
                    state: "Paused".into(),
                    error: Some(
                        CoreError::DiskFull {
                            needed: remaining,
                            available,
                        }
                        .to_string(),
                    ),
                });
                return Ok(Outcome::Stopped);
            }

            self.set_state(DownloadState::Connecting).await?;
            let pick = tokio::select! {
                _ = self.cancel.cancelled() => return Ok(Outcome::Stopped),
                p = self.pick(providers) => p,
            };
            let Pick::Ready(ready) = pick else {
                if !self.wait_for_slot(&pick, &mut backoff, have, total).await? {
                    let done = self.live.load(Ordering::Relaxed);
                    self.update(move |r| r.downloaded_bytes = done).await?;
                    return Ok(Outcome::Stopped);
                }
                continue;
            };
            // A partial copy well ahead of us: take its prefix from it first (SC-005).
            let sizes: Vec<u64> = files.iter().map(|f| f.size).collect();
            let prefix = ready
                .iter()
                .filter(|p| !providers.contains(p))
                .filter_map(|p| self.inner.swarm.have_of(&self.id, p).map(|h| (*p, h)))
                .filter(|(_, h)| *h < total && *h >= have + MIN_PREFIX)
                .max_by_key(|(_, h)| *h)
                .and_then(|(p, h)| {
                    prefix_request(root, &sizes, rec.selected.as_deref(), h).map(|r| (p, r))
                });
            let (attempt_req, ready) = match prefix {
                Some((p, r)) => (r, vec![p]),
                None => (request.clone(), ready),
            };
            let from_prefix = attempt_req != request;
            // Progress items count the local part of the attempt's own request.
            let attempt_local = store
                .remote()
                .local_for_request(attempt_req.clone())
                .await
                .map_err(ierr)?
                .local_bytes();
            let peers = ready.len() as u32;
            let tried = ready.clone();
            let mut failed = false;
            let mut progressed = false;
            let mut downloading = false;
            let mut disk_full: Option<(u64, u64)> = None;
            match store
                .downloader(endpoint)
                .download(attempt_req, ready)
                .stream()
                .await
            {
                Err(e) => {
                    tracing::debug!("download start: {e}");
                    failed = true;
                }
                Ok(mut stream) => loop {
                    let item = tokio::select! {
                        _ = self.cancel.cancelled() => {
                            let done = self.live.load(Ordering::Relaxed);
                            self.update(move |r| r.downloaded_bytes = done).await?;
                            return Ok(Outcome::Stopped);
                        }
                        item = stream.next() => item,
                    };
                    match item {
                        None => break,
                        Some(DownloadProgressItem::Progress(n)) => {
                            if !downloading {
                                downloading = true;
                                self.set_state(DownloadState::Downloading).await?;
                            }
                            let received = n.saturating_sub(attempt_local);
                            if raw_have.saturating_add(received) > most {
                                return Ok(Outcome::SizesWrong);
                            }
                            let done = (have + received).min(total);
                            // Download limit: not reading the progress stream holds the
                            // downloader back (bounded channel → QUIC flow control).
                            let prev = self.live.load(Ordering::Relaxed);
                            if done > prev {
                                tokio::select! {
                                    _ = self.cancel.cancelled() => {}
                                    _ = self.inner.download_limit.acquire(done - prev) => {}
                                }
                            }
                            progressed |= done > have;
                            self.live.store(done, Ordering::Relaxed);
                            let rate = meter.update(done);
                            self.progress("Downloading", done, total, rate, peers);
                            if self.inner.serve_partial
                                && done > 0
                                && last_have.is_none_or(|t| t.elapsed() >= HAVE_EVERY)
                            {
                                last_have = Some(Instant::now());
                                self.inner.swarm.set_seeding(&self.id, Some(done)).await;
                            }
                            if last_persist.elapsed() >= PERSIST_EVERY {
                                last_persist = Instant::now();
                                self.update(move |r| r.downloaded_bytes = done).await?;
                                // The disk may fill up during the transfer, not only before.
                                let available = free_space(&self.inner, &rec.target_dir).await?;
                                let needed = total.saturating_sub(done);
                                if available < needed {
                                    disk_full = Some((needed, available));
                                    break;
                                }
                            }
                        }
                        Some(DownloadProgressItem::Error(e)) => {
                            tracing::debug!("download error: {e}");
                            failed = true;
                        }
                        Some(DownloadProgressItem::DownloadError) => failed = true,
                        Some(_) => {}
                    }
                },
            }
            let local = store
                .remote()
                .local_for_request(request.clone())
                .await
                .map_err(ierr)?;
            let done = local.local_bytes().min(total);
            self.live.store(done, Ordering::Relaxed);
            self.update(move |r| r.downloaded_bytes = done).await?;
            if local.is_complete() {
                break;
            }
            if let Some((needed, available)) = disk_full {
                self.set_state(DownloadState::Paused).await?;
                self.inner.bus.emit(CoreEvent::TransferState {
                    id: id_to_hex(&self.id),
                    state: "Paused".into(),
                    error: Some(CoreError::DiskFull { needed, available }.to_string()),
                });
                return Ok(Outcome::Stopped);
            }
            if failed || !progressed {
                tracing::debug!("download attempt failed, retry in {backoff:?}");
            }
            if progressed {
                backoff = Duration::from_secs(1);
                if from_prefix && !failed {
                    // The prefix is here: go on with the rest at once.
                    continue;
                }
            } else {
                // Partial copies that welcomed us but gave nothing (they lack the ranges we
                // need) are skipped for a while; complete seeds and the invite providers
                // are asked again after the usual backoff.
                let until = Instant::now() + PEER_COOLDOWN;
                let mut c = self.cooldown.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                for p in tried.iter().filter(|p| !providers.contains(p)) {
                    if self.inner.swarm.have_of(&self.id, p).is_some_and(|h| h < total) {
                        c.insert(*p, until);
                    }
                }
            }
            let held = self.held_pos.load(Ordering::Relaxed);
            let next = if held > 0 && !progressed {
                self.queue_pos.store(held, Ordering::Relaxed);
                Pick::Queued
            } else {
                Pick::Nobody
            };
            if !self.wait_for_slot(&next, &mut backoff, done, total).await? {
                return Ok(Outcome::Stopped);
            }
        }

        // 3. Every received range is verified while it arrives; here we only make sure that
        // the request is complete before touching the target folder.
        self.set_state(DownloadState::Verifying).await?;
        self.live.store(total, Ordering::Relaxed);
        self.progress("Verifying", total, total, 0, 0);

        // 4. Export.
        self.set_state(DownloadState::Exporting).await?;
        self.progress("Exporting", total, total, 0, 0);
        let names: Vec<&str> = selected.iter().map(|i| files[*i as usize].name.as_str()).collect();
        let targets = plan_export(&rec.target_dir, &names)?;
        let marker = dir.join(EXPORTED_MARKER);
        let exported_before: HashSet<u32> = tokio::fs::read_to_string(&marker)
            .await
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect();
        let mut out = Vec::with_capacity(selected.len());
        for (idx, target) in selected.iter().zip(targets) {
            let file = &files[*idx as usize];
            // The size of a list from a `.qbl` file is only a claim; this one is verified.
            let size = match store.blobs().status(file.hash).await.map_err(ierr)? {
                BlobStatus::Complete { size } => size,
                // Exported before an interruption; the user may have moved it since.
                _ if exported_before.contains(idx) => file.size,
                _ => return Err(CoreError::Internal(format!("{} is not complete", file.name))),
            };
            if self.cancel.is_cancelled() {
                return Ok(Outcome::Stopped);
            }
            if !exported_before.contains(idx) {
                // The target may be a leftover; iroh refuses nothing, but we do not want to
                // merge with old content.
                match tokio::fs::remove_file(&target).await {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
                store
                    .blobs()
                    .export_with_opts(ExportOptions {
                        hash: file.hash,
                        mode: ExportMode::TryReference,
                        target: target.clone(),
                    })
                    .finish()
                    .await
                    .map_err(|e| CoreError::Internal(format!("export {}: {e}", file.name)))?;
                append_line(&marker, &idx.to_string()).await?;
            }
            out.push(ExportedFile {
                name: file.name.clone(),
                path: target,
                size,
            });
        }
        let real: u64 = out.iter().map(|f| f.size).sum();
        if real != total {
            self.update(move |r| r.total_bytes = real).await?;
        }
        Ok(Outcome::Exported(out))
    }

    /// The store is closed. Drop it, remember the files, start seeding, report `Completed`.
    async fn finish(
        &self,
        rec: &DownloadRecord,
        invite: &InviteV1,
        root: Hash,
        files: Vec<ExportedFile>,
        dir: &Path,
    ) -> Result<()> {
        let (dir, id) = (dir.to_path_buf(), self.id);
        let (data_dir, target) = (self.inner.data_dir.clone(), rec.target_dir.clone());
        let manifest = DownloadManifest { files };
        let manifest = blocking(move || {
            remove_store_dir(&dir, &target);
            let path = manifest_path(&data_dir, &id);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let bytes = serde_json::to_vec(&manifest).map_err(ierr)?;
            crate::settings::write_atomic(&path, &bytes)?;
            let _ = std::fs::remove_file(list_path(&data_dir, &id));
            Ok(manifest)
        })
        .await?;
        let total = self.record().await?.total_bytes;
        self.update(move |r| r.downloaded_bytes = total).await?;
        self.set_state(DownloadState::Completed).await?;
        self.progress("Completed", total, total, 0, 0);

        if !(rec.seeding && rec.selected.is_none()) {
            self.inner.swarm.leave(&self.id).await;
        }
        if rec.seeding && rec.selected.is_none() {
            let stamps: Vec<FileStamp> = manifest
                .files
                .iter()
                .map(|f| FileStamp {
                    name: f.name.clone(),
                    path: f.path.clone(),
                    size: f.size,
                    mtime_ns: 0,
                })
                .collect();
            let synthetic = ShareRecord {
                id: self.id,
                name: invite.name.clone(),
                source_path: rec.target_dir.clone(),
                total_size: total,
                file_count: invite.file_count,
                created_at: now_secs(),
                state: ShareState::Active,
                uploaded_bytes: 0,
            };
            let (inner, cancel) = (self.inner.clone(), self.cancel.clone());
            // Not tied to this task: the download is "done" already.
            self.inner.tasks.spawn(async move {
                tokio::select! {
                    _ = cancel.cancelled() => {}
                    _ = seed(inner, root, stamps, synthetic) => {}
                }
            });
        }
        Ok(())
    }
}

async fn append_line(path: &Path, line: &str) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut f = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .await?;
    f.write_all(format!("{line}\n").as_bytes()).await?;
    Ok(())
}

/// Deletes `<target>/.qbl-store/<id>` and the parent when nothing else is left in it.
fn remove_store_dir(dir: &Path, target: &Path) {
    if let Err(e) = std::fs::remove_dir_all(dir)
        && e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!("cannot remove {}: {e}", dir.display());
        }
    // Fails (and that is fine) while other downloads still use the folder.
    let _ = std::fs::remove_dir(target.join(STORE_DIR));
}

/// Serves a completed download from the shares store.
async fn seed(inner: Arc<Inner>, root: Hash, stamps: Vec<FileStamp>, rec: ShareRecord) {
    let tt = match import_collection(inner.blobs.as_ref(), &stamps, |_| {}).await {
        Ok(tt) => tt,
        Err(e) => {
            tracing::warn!("cannot seed {}: {e}", id_to_hex(&rec.id));
            return;
        }
    };
    if tt.hash() != root {
        tracing::warn!("seed of {} differs from the invite, not served", id_to_hex(&rec.id));
        return;
    }
    if let Err(e) = inner.blobs.tags().set(seed_tag(&rec.id), tt.hash_and_format()).await {
        tracing::warn!("cannot tag seed: {e}");
        return;
    }
    let (id, total) = (rec.id, rec.total_size);
    match load_members(inner.blobs.as_ref(), root).await {
        Ok(members) => {
            inner.provider.insert(rec, members, Vec::new(), false);
            inner.swarm.set_seeding(&id, Some(total)).await;
            crate::announce_share(&inner, id);
        }
        Err(e) => tracing::warn!("cannot index seed: {e}"),
    }
}

// ---------------------------------------------------------------------------------------
// Node API
// ---------------------------------------------------------------------------------------

impl Node {
    /// Resolves an invite (a link or the contents of a `.qbl` file): name, size and file
    /// count always; the file list from the file itself or when the provider answers.
    pub async fn inspect_invite(&self, text: &str) -> Result<InvitePreview> {
        let InviteFile { invite, list, list_rejected } = parse_invite(text).await?;
        let mut preview = InvitePreview {
            root_hash: id_to_hex(&invite.root_hash),
            name: invite.name.clone(),
            size: invite.total_size,
            file_count: invite.file_count,
            files: Vec::new(),
            files_known: false,
            list_rejected,
        };
        let files = match &list {
            Some(list) => Some(files_of(list)?),
            None => self.fetch_files(&invite, INSPECT_TIMEOUT).await,
        };
        // The dialog builds the tree recursively; such a share can still be taken whole.
        if let Some(files) = files.filter(|l| !l.iter().any(|f| too_deep(&f.name))) {
            preview.files = files
                .into_iter()
                .map(|f| FileEntry {
                    path: f.name,
                    size: f.size,
                })
                .collect();
            preview.files_known = true;
        }
        Ok(preview)
    }

    /// Collection of an invite through a throw-away in-memory store.
    pub(crate) async fn fetch_files(&self, invite: &InviteV1, timeout: Duration) -> Option<Vec<FileMeta>> {
        for p in &invite.providers {
            self.inner.lookup.add_endpoint_info(p.clone());
        }
        let providers: Vec<EndpointId> = invite.providers.iter().map(|p| p.id).collect();
        let root = Hash::from_bytes(invite.root_hash);
        let mem = MemStore::new();
        let store: &BlobStore = mem.as_ref();
        let fetched = tokio::select! {
            _ = self.inner.cancel.cancelled() => false,
            r = tokio::time::timeout(timeout, pull_meta(store, &self.inner.endpoint, root, &providers)) => {
                matches!(r, Ok(Ok(())))
            }
        };
        let files = if fetched {
            load_files(store, root).await.ok()
        } else {
            None
        };
        let _ = mem.shutdown().await;
        files
    }

    /// Starts (or returns the existing) download of an invite.
    pub async fn start_download(
        &self,
        text: &str,
        target_dir: Option<PathBuf>,
        selected: Option<Vec<u32>>,
    ) -> Result<DownloadRecord> {
        let inner = &self.inner;
        let InviteFile { invite, list, .. } = parse_invite(text).await?;
        let id = invite.root_hash;
        if let Some(rec) = inner.db(move |db| db.get_download(&id)).await? {
            return Ok(self.with_live(rec));
        }
        let settings = inner.settings();
        let target = std::path::absolute(target_dir.unwrap_or(settings.download_dir.clone()))?;
        let selected = selected
            .map(|mut s| {
                s.sort_unstable();
                s.dedup();
                s
            });
        if selected.as_ref().is_some_and(Vec::is_empty) {
            return Err(CoreError::Internal("no files selected".into()));
        }
        let needed = match &selected {
            None => invite.total_size,
            Some(sel) => match match &list {
                Some(list) => Some(files_of(list)?),
                None => self.fetch_files(&invite, INSPECT_TIMEOUT).await,
            } {
                Some(files) => {
                    if sel.iter().any(|i| *i as usize >= files.len()) {
                        return Err(CoreError::InvalidInvite("selected file does not exist".into()));
                    }
                    sel.iter().map(|i| files[*i as usize].size).sum()
                }
                None => 0,
            },
        };
        let t = target.clone();
        let available = blocking(move || {
            std::fs::create_dir_all(&t)?;
            fs4::available_space(&t).map_err(CoreError::Io)
        })
        .await?;
        if available < needed {
            return Err(CoreError::DiskFull { needed, available });
        }
        let rec = DownloadRecord {
            id,
            invite: invite.encode(),
            target_dir: target,
            selected,
            state: DownloadState::Queued,
            downloaded_bytes: 0,
            total_bytes: needed,
            // Channel releases always become seeds; `ChannelOptions::seed = false` stops
            // serving after the check (specs/002-update-channel FR-020).
            seeding: settings.keep_seeding_after_complete || inner.is_channel_root(&id),
        };
        // The list must be there before the record: a restart in between finds both or none.
        if let Some(list) = list {
            let path = list_path(&inner.data_dir, &id);
            blocking(move || {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                crate::settings::write_atomic(&path, &list.pack()?)
            })
            .await?;
        }
        let saved = rec.clone();
        // A concurrent start of the same invite: the first record wins.
        let created = inner
            .db(move |db| match db.get_download(&saved.id)? {
                Some(existing) => Ok(Err(Box::new(existing))),
                None => db.put_download(&saved).map(|()| Ok(())),
            })
            .await?;
        if let Err(existing) = created {
            return Ok(self.with_live(*existing));
        }
        inner.bus.emit(CoreEvent::TransferState {
            id: id_to_hex(&id),
            state: "Queued".into(),
            error: None,
        });
        self.spawn_download(id);
        Ok(rec)
    }

    fn with_live(&self, mut rec: DownloadRecord) -> DownloadRecord {
        if let Some(rt) = self.inner.downloads().get(&rec.id) {
            rec.downloaded_bytes = rt.done.load(Ordering::Relaxed);
        }
        rec
    }

    /// Downloads, newest first is not defined; `downloaded_bytes` is the live counter.
    pub async fn list_downloads(&self) -> Result<Vec<DownloadRecord>> {
        let list = self.inner.db(|db| db.list_downloads()).await?;
        Ok(list.into_iter().map(|r| self.with_live(r)).collect())
    }

    fn spawn_download(&self, id: [u8; 32]) {
        let inner = &self.inner;
        let mut map = inner.downloads();
        if map.contains_key(&id) {
            return;
        }
        let cancel = inner.cancel.child_token();
        let done = Arc::new(AtomicU64::new(0));
        let queue_pos = Arc::new(AtomicU32::new(0));
        let handle = inner.tasks.spawn(run(
            inner.clone(),
            id,
            cancel.clone(),
            done.clone(),
            queue_pos.clone(),
        ));
        map.insert(
            id,
            DownloadRuntime {
                cancel,
                done,
                queue_pos,
                handle: Some(handle),
            },
        );
    }

    /// Cancels the task of a download and waits until it released the store.
    async fn stop_task(&self, id: &[u8; 32]) {
        let rt = self.inner.downloads().remove(id);
        if let Some(mut rt) = rt {
            rt.cancel.cancel();
            if let Some(handle) = rt.handle.take() {
                let _ = handle.await;
            }
        }
    }

    async fn download_record(&self, id: &str) -> Result<DownloadRecord> {
        let id = id_from_hex(id)?;
        self.inner
            .db(move |db| db.get_download(&id))
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("download {}", id_to_hex(&id))))
    }

    async fn set_download_state(&self, id: &[u8; 32], state: DownloadState) -> Result<()> {
        let (name, error) = download_state_name(&state);
        let ev = CoreEvent::TransferState {
            id: id_to_hex(id),
            state: name.to_owned(),
            error,
        };
        let id = *id;
        self.inner
            .db(move |db| {
                if let Some(mut rec) = db.get_download(&id)? {
                    rec.state = state;
                    db.put_download(&rec)?;
                }
                Ok(())
            })
            .await?;
        self.inner.bus.emit(ev);
        Ok(())
    }

    pub async fn pause_download(&self, id: &str) -> Result<()> {
        let rec = self.download_record(id).await?;
        if matches!(rec.state, DownloadState::Completed | DownloadState::Paused) {
            return Ok(());
        }
        self.stop_task(&rec.id).await;
        self.set_download_state(&rec.id, DownloadState::Paused).await
    }

    /// Resumes a paused download (or one that ended with an error).
    pub async fn resume_download(&self, id: &str) -> Result<()> {
        let rec = self.download_record(id).await?;
        if matches!(rec.state, DownloadState::Paused | DownloadState::Error { .. }) {
            self.set_download_state(&rec.id, DownloadState::Queued).await?;
            self.spawn_download(rec.id);
        }
        Ok(())
    }

    /// Forgets the download and its partial data; `delete_files` also deletes what it
    /// exported to the target folder.
    pub async fn remove_download(&self, id: &str, delete_files: bool) -> Result<()> {
        let rec = self.download_record(id).await?;
        self.stop_task(&rec.id).await;
        self.inner.provider.remove(&rec.id);
        self.inner.swarm.leave(&rec.id).await;
        // The tag may not exist; that is fine.
        let _ = self.inner.blobs.tags().delete(seed_tag(&rec.id)).await;
        let (dir, target, data_dir, id) = (
            store_dir(&rec.target_dir, &rec.id),
            rec.target_dir.clone(),
            self.inner.data_dir.clone(),
            rec.id,
        );
        blocking(move || {
            remove_store_dir(&dir, &target);
            let path = manifest_path(&data_dir, &id);
            if delete_files {
                let manifest = std::fs::read(&path)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<DownloadManifest>(&b).ok());
                for file in manifest.into_iter().flat_map(|m| m.files) {
                    if std::fs::remove_file(&file.path).is_ok() {
                        prune_empty_parents(&file.path, &target);
                    }
                }
            }
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(list_path(&data_dir, &id));
            Ok(())
        })
        .await?;
        let id = rec.id;
        self.inner.db(move |db| db.delete_download(&id)).await?;
        self.inner.bus.emit(CoreEvent::TransferState {
            id: id_to_hex(&rec.id),
            state: "Removed".into(),
            error: None,
        });
        Ok(())
    }

    /// Position in a provider queue while the download is `Queued`.
    pub fn download_queue_pos(&self, id: &[u8; 32]) -> Option<u32> {
        let pos = self
            .inner
            .downloads()
            .get(id)
            .map(|rt| rt.queue_pos.load(Ordering::Relaxed))?;
        (pos > 0).then_some(pos)
    }

    /// The original sender stopped the share: stop serving our completed copy (FR-010).
    pub(crate) async fn stop_seeding(&self, id: [u8; 32]) {
        let inner = &self.inner;
        // Releases of update channels ignore `Stopped`: the origin of a synthesized invite
        // is whoever relayed the manifest, not the publisher (specs/002-update-channel R3).
        if inner.is_channel_root(&id) {
            tracing::debug!("ignored Stopped for a channel release {}", id_to_hex(&id));
            return;
        }
        let own = matches!(inner.db(move |db| db.get_share(&id)).await, Ok(Some(_)));
        let rec = inner.db(move |db| db.get_download(&id)).await.ok().flatten();
        if own || rec.is_none() {
            return;
        }
        inner.provider.remove(&id);
        inner.provider.unserve_partial(&id);
        let _ = inner.blobs.tags().delete(seed_tag(&id)).await;
        let _ = inner
            .db(move |db| {
                if let Some(mut r) = db.get_download(&id)? {
                    r.seeding = false;
                    db.put_download(&r)?;
                }
                Ok(())
            })
            .await;
        inner.swarm.leave(&id).await;
        tracing::info!("share {} was stopped by its sender", id_to_hex(&id));
    }

    /// Seeds ask the original sender whether the share still runs: a seed that was
    /// offline when the sender stopped it learns it here (FR-010).
    pub(crate) async fn check_stopped_seeds(&self) {
        let inner = &self.inner;
        let Ok(list) = self.list_downloads().await else {
            return;
        };
        let me = inner.endpoint.id();
        let nickname = inner.nickname();
        for rec in list {
            if rec.state != DownloadState::Completed || !inner.swarm.is_seeding(&rec.id) {
                continue;
            }
            let Some(origin) = InviteV1::decode(&rec.invite)
                .ok()
                .and_then(|i| i.providers.first().map(|p| p.id))
            else {
                continue;
            };
            if origin == me {
                continue;
            }
            let reply =
                crate::hello::ask(&inner.endpoint, origin, &nickname, Some(rec.id), rec.total_bytes, true).await;
            if let Some((crate::hello::Reply::Stopped { signature, .. }, _)) = reply {
                let msg = crate::swarm::Msg::Stopped {
                    root_hash: rec.id,
                    signature,
                };
                if crate::swarm::verify_stopped(&rec.id, &origin, &msg) {
                    self.stop_seeding(rec.id).await;
                }
            }
        }
    }

    /// Files a completed download exported, in collection order.
    pub(crate) async fn exported_files(&self, id: &[u8; 32]) -> Vec<PathBuf> {
        let path = manifest_path(&self.inner.data_dir, id);
        blocking(move || {
            Ok(std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<DownloadManifest>(&b).ok())
                .map(|m| m.files.into_iter().map(|f| f.path).collect())
                .unwrap_or_default())
        })
        .await
        .unwrap_or_default()
    }

    /// Directory of the files of a download (for "open folder"): the first exported file.
    pub async fn download_location(&self, id: &str) -> Result<PathBuf> {
        let rec = self.download_record(id).await?;
        Ok(rec.target_dir)
    }

    /// Peers of a share (clients fetching it) or of a download (providers).
    pub async fn peers_of(&self, id: &str) -> Result<Vec<PeerInfo>> {
        let id = id_from_hex(id)?;
        let rec = self.inner.db(move |db| db.get_download(&id)).await?;
        let Some(rec) = rec else {
            return Ok(self.share_peers(&id).await);
        };
        let invite = InviteV1::decode(&rec.invite)?;
        let live = self.with_live(rec.clone());
        let active = matches!(rec.state, DownloadState::Downloading);
        let mut sources: Vec<EndpointId> = invite.providers.iter().map(|p| p.id).collect();
        for p in self.inner.swarm.providers(&id) {
            if !sources.contains(&p) {
                sources.push(p);
            }
        }
        let mut out = Vec::new();
        for p in sources {
            out.push(PeerInfo {
                endpoint_id: p.to_string(),
                nickname: self.inner.provider.nickname_of(&p),
                conn_type: crate::conn_type(&self.inner, p).await,
                rtt_ms: self.inner.provider.rtt_of(&p),
                down_rate: 0,
                up_rate: 0,
                progress: (live.total_bytes > 0)
                    .then(|| live.downloaded_bytes as f32 / live.total_bytes as f32),
                state: if active { PeerState::Active } else { PeerState::Idle },
            });
        }
        Ok(out)
    }

    /// Restarts unfinished downloads and re-publishes seeds.
    pub(crate) async fn restore_downloads(&self) -> Result<()> {
        let list = self.inner.db(|db| db.list_downloads()).await?;
        for rec in list {
            match rec.state {
                DownloadState::Paused | DownloadState::Error { .. } => {}
                DownloadState::Completed => {
                    if rec.seeding && rec.selected.is_none() {
                        self.restore_seed(&rec).await;
                    }
                }
                _ => self.spawn_download(rec.id),
            }
        }
        Ok(())
    }

    pub(crate) async fn restore_seed(&self, rec: &DownloadRecord) {
        let inner = &self.inner;
        let tagged = matches!(inner.blobs.tags().get(seed_tag(&rec.id)).await, Ok(Some(_)));
        if !tagged {
            return;
        }
        let Ok(invite) = InviteV1::decode(&rec.invite) else {
            return;
        };
        let root = Hash::from_bytes(rec.id);
        let providers: Vec<EndpointId> = invite.providers.iter().map(|p| p.id).collect();
        if let Some(origin) = providers.first() {
            for p in &invite.providers {
                inner.lookup.add_endpoint_info(p.clone());
            }
            inner.swarm.join(rec.id, *origin, providers.clone()).await;
            inner.swarm.set_seeding(&rec.id, Some(rec.total_bytes)).await;
            crate::announce_share(inner, rec.id);
        }
        match load_members(inner.blobs.as_ref(), root).await {
            Ok(members) => inner.provider.insert(
                ShareRecord {
                    id: rec.id,
                    name: invite.name,
                    source_path: rec.target_dir.clone(),
                    total_size: rec.total_bytes,
                    file_count: invite.file_count,
                    created_at: now_secs(),
                    state: ShareState::Active,
                    uploaded_bytes: 0,
                },
                members,
                Vec::new(),
                false,
            ),
            Err(e) => tracing::warn!("cannot restore seed: {e}"),
        }
    }
}

/// Removes empty directories from the parent of `file` up to (excluding) `stop`.
fn prune_empty_parents(file: &Path, stop: &Path) {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d == stop || !d.starts_with(stop) || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_windows_names() {
        assert_eq!(sanitize_component("a<b>c:d\"e|f?g*h"), "a_b_c_d_e_f_g_h");
        assert_eq!(sanitize_component("report. "), "report");
        assert_eq!(sanitize_component("..."), "_");
        assert_eq!(sanitize_component("CON"), "_CON");
        assert_eq!(sanitize_component("nul.txt"), "_nul.txt");
        assert_eq!(sanitize_component("com1"), "_com1");
        assert_eq!(sanitize_component("LPT9.log"), "_LPT9.log");
        assert_eq!(sanitize_component("COM0"), "COM0");
        assert_eq!(sanitize_component("console"), "console");
        assert_eq!(sanitize_component("файл №1.txt"), "файл №1.txt");
        assert_eq!(sanitize_component("tab\there"), "tab_here");
    }

    #[test]
    fn rejects_traversal_and_absolute_names() {
        for bad in ["", "..", "../x", "a/../../x", "/etc/passwd", "a//b", "./a", "a/."] {
            assert!(
                matches!(safe_relative(bad), Err(CoreError::InvalidInvite(_))),
                "{bad:?}"
            );
        }
        // Drive letters and backslashes cannot escape: they are sanitized.
        assert_eq!(safe_relative("C:/x").expect("ok"), PathBuf::from("C_").join("x"));
        assert_eq!(
            safe_relative("..\\x").expect("ok"),
            PathBuf::from(".._x")
        );
        assert_eq!(
            safe_relative("Photos/CON/a.jpg").expect("ok"),
            PathBuf::from("Photos").join("_CON").join("a.jpg")
        );
    }

    #[test]
    fn export_plan_is_unique_and_inside_base() {
        let base = Path::new("base");
        let plan = plan_export(base, &["a/x:y.txt", "a/x_y.txt", "A/X_Y.txt"]).expect("plan");
        assert_eq!(plan[0], base.join("a").join("x_y.txt"));
        assert_eq!(plan[1], base.join("a").join("x_y_1.txt"));
        assert_eq!(plan[2], base.join("A").join("X_Y_2.txt"));
        assert!(plan.iter().all(|p| p.starts_with(base)));
        assert!(plan_export(base, &["ok", "../bad"]).is_err());
    }

    #[test]
    fn requests_address_children_by_offset() {
        let root = Hash::from_bytes([7; 32]);
        let req = content_request(root, Some(&[0, 2]));
        // offsets: 0 = hash seq, 1 = meta, 2 + i = file i.
        let non_empty: Vec<u64> = req.ranges.iter_non_empty_infinite().map(|(i, _)| i).collect();
        assert_eq!(non_empty, [0, 1, 2, 4]);
    }
}
