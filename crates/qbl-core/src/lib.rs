//! qBitLocal core: P2P transfers and rooms on top of iroh.
//!
//! [`Node`] is the facade used by the Tauri layer: it owns identity, settings, the
//! persistent state, the blob stores and the network stack.

pub mod download;
pub mod error;
pub mod events;
pub mod identity;
pub mod invite;
pub mod limits;
pub mod net;
pub mod settings;
pub mod share;
pub mod store;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iroh::address_lookup::MemoryLookup;
use iroh::{Endpoint, EndpointAddr, EndpointId};
use iroh_blobs::store::fs::FsStore;
use serde::Serialize;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

pub use error::{CoreError, Result};
pub use events::{CoreEvent, PeerInfo, ProgressItem, TransferKind};
pub use net::{NetStatus, RelayChoice};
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
}

impl NodeConfig {
    pub fn new(data_dir: impl Into<PathBuf>, config_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            config_dir: config_dir.into(),
            relay: None,
            bind_addrs: Vec::new(),
            memory_lookup: None,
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
    pub handle: Option<JoinHandle<()>>,
}

pub(crate) struct Inner {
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

pub(crate) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// Turns an error of an iroh API into [`CoreError::Internal`].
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
        let net = Net::builder(net_cfg)
            .blobs(&blobs, Some(events))
            .memory_lookup(lookup.clone())
            .bind()
            .await?;
        let endpoint = net.endpoint().clone();

        let inner = Arc::new(Inner {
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
        });
        let node = Node { inner };
        node.restore_shares().await?;
        node.restore_downloads().await?;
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
        Ok(settings)
    }

    pub fn net_status(&self) -> NetStatus {
        self.inner.net.net_status()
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
            let mut n = 0u32;
            loop {
                tokio::select! {
                    _ = inner.cancel.cancelled() => break,
                    _ = tick.tick() => {}
                }
                inner.provider.tick().await;
                n = n.wrapping_add(1);
                if n % 2 == 0 {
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
