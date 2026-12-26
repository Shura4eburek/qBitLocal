//! Update channels (specs/002-update-channel): a room that only accepts manifests signed
//! by the publisher. The archive of a release is a one-file share; downloads go through
//! the cache of the channel and a copy is placed at the destination after a BLAKE3 check.
//!
//! 003 adds signed documents (`document`, `ChannelEvent::Document`) and files by hash
//! (`fetch_blob`, `provide`): specs/003-channel-docs-blobs.
//!
//! Contracts: specs/002-update-channel/contracts/embed-api.md,
//! specs/003-channel-docs-blobs/contracts/embed-api.md.

pub mod announce;
mod blob;
pub mod doc;
mod docs;
mod http;
pub mod manifest;
mod publish;
mod release;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use iroh::EndpointId;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub use self::manifest::{PublisherPub, PublisherSecret, SignedManifest};
pub use self::blob::{BlobProgress, BlobSource, ProvideReport};
pub use self::publish::{DocOutcome, PublishOutcome, PublishRequest};
pub use iroh_blobs::Hash;
pub use self::release::DownloadProgress;
use crate::room::ChannelIn;
use crate::room::event::{Body, SignedEvent, Unsigned};
use crate::room::id::RoomSecret;
pub use crate::store::ChannelRole;
use crate::store::{ChannelRecord, Store};
use crate::{CoreError, Node, NodeConfig, RelayChoice, now_secs};

const SOURCES_EVERY: Duration = Duration::from_secs(2);
/// Least time between two peer lookups of `refresh`.
const RESOLVE_GAP: Duration = Duration::from_secs(5);

/// Options of [`Channel::open`] / [`Channel::open_on`].
#[derive(Debug, Clone)]
pub struct ChannelOptions {
    /// Node data (only [`Channel::open`], which starts its own node).
    pub data_dir: PathBuf,
    /// Relay of the own node (only [`Channel::open`]).
    pub relay: RelayChoice,
    /// Versions kept in the cache.
    pub keep: u8,
    /// Serve downloaded versions to the other members while the channel is open.
    pub seed: bool,
    /// Download every new version into the cache right away (seed nodes).
    pub auto_download: bool,
    /// How long a download waits for a source before [`ChannelError::NoSources`].
    pub source_timeout: Duration,
    pub role: ChannelRole,
    /// Known members to try besides the rendezvous record.
    pub bootstrap: Vec<EndpointId>,
    /// Announce this node as a mirror: `fetch_blob` of the others asks mirrors first.
    pub mirror: bool,
    /// Re-scan interval of directories given to `provide` / `provide_all`.
    pub rescan_every: Duration,
}

impl ChannelOptions {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            relay: RelayChoice::Default,
            keep: 1,
            seed: true,
            auto_download: false,
            source_timeout: Duration::from_secs(120),
            role: ChannelRole::Client,
            bootstrap: Vec::new(),
            mirror: false,
            rescan_every: blob::RESCAN_EVERY,
        }
    }

    /// Defaults of a seed node: 3 versions, automatic downloads.
    pub fn seed(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            keep: 3,
            auto_download: true,
            role: ChannelRole::Seed,
            ..Self::new(data_dir)
        }
    }
}

/// A checked manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// `blake3(payload ‖ signature)` of the signed manifest.
    pub id: [u8; 32],
    pub version: semver::Version,
    pub build_id: String,
    pub file_name: String,
    pub size: u64,
    pub blake3: [u8; 32],
    pub collection_root: [u8; 32],
    pub notes: String,
    pub published_at: u64,
}

/// State of a release in this node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseState {
    Downloading,
    /// In the cache, checked, served.
    Verified,
    /// Removed from the cache.
    Pruned,
    Failed(String),
}

#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ChannelEvent {
    /// A valid manifest with a version above every version seen before.
    NewVersion(Manifest),
    Sources { count: u32 },
    ReleaseState { version: semver::Version, state: ReleaseState },
    /// A new current document of `kind` (content downloaded and checked).
    Document { kind: String },
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    #[error("invalid channel id")]
    InvalidChannelId,
    #[error("invalid publisher key")]
    InvalidPublisherKey,
    #[error("nobody of the channel is online")]
    NoSources,
    #[error("bad manifest: {0}")]
    BadSignature(&'static str),
    #[error("the data does not match its blake3 hash")]
    HashMismatch,
    #[error("not enough disk space: need {needed} bytes, available {available}")]
    DiskFull { needed: u64, available: u64 },
    #[error("cancelled")]
    Cancelled,
    #[error("version {version} is not above the latest {latest}")]
    VersionNotGreater { version: String, latest: String },
    #[error("version {0} was already published with another archive")]
    VersionConflict(String),
    #[error("invalid manifest: {0}")]
    InvalidManifest(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("network: {0}")]
    Network(String),
    #[error("document of {size} bytes is above 4 MiB")]
    DocTooLarge { size: u64 },
    #[error("document {kind}: seq {seq} is not above the latest {latest}")]
    SeqNotGreater { kind: String, seq: u64, latest: u64 },
    #[error("invalid document kind (1..=32 of [a-z0-9._-])")]
    InvalidKind,
}

impl From<CoreError> for ChannelError {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::DiskFull { needed, available } => Self::DiskFull { needed, available },
            CoreError::Io(e) => Self::Io(e),
            CoreError::Cancelled => Self::Cancelled,
            CoreError::RoomNotFound => Self::NoSources,
            other => Self::Network(other.to_string()),
        }
    }
}

pub type ChannelResult<T> = std::result::Result<T, ChannelError>;

/// Offline check of a signed manifest: signature, channel and field limits.
pub fn verify_manifest(signed: &[u8], channel_id: &str, publisher_pubkey: &str) -> ChannelResult<Manifest> {
    let id = RoomSecret::parse(channel_id).map_err(|_| ChannelError::InvalidChannelId)?;
    let publisher = PublisherPub::parse(publisher_pubkey).map_err(|_| ChannelError::InvalidPublisherKey)?;
    let signed: SignedManifest =
        postcard::from_bytes(signed).map_err(|_| ChannelError::BadSignature("decode"))?;
    let topic = *id.channel_room().topic_id().as_bytes();
    check(&signed, &topic, &publisher)
}

fn check(signed: &SignedManifest, topic: &[u8; 32], publisher: &PublisherPub) -> ChannelResult<Manifest> {
    let m = signed
        .verify(topic, publisher)
        .map_err(|r| ChannelError::BadSignature(r.as_str()))?;
    let version = m
        .semver()
        .ok_or(ChannelError::BadSignature("limits"))?;
    Ok(Manifest {
        id: signed.id(),
        version,
        build_id: m.build_id,
        file_name: m.file_name,
        size: m.size,
        blake3: m.blake3,
        collection_root: m.collection_root,
        notes: m.notes,
        published_at: m.published_at,
    })
}

/// Collection roots of every stored channel release (node start: `Stopped` is ignored
/// for them even before the channel is opened again).
pub(crate) fn stored_roots(db: &Store) -> std::collections::HashSet<[u8; 32]> {
    let mut out = std::collections::HashSet::new();
    for rec in db.list_channels().unwrap_or_default() {
        let room = RoomSecret(rec.id).channel_room();
        let mut after = None;
        loop {
            let page = db
                .room_events_after::<SignedEvent>(&room.0, after, 1000)
                .unwrap_or_default();
            if page.is_empty() {
                break;
            }
            for (key, signed) in &page {
                after = Some(*key);
                // Stored events were checked on ingest.
                if let Ok(ev) = postcard::from_bytes::<Unsigned>(&signed.payload)
                    && let Body::Release { manifest } = ev.body
                    && let Some(body) = manifest.payload.get(1..)
                    && let Ok(m) = postcard::from_bytes::<manifest::ManifestV1>(body)
                {
                    out.insert(m.collection_root);
                }
            }
        }
    }
    out
}

#[derive(Default)]
struct State {
    known: HashMap<[u8; 32], (Manifest, SignedManifest)>,
    /// Highest version: (version, manifest id). Never decreases.
    highest: Option<(semver::Version, [u8; 32])>,
}

pub(crate) struct Shared {
    node: Node,
    own_node: bool,
    id: RoomSecret,
    room: RoomSecret,
    topic: [u8; 32],
    publisher: PublisherPub,
    opts: ChannelOptions,
    state: Mutex<State>,
    events: broadcast::Sender<ChannelEvent>,
    /// Receiver created with `events`, handed to the first `subscribe()`.
    first_events: Mutex<Option<broadcast::Receiver<ChannelEvent>>>,
    cancels: Mutex<HashMap<[u8; 32], CancellationToken>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// Documents and blobs (003).
    ext: blob::Ext,
}

/// An open update channel. Cheap to clone.
#[derive(Clone)]
pub struct Channel {
    shared: Arc<Shared>,
}

impl Channel {
    /// Starts an own node in `opts.data_dir` and opens the channel on it. Does not wait
    /// for the network.
    pub async fn open(id: &str, publisher_pubkey: &str, opts: ChannelOptions) -> ChannelResult<Channel> {
        // Check the arguments before a node takes the data directory.
        RoomSecret::parse(id).map_err(|_| ChannelError::InvalidChannelId)?;
        PublisherPub::parse(publisher_pubkey).map_err(|_| ChannelError::InvalidPublisherKey)?;
        let mut cfg = NodeConfig::new(&opts.data_dir, &opts.data_dir);
        cfg.relay = Some(opts.relay.clone());
        let node = Node::start(cfg).await?;
        match Self::open_inner(node.clone(), true, id, publisher_pubkey, opts).await {
            Ok(ch) => Ok(ch),
            Err(e) => {
                node.shutdown().await;
                Err(e)
            }
        }
    }

    /// Opens the channel on a running node (`data_dir` and `relay` of `opts` are ignored).
    pub async fn open_on(node: &Node, id: &str, publisher_pubkey: &str, opts: ChannelOptions) -> ChannelResult<Channel> {
        Self::open_inner(node.clone(), false, id, publisher_pubkey, opts).await
    }

    async fn open_inner(
        node: Node,
        own_node: bool,
        id: &str,
        publisher_pubkey: &str,
        opts: ChannelOptions,
    ) -> ChannelResult<Channel> {
        let id = RoomSecret::parse(id).map_err(|_| ChannelError::InvalidChannelId)?;
        let publisher = PublisherPub::parse(publisher_pubkey).map_err(|_| ChannelError::InvalidPublisherKey)?;
        let room = id.channel_room();
        let inner = node.inner.clone();
        let rec = {
            let (role, keep) = (opts.role, opts.keep.max(1));
            inner
                .db(move |db| {
                    let rec = match db.get_channel(&id.0)? {
                        Some(mut r) => {
                            if r.publisher != *publisher.as_bytes() {
                                // Another publisher key for the same ID: start over.
                                r.publisher = *publisher.as_bytes();
                                r.highest = None;
                            }
                            r.role = role;
                            r.keep = keep;
                            r
                        }
                        None => ChannelRecord {
                            id: id.0,
                            publisher: *publisher.as_bytes(),
                            role,
                            keep,
                            highest: None,
                            last_published: None,
                            joined_at: now_secs(),
                        },
                    };
                    db.put_channel(&rec)?;
                    Ok(rec)
                })
                .await?
        };
        let rx = inner
            .rooms
            .open_channel(room, publisher, opts.bootstrap.clone())
            .await?;
        // Events of the catch-up started by `open` wait for the first `subscribe()`.
        let (events, first) = broadcast::channel(64);
        let mut state = State::default();
        if let Some((v, mid)) = &rec.highest
            && let Ok(v) = semver::Version::parse(v)
        {
            state.highest = Some((v, *mid));
        }
        let shared = Arc::new(Shared {
            topic: *room.topic_id().as_bytes(),
            node,
            own_node,
            id,
            room,
            publisher,
            opts,
            state: Mutex::new(state),
            events,
            first_events: Mutex::new(Some(first)),
            cancels: Mutex::new(HashMap::new()),
            tasks: Mutex::new(Vec::new()),
            ext: blob::Ext::default(),
        });
        let channel = Channel { shared };
        channel
            .shared
            .ext
            .mirror
            .store(channel.shared.opts.mirror, std::sync::atomic::Ordering::Relaxed);
        for signed in channel.shared.node.inner.rooms.channel_manifests(&room) {
            channel.on_manifest(signed, false);
        }
        channel.load_docs().await;
        channel.push_announce(false).await;
        channel.spawn_loop(rx);
        channel.resume_cached().await;
        Ok(channel)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Channel ID text.
    pub fn id(&self) -> String {
        self.shared.id.display()
    }

    /// The node the channel runs on.
    pub fn node(&self) -> &Node {
        &self.shared.node
    }

    /// Last valid version from the local state; does not block.
    pub fn latest(&self) -> Option<Manifest> {
        let st = self.state();
        let (_, id) = st.highest.as_ref()?;
        st.known.get(id).map(|(m, _)| m.clone())
    }

    /// All valid manifests known locally, newest first.
    pub fn versions(&self) -> Vec<Manifest> {
        let mut list: Vec<Manifest> = self.state().known.values().map(|(m, _)| m.clone()).collect();
        list.sort_by(|a, b| b.version.cmp(&a.version).then(a.id.cmp(&b.id)));
        list
    }

    /// The first call also gets the events sent since `open` (the catch-up at open).
    pub fn subscribe(&self) -> broadcast::Receiver<ChannelEvent> {
        self.shared
            .first_events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or_else(|| self.shared.events.subscribe())
    }

    /// Online members of the channel (without us).
    pub fn sources(&self) -> u32 {
        u32::try_from(self.online().len()).unwrap_or(u32::MAX)
    }

    /// Endpoints of the online members (without us).
    pub fn online(&self) -> Vec<EndpointId> {
        self.shared.node.inner.rooms.online_peers(&self.shared.room)
    }

    /// Catches up with the online members (up to `timeout`), then returns [`Self::latest`].
    /// `Err(NoSources)` when nobody answered, even if a version is known locally.
    pub async fn refresh(&self, timeout: Duration) -> ChannelResult<Option<Manifest>> {
        let rooms = &self.shared.node.inner.rooms;
        let started = std::time::Instant::now();
        let mut answered = false;
        let mut next_resolve = started;
        while !answered && started.elapsed() < timeout {
            // A lookup (rendezvous resolve + publish) at most every RESOLVE_GAP; between
            // them only the result of the background lookup is checked.
            if std::time::Instant::now() >= next_resolve {
                next_resolve = std::time::Instant::now() + RESOLVE_GAP;
                let left = timeout.saturating_sub(started.elapsed());
                let n = tokio::time::timeout(left, rooms.channel_resolve(&self.shared.room, &self.shared.opts.bootstrap))
                    .await
                    .unwrap_or(0);
                answered = n > 0;
            }
            // A pull of the background lookup (started by `open`) counts too.
            answered = answered || rooms.channel_last_answer(&self.shared.room).is_some_and(|t| t >= started);
            if !answered {
                tokio::time::sleep(Duration::from_millis(500).min(timeout.saturating_sub(started.elapsed()))).await;
            }
        }
        for signed in rooms.channel_manifests(&self.shared.room) {
            self.on_manifest(signed, true);
        }
        for signed in rooms.channel_docs(&self.shared.room) {
            self.on_doc(signed, None);
        }
        if !answered {
            return Err(ChannelError::NoSources);
        }
        Ok(self.latest())
    }

    /// Takes a manifest from the log; `notify` = emit `NewVersion` for a new highest one.
    fn on_manifest(&self, signed: SignedManifest, notify: bool) {
        let Ok(m) = check(&signed, &self.shared.topic, &self.shared.publisher) else {
            return;
        };
        self.shared.node.inner.add_channel_root(m.collection_root);
        let new_highest = {
            let mut st = self.state();
            if st.known.contains_key(&m.id) {
                return;
            }
            st.known.insert(m.id, (m.clone(), signed));
            let higher = match &st.highest {
                None => true,
                Some((v, id)) => {
                    if m.version == *v && m.id != *id {
                        tracing::warn!(version = %m.version, "two manifests with the same version");
                        if m.id < *id {
                            st.highest = Some((m.version.clone(), m.id));
                        }
                        false
                    } else {
                        m.version > *v
                    }
                }
            };
            if higher {
                st.highest = Some((m.version.clone(), m.id));
            }
            higher
        };
        if new_highest {
            tracing::info!(version = %m.version, "release.new");
            let (id, version, mid) = (self.shared.id, m.version.to_string(), m.id);
            let inner = self.shared.node.inner.clone();
            self.spawn(async move {
                let _ = inner
                    .db(move |db| {
                        if let Some(mut r) = db.get_channel(&id.0)? {
                            r.highest = Some((version, mid));
                            db.put_channel(&r)?;
                        }
                        Ok(())
                    })
                    .await;
            });
            if notify {
                let _ = self.shared.events.send(ChannelEvent::NewVersion(m.clone()));
            }
            if self.shared.opts.auto_download {
                let this = self.clone();
                self.spawn(async move { this.auto_download(m).await });
            }
        }
    }

    fn spawn_loop(&self, mut rx: mpsc::UnboundedReceiver<ChannelIn>) {
        let this = self.clone();
        let cancel = self.shared.node.inner.cancel.clone();
        let task = tokio::spawn(async move {
            let mut tick = tokio::time::interval(SOURCES_EVERY);
            let mut last_sources = u32::MAX;
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    m = rx.recv() => match m {
                        Some(ChannelIn::Release(signed)) => this.on_manifest(signed, true),
                        Some(ChannelIn::Doc { doc, from }) => this.on_doc(doc, Some(from)),
                        None => break,
                    },
                    _ = tick.tick() => {
                        let online = this.online();
                        let count = u32::try_from(online.len()).unwrap_or(u32::MAX);
                        if count != last_sources {
                            last_sources = count;
                            let _ = this.shared.events.send(ChannelEvent::Sources { count });
                        }
                        this.feed_swarm(&online).await;
                        this.retry_docs();
                    }
                }
            }
        });
        self.shared.tasks.lock().unwrap_or_else(PoisonError::into_inner).push(task);
    }

    /// Spawns a task of this channel: aborted (and awaited) by [`Self::close`], so that no
    /// clone of the node outlives the channel.
    pub(crate) fn spawn(&self, fut: impl std::future::Future<Output = ()> + Send + 'static) {
        let task = tokio::spawn(fut);
        let mut tasks = self.shared.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        tasks.retain(|t| !t.is_finished());
        tasks.push(task);
    }

    fn emit_state(&self, version: &semver::Version, state: ReleaseState) {
        let _ = self.shared.events.send(ChannelEvent::ReleaseState {
            version: version.clone(),
            state,
        });
    }

    /// The signed form of a known manifest (to relay it or to check it offline).
    pub fn signed(&self, id: &[u8; 32]) -> Option<SignedManifest> {
        self.state().known.get(id).map(|(_, s)| s.clone())
    }

    /// Channel topic (the `channel` field of its manifests).
    pub fn topic(&self) -> [u8; 32] {
        self.shared.topic
    }

    /// Test hook: broadcasts any manifest with any Lamport time, unchecked.
    #[doc(hidden)]
    pub async fn debug_broadcast(&self, manifest: SignedManifest, lamport: u64) {
        self.shared
            .node
            .inner
            .rooms
            .debug_broadcast_release(&self.shared.room, manifest, lamport)
            .await;
    }

    /// Leaves the channel. An own node is shut down; the cache stays for the next open.
    pub async fn close(self) {
        let tasks: Vec<JoinHandle<()>> = std::mem::take(&mut *self.shared.tasks.lock().unwrap_or_else(PoisonError::into_inner));
        for t in &tasks {
            t.abort();
        }
        for t in tasks {
            let _ = t.await;
        }
        for (_, token) in self.shared.cancels.lock().unwrap_or_else(PoisonError::into_inner).drain() {
            token.cancel();
        }
        self.cancel_all_blobs();
        self.stop_serving().await;
        self.stop_dirs().await;
        self.stop_docs();
        self.shared.node.inner.rooms.close_channel(&self.shared.room);
        if self.shared.own_node {
            self.shared.node.shutdown().await;
        }
    }
}
