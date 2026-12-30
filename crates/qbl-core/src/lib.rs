//! qBitLocal core: P2P transfers and rooms on top of iroh.
//!
//! [`Node`] is the facade used by the Tauri layer: it owns identity, settings, the
//! persistent state, the blob stores and the network stack.

pub mod channel;
pub mod download;
pub mod error;
pub mod events;
pub mod friend;
pub(crate) mod hello;
pub mod identity;
pub mod invite;
pub mod invite_file;
pub mod limits;
pub mod net;
pub(crate) mod rendezvous;
pub mod room;
pub(crate) mod sealed;
pub mod settings;
pub mod share;
pub mod store;
pub(crate) mod swarm;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iroh::address_lookup::MemoryLookup;
use iroh::{Endpoint, EndpointAddr};
use iroh_blobs::store::fs::FsStore;
use serde::Serialize;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

pub use error::{CoreError, Result};
pub use events::{CoreEvent, PeerInfo, ProgressItem, TransferKind};
pub use net::{NetStatus, RelayChoice};
pub use iroh::EndpointId;
pub use rendezvous::MemoryRendezvous;
pub use settings::Settings;

use events::{EventBus, ProgressBatcher};
use identity::Identity;
use net::{Net, NetConfig};
use store::Store;

/// Everything the node needs to start. Paths must already include the profile suffix
/// (`QBL_PROFILE`), the node does not look at the environment.
#[derive(Debug, Clone)]
pub struct NodeConfig {
    /// Identity, `state.redb`, blob store of shares, manifests.
    pub data_dir: PathBuf,
    /// `settings.json`.
    pub config_dir: PathBuf,
    /// Overrides the relay from the settings (tests: `Some(RelayChoice::Disabled)`,
    /// which also switches n0 discovery off).
    pub relay: Option<RelayChoice>,
    /// Local addresses to bind to instead of all interfaces (tests: `127.0.0.1:0`).
    pub bind_addrs: Vec<SocketAddr>,
    /// Address lookup shared between nodes in tests; addresses from invites are added to it.
    pub memory_lookup: Option<MemoryLookup>,
    /// Overrides `idle_disconnect_min` of the settings (tests: a second).
    pub idle_disconnect: Option<Duration>,
    /// Rendezvous shared between in-process nodes instead of pkarr (tests).
    pub memory_rendezvous: Option<MemoryRendezvous>,
    /// Serve the verified part of downloads in progress to the swarm (tests can turn it off).
    pub serve_partial: bool,
    /// Free disk space reported instead of the real one (tests).
    pub free_space: Option<Arc<AtomicU64>>,
}

impl NodeConfig {
    pub fn new(data_dir: impl Into<PathBuf>, config_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            config_dir: config_dir.into(),
            relay: None,
            bind_addrs: Vec::new(),
            memory_lookup: None,
            idle_disconnect: None,
            memory_rendezvous: None,
            serve_partial: true,
            free_space: None,
        }
    }
}

/// `identity_get` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IdentityInfo {
    pub endpoint_id: String,
    pub nickname: String,
}

/// A running download task.
pub(crate) struct DownloadRuntime {
    pub cancel: CancellationToken,
    /// Live number of downloaded bytes (the database is updated less often).
    pub done: Arc<AtomicU64>,
    /// Position in a provider queue while `Queued`, 0 otherwise.
    pub queue_pos: Arc<std::sync::atomic::AtomicU32>,
    pub handle: Option<JoinHandle<()>>,
}

/// (is_share, id) of a transfer paused by [`Node::pause_all`].
pub(crate) type PausedEntry = (bool, [u8; 32]);

pub(crate) struct Inner {
    /// Shares being prepared (hashed), by source path: cancelled by `cancel_share_create`.
    pub preparing: Mutex<HashMap<PathBuf, CancellationToken>>,
    /// See [`NodeConfig::serve_partial`].
    pub serve_partial: bool,
    /// See [`NodeConfig::free_space`].
    pub free_space: Option<Arc<AtomicU64>>,
    pub data_dir: PathBuf,
    pub config_dir: PathBuf,
    pub identity: RwLock<Identity>,
    pub settings: RwLock<Settings>,
    pub db: Arc<Store>,
    /// Blob store of the shares (`<data>/blobs`).
    pub blobs: FsStore,
    pub net: Net,
    pub endpoint: Endpoint,
    pub lookup: MemoryLookup,
    pub bus: EventBus,
    pub progress: ProgressBatcher,
    pub provider: Arc<share::Provider>,
    /// Cancelled on shutdown; every background task is a child of it.
    pub cancel: CancellationToken,
    pub tasks: TaskTracker,
    pub downloads: Mutex<HashMap<[u8; 32], DownloadRuntime>>,
    pub closed: AtomicBool,
    pub swarm: swarm::Swarm,
    /// Share/download open in the UI: its peers are pushed every second.
    pub watched: Mutex<Option<[u8; 32]>>,
    pub idle_override: Option<Duration>,
    pub rooms: room::Rooms,
    pub friends: friend::Friends,
    /// Global download limit.
    pub download_limit: Arc<limits::RateLimiter>,
    /// `relay_url` and `use_dht` the network was started with.
    pub started_net: (Option<String>, bool),
    /// Transfers paused by [`Node::pause_all`], resumed by [`Node::resume_all`]:
    /// (is_share, id).
    pub paused_all: Mutex<Option<Vec<PausedEntry>>>,
    /// Rendezvous records of rooms and shares; `None` without network (tests).
    pub rendezvous: Option<Arc<rendezvous::Rendezvous>>,
    /// Collection roots of update channel releases: `Stopped` is ignored for them.
    pub channel_roots: Mutex<std::collections::HashSet<[u8; 32]>>,
}

impl Inner {
    /// Runs a blocking database operation off the async threads.
    pub(crate) async fn db<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Store) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        run_db(self.db.clone(), f).await
    }

    pub(crate) fn settings(&self) -> Settings {
        self.settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Applies the connection limits of the current settings to the provider.
    pub(crate) fn apply_limits(&self) {
        let s = self.settings();
        self.provider.upload.set_rate(s.upload_limit_kbps.saturating_mul(1024));
        self.download_limit.set_rate(s.download_limit_kbps.saturating_mul(1024));
        self.provider.set_limits(share::ConnLimits {
            max_connections_total: s.max_connections_total,
            max_peers_per_share: s.max_peers_per_share,
            idle_disconnect: self
                .idle_override
                .unwrap_or(Duration::from_secs(u64::from(s.idle_disconnect_min.max(1)) * 60)),
        });
    }

    pub(crate) fn is_channel_root(&self, root: &[u8; 32]) -> bool {
        self.channel_roots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(root)
    }

    pub(crate) fn add_channel_root(&self, root: [u8; 32]) {
        self.channel_roots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(root);
    }

    pub(crate) fn nickname(&self) -> String {
        self.identity
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .nickname
            .clone()
    }

    pub(crate) fn downloads(&self) -> std::sync::MutexGuard<'_, HashMap<[u8; 32], DownloadRuntime>> {
        self.downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) async fn run_db<T, F>(db: Arc<Store>, f: F) -> Result<T>
where
    F: FnOnce(&Store) -> Result<T> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(move || f(&db))
        .await
        .map_err(|e| CoreError::Internal(format!("blocking task: {e}")))?
}

/// Runs a blocking closure off the async threads.
pub(crate) async fn blocking<T, F>(f: F) -> Result<T>
where
    F: FnOnce() -> Result<T> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::Internal(format!("blocking task: {e}")))?
}

/// Puts this node into the rendezvous record of a share, in background (T067): lets
/// receivers find seeds when the original sender is offline.
pub(crate) fn announce_share(inner: &Arc<Inner>, root: [u8; 32]) {
    let Some(r) = inner.rendezvous.clone() else {
        return;
    };
    let me = inner.endpoint.id();
    let cancel = inner.cancel.clone();
    inner.tasks.spawn(async move {
        let spot = rendezvous::Spot::share(&root);
        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = r.announce(&spot, me, &[]) => {}
        }
    });
}

/// Background ticks (seconds) between re-announcements of served shares.
const SHARE_ANNOUNCE_EVERY: u32 = 10 * 60;
/// Background ticks between the checks that the senders of our seeds did not stop them;
/// the first one runs 10 s after start.
const STOPPED_CHECK_EVERY: u32 = 5 * 60;

/// Gap between background ticks that means the computer slept.
const WAKE_GAP: Duration = Duration::from_secs(10);

pub(crate) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// Turns an error of an iroh API into [`CoreError::Internal`].
/// HTTP client with the compiled-in `webpki-roots` (no platform verifier: Android has no
/// JVM in Termux, and the result is the same on every target).
pub(crate) fn http_client_builder() -> std::result::Result<reqwest::ClientBuilder, String> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(reqwest::Client::builder().tls_backend_preconfigured(tls))
}

pub(crate) fn ierr(e: impl std::fmt::Display) -> CoreError {
    CoreError::Internal(e.to_string())
}

/// Lower-case hex of a share/download id (the root hash).
pub fn id_to_hex(id: &[u8; 32]) -> String {
    data_encoding::HEXLOWER.encode(id)
}

/// Parses [`id_to_hex`] output.
pub fn id_from_hex(text: &str) -> Result<[u8; 32]> {
    let bytes = data_encoding::HEXLOWER
        .decode(text.trim().to_ascii_lowercase().as_bytes())
        .map_err(|_| CoreError::NotFound(format!("bad id {text:?}")))?;
    <[u8; 32]>::try_from(bytes.as_slice())
        .map_err(|_| CoreError::NotFound(format!("bad id {text:?}")))
}

/// Facade of the core. Cheap to clone.
#[derive(Clone)]
pub struct Node {
    pub(crate) inner: Arc<Inner>,
}

impl Node {
    /// Starts the node and restores active shares and unfinished downloads.
    pub async fn start(cfg: NodeConfig) -> Result<Self> {
        let NodeConfig {
            data_dir,
            config_dir,
            relay,
            bind_addrs,
            memory_lookup,
            idle_disconnect,
            memory_rendezvous,
            serve_partial,
            free_space,
        } = cfg;

        let (identity, settings, db) = {
            let (d, c) = (data_dir.clone(), config_dir.clone());
            blocking(move || {
                let identity = Identity::load_or_create(&d)?;
                let settings = Settings::load(&c)?;
                let db = Store::open(&d)?;
                Ok((identity, settings, db))
            })
            .await?
        };
        let db = Arc::new(db);

        let relay = match (relay, &settings.relay_url) {
            (Some(r), _) => r,
            (None, Some(url)) => RelayChoice::custom(url)?,
            (None, None) => RelayChoice::Default,
        };
        let blobs = FsStore::load(data_dir.join("blobs"))
            .await
            .map_err(|e| CoreError::Internal(format!("open blob store: {e}")))?;

        let bus = EventBus::new();
        let progress = ProgressBatcher::spawn(bus.clone());
        let provider = Arc::new(share::Provider::new(
            db.clone(),
            bus.clone(),
            progress.clone(),
        ));
        let events = provider.spawn_events();

        let lookup = memory_lookup.unwrap_or_default();
        let mut net_cfg = NetConfig::new(identity.secret_key.clone(), relay.clone());
        net_cfg.n0_discovery = !matches!(relay, RelayChoice::Disabled);
        net_cfg.bind_addrs = bind_addrs;
        provider.set_nickname(&identity.nickname);
        let gate = share::BlobsGate {
            store: blobs.as_ref().clone(),
            events,
            provider: provider.clone(),
        };
        let sync_backend = Arc::new(room::LateBackend::default());
        let friend_backend = Arc::new(friend::proto::LateFriends::default());
        let rendezvous = match memory_rendezvous {
            Some(m) => Some(Arc::new(rendezvous::Rendezvous::Memory(m))),
            None if matches!(relay, RelayChoice::Disabled) => None,
            None => rendezvous::Rendezvous::pkarr(settings.use_dht).map(Arc::new),
        };
        let net = Net::builder(net_cfg)
            .accept(iroh_blobs::ALPN, gate)
            .accept(hello::ALPN, hello::HelloHandler {
                provider: provider.clone(),
                key: identity.secret_key.clone(),
            })
            .accept(room::sync::ALPN, room::sync::SyncHandler {
                backend: sync_backend.clone(),
            })
            .accept(friend::proto::ALPN, friend::proto::FriendHandler {
                backend: friend_backend.clone(),
            })
            .memory_lookup(lookup.clone())
            .bind()
            .await?;
        let endpoint = net.endpoint().clone();
        let (swarm, swarm_events) =
            swarm::Swarm::new(net.gossip().clone(), identity.secret_key.clone());

        let started_net = (settings.relay_url.clone(), settings.use_dht);
        let rooms = room::Rooms::new(
            identity.secret_key.clone(),
            net.gossip().clone(),
            endpoint.clone(),
            db.clone(),
            bus.clone(),
            identity.nickname.clone(),
            rendezvous.clone(),
        );
        provider.set_online_check(rooms.online_check());
        let backend: Arc<dyn room::sync::SyncBackend> = rooms.shared.clone();
        let _ = sync_backend.0.set(backend);
        let friends = friend::Friends::new(
            identity.secret_key.clone(),
            endpoint.clone(),
            lookup.clone(),
            db.clone(),
            bus.clone(),
            room::Rooms { shared: rooms.shared.clone() },
        );
        let _ = friend_backend.0.set(friends.backend());

        let channel_roots = Mutex::new(channel::stored_roots(&db));
        let inner = Arc::new(Inner {
            channel_roots,
            data_dir,
            config_dir,
            identity: RwLock::new(identity),
            settings: RwLock::new(settings),
            db,
            blobs,
            net,
            endpoint,
            lookup,
            bus,
            progress,
            provider,
            cancel: CancellationToken::new(),
            tasks: TaskTracker::new(),
            downloads: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            swarm,
            watched: Mutex::new(None),
            idle_override: idle_disconnect,
            rooms,
            friends,
            download_limit: Arc::default(),
            started_net,
            paused_all: Mutex::new(None),
            rendezvous,
            serve_partial,
            free_space,
            preparing: Mutex::new(HashMap::new()),
        });
        inner.apply_limits();
        let node = Node { inner };
        node.spawn_swarm_events(swarm_events);
        node.restore_shares().await?;
        node.restore_downloads().await?;
        node.inner.rooms.restore().await?;
        node.spawn_background();
        Ok(node)
    }

    /// Stops downloads (partial data stays on disk), flushes state and closes the network.
    pub async fn shutdown(&self) {
        let inner = &self.inner;
        if inner.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        inner.cancel.cancel();
        inner.tasks.close();
        inner.tasks.wait().await;
        inner.swarm.shutdown().await;
        inner.rooms.shutdown().await;
        inner.provider.flush().await;
        if let Err(e) = inner.net.close().await {
            tracing::warn!("network shutdown: {e}");
        }
        // The blobs handler already closed the store; a second call is harmless.
        let _ = inner.blobs.shutdown().await;
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.inner.bus.subscribe()
    }

    pub fn identity(&self) -> IdentityInfo {
        let id = self
            .inner
            .identity
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        IdentityInfo {
            endpoint_id: id.secret_key.public().to_string(),
            nickname: id.nickname.clone(),
        }
    }

    pub fn endpoint_id(&self) -> EndpointId {
        self.inner.net.id()
    }

    /// Current address of the endpoint (what goes into invites).
    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.inner.endpoint.addr()
    }

    pub async fn set_nickname(&self, nickname: &str) -> Result<IdentityInfo> {
        let mut identity = self
            .inner
            .identity
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let nickname = nickname.to_owned();
        let identity = blocking(move || {
            identity.set_nickname(&nickname)?;
            Ok(identity)
        })
        .await?;
        *self
            .inner
            .identity
            .write()
            .unwrap_or_else(PoisonError::into_inner) = identity;
        self.inner.provider.set_nickname(&self.inner.nickname());
        self.inner.rooms.set_nickname(&self.inner.nickname());
        Ok(self.identity())
    }

    pub fn settings(&self) -> Settings {
        self.inner.settings()
    }

    /// Validates, saves and applies the settings. A changed relay needs a restart.
    pub async fn set_settings(&self, settings: Settings) -> Result<Settings> {
        let dir = self.inner.config_dir.clone();
        let to_save = settings.clone();
        blocking(move || to_save.save(&dir)).await?;
        *self
            .inner
            .settings
            .write()
            .unwrap_or_else(PoisonError::into_inner) = settings.clone();
        self.inner.apply_limits();
        Ok(settings)
    }

    /// `relay_url`/`use_dht` changed since start: they apply after a restart.
    pub fn restart_required(&self) -> bool {
        let s = self.inner.settings();
        (s.relay_url, s.use_dht) != self.inner.started_net
    }

    /// Whether [`Node::pause_all`] is in effect.
    pub fn is_paused_all(&self) -> bool {
        self.inner
            .paused_all
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Pauses every active share and running download (tray "Pause all").
    pub async fn pause_all(&self) -> Result<()> {
        use store::{DownloadState, ShareState};
        let mut paused = Vec::new();
        for share in self.list_shares().await? {
            if share.state == ShareState::Active {
                self.pause_share(&id_to_hex(&share.id)).await?;
                paused.push((true, share.id));
            }
        }
        for dl in self.list_downloads().await? {
            let running = matches!(
                dl.state,
                DownloadState::Queued
                    | DownloadState::Connecting
                    | DownloadState::Downloading
                    | DownloadState::WaitingForPeers
            );
            if running {
                self.pause_download(&id_to_hex(&dl.id)).await?;
                paused.push((false, dl.id));
            }
        }
        let mut slot = self.inner.paused_all.lock().unwrap_or_else(PoisonError::into_inner);
        slot.get_or_insert_with(Vec::new).extend(paused);
        Ok(())
    }

    /// Resumes what [`Node::pause_all`] paused.
    pub async fn resume_all(&self) -> Result<()> {
        let paused = self
            .inner
            .paused_all
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or_default();
        for (is_share, id) in paused {
            let hex = id_to_hex(&id);
            let res = if is_share {
                self.resume_share(&hex).await
            } else {
                self.resume_download(&hex).await
            };
            if let Err(e) = res {
                tracing::debug!("resume_all {hex}: {e}");
            }
        }
        Ok(())
    }

    pub fn net_status(&self) -> NetStatus {
        self.inner.net.net_status()
    }

    /// The share/download open in the UI (`peers_watch`); `None` = none.
    pub fn watch_peers(&self, id: Option<&str>) -> Result<()> {
        let id = id.map(id_from_hex).transpose()?;
        *self.inner.watched.lock().unwrap_or_else(PoisonError::into_inner) = id;
        Ok(())
    }

    /// Test hook: broadcasts a `Stopped` for `id` signed with *this* node's key, which is
    /// a forgery unless this node is the original sender.
    #[doc(hidden)]
    pub async fn debug_broadcast_stopped(&self, id: &str) -> Result<()> {
        let id = id_from_hex(id)?;
        let key = self
            .inner
            .identity
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .secret_key
            .clone();
        self.inner
            .swarm
            .broadcast_raw(&id, &swarm::Msg::stopped(&id, &key))
            .await;
        Ok(())
    }

    /// Reacts to signed `Stopped` messages: a seed stops serving, its files stay.
    fn spawn_swarm_events(&self, mut rx: tokio::sync::mpsc::UnboundedReceiver<swarm::SwarmEvent>) {
        let node = self.clone();
        self.inner.tasks.spawn(async move {
            loop {
                let ev = tokio::select! {
                    _ = node.inner.cancel.cancelled() => break,
                    ev = rx.recv() => ev,
                };
                match ev {
                    Some(swarm::SwarmEvent::Stopped(id)) => node.stop_seeding(id).await,
                    None => break,
                }
            }
        });
    }

    /// How we reach `id` at the moment.
    pub async fn conn_type(&self, id: EndpointId) -> events::ConnType {
        conn_type(&self.inner, id).await
    }

    /// Periodic tasks: share statistics and network status changes.
    fn spawn_background(&self) {
        let inner = self.inner.clone();
        self.inner.tasks.spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut last_status: Option<NetStatus> = None;
            let mut last_tick = std::time::Instant::now();
            let mut n = 0u32;
            loop {
                tokio::select! {
                    _ = inner.cancel.cancelled() => break,
                    _ = tick.tick() => {}
                }
                inner.provider.tick().await;
                n = n.wrapping_add(1);
                // A long gap between 1-second ticks = the computer slept: rebind sockets
                // and look for paths again instead of waiting for timeouts.
                if last_tick.elapsed() > WAKE_GAP {
                    tracing::info!("resumed after sleep, refreshing the network");
                    inner.endpoint.network_change().await;
                }
                last_tick = std::time::Instant::now();
                inner.rooms.tick(n).await;
                inner.friends.tick(n).await;
                if n.is_multiple_of(30) {
                    inner.swarm.announce().await;
                }
                if n.is_multiple_of(SHARE_ANNOUNCE_EVERY) {
                    for root in inner.provider.served_roots() {
                        announce_share(&inner, root);
                    }
                }
                if n % STOPPED_CHECK_EVERY == 10 {
                    let node = Node { inner: inner.clone() };
                    let cancel = inner.cancel.clone();
                    inner.tasks.spawn(async move {
                        tokio::select! {
                            _ = cancel.cancelled() => {}
                            _ = node.check_stopped_seeds() => {}
                        }
                    });
                }
                let watched = *inner.watched.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(id) = watched {
                    let node = Node { inner: inner.clone() };
                    if let Ok(peers) = node.peers_of(&id_to_hex(&id)).await {
                        inner.bus.emit(CoreEvent::PeersUpdate {
                            id: id_to_hex(&id),
                            peers,
                        });
                    }
                }
                if n.is_multiple_of(2) {
                    let status = inner.net.net_status();
                    if last_status.as_ref() != Some(&status) {
                        inner.bus.emit(CoreEvent::NetStatus {
                            online: status.online,
                            relay_url: status.relay_url.clone(),
                            home_relay: status.home_relay.clone(),
                            direct_addrs_count: status.direct_addrs_count,
                        });
                        last_status = Some(status);
                    }
                }
            }
        });
    }
}

pub(crate) async fn conn_type(inner: &Inner, id: EndpointId) -> events::ConnType {
    use events::ConnType;
    use net::ConnKind;
    match inner.net.conn_type(id).await {
        ConnKind::Direct => ConnType::Direct,
        ConnKind::Relay => ConnType::Relay,
        ConnKind::Mixed => ConnType::Mixed,
        ConnKind::None => ConnType::None,
    }
}

/// Existing directory the free space of `path` can be measured on.
pub(crate) fn existing_ancestor(path: &Path) -> &Path {
    path.ancestors()
        .find(|p| p.exists())
        .unwrap_or_else(|| Path::new("."))
}
