//! Networking: iroh `Endpoint` + `Router` (blobs, gossip, custom ALPNs), relay choice,
//! discovery, connection kind and status. Takes everything as parameters (no identity/settings).
//!
//! Discovery: n0 DNS/pkarr (`presets::N0`) by default. TODO: mDNS (LAN) lives in the separate
//! crate `iroh-mdns-address-lookup` which is not part of the pinned set; add it via
//! [`NetBuilder::memory_lookup`]-style hook once the crate is vendored.

use std::net::SocketAddr;

use iroh::{
    Endpoint, EndpointId, RelayMode, RelayUrl, SecretKey, Watcher,
    address_lookup::MemoryLookup,
    endpoint::{QuicTransportConfig, VarInt, presets},
    protocol::{DynProtocolHandler, Router},
};
use iroh_blobs::{BlobsProtocol, api::Store, provider::events::EventSender};
use iroh_gossip::Gossip;

use crate::error::{CoreError, Result};

/// Bytes a sender may have in flight on one stream, i.e. per round trip. A share is
/// downloaded over one stream, and the default of noq (1.25 MB) caps it at 21 MB/s with
/// a round trip of 59 ms; 16 MiB is enough for 1 Gbit/s up to about 130 ms.
const STREAM_WINDOW: u32 = 16 * 1024 * 1024;
/// The same for all streams of a connection: bounds the memory one peer can take.
const CONNECTION_WINDOW: u32 = 64 * 1024 * 1024;

/// Which relay servers to use.
#[derive(Debug, Clone, Default)]
pub enum RelayChoice {
    /// Public n0 relays.
    #[default]
    Default,
    /// Own relay server.
    Custom(RelayUrl),
    /// No relay (tests, LAN-only).
    Disabled,
}

impl RelayChoice {
    /// Parses a user-supplied relay URL.
    pub fn custom(url: &str) -> Result<Self> {
        url.parse::<RelayUrl>()
            .map(Self::Custom)
            .map_err(|e| CoreError::Network(format!("bad relay url {url:?}: {e}")))
    }

    fn mode(&self) -> RelayMode {
        match self {
            Self::Default => RelayMode::Default,
            Self::Custom(u) => RelayMode::custom([u.clone()]),
            Self::Disabled => RelayMode::Disabled,
        }
    }
}

/// Endpoint configuration.
#[derive(Debug, Clone)]
pub struct NetConfig {
    pub secret_key: SecretKey,
    pub relay: RelayChoice,
    /// Use n0 DNS/pkarr address lookup (publish + resolve). Disable in tests.
    pub n0_discovery: bool,
    /// Bind to these local addresses instead of all interfaces (tests: `127.0.0.1:0`).
    pub bind_addrs: Vec<SocketAddr>,
}

impl NetConfig {
    pub fn new(secret_key: SecretKey, relay: RelayChoice) -> Self {
        Self {
            secret_key,
            relay,
            n0_discovery: true,
            bind_addrs: Vec::new(),
        }
    }
}

/// How we currently reach a remote endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ConnKind {
    Direct,
    Relay,
    Mixed,
    None,
}

/// Snapshot for the UI indicator.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct NetStatus {
    pub online: bool,
    /// Configured custom relay (None for default/disabled).
    pub relay_url: Option<String>,
    /// Relay we are currently homed on.
    pub home_relay: Option<String>,
    pub direct_addrs_count: usize,
}

/// Test switch for manual relay checks (quickstart §9): with `QBL_FORCE_RELAY=1` in the
/// environment the endpoint has no IP transports, so it can only talk through the relay.
/// Off by default; never set it in production.
fn force_relay() -> bool {
    std::env::var("QBL_FORCE_RELAY").is_ok_and(|v| v == "1")
}

/// Builder: protocols must be registered before the router starts.
pub struct NetBuilder {
    cfg: NetConfig,
    blobs: Option<BlobsProtocol>,
    extra: Vec<(Vec<u8>, Box<dyn DynProtocolHandler>)>,
    lookup: Option<MemoryLookup>,
}

impl NetBuilder {
    /// Serve (and fetch) blobs from `store`; `events` = provider hooks (limits, throttling).
    pub fn blobs(mut self, store: &Store, events: Option<EventSender>) -> Self {
        self.blobs = Some(BlobsProtocol::new(store, events));
        self
    }

    /// Registers an additional ALPN handler (room-sync, hello, ...).
    pub fn accept(
        mut self,
        alpn: impl AsRef<[u8]>,
        handler: impl Into<Box<dyn DynProtocolHandler>>,
    ) -> Self {
        self.extra.push((alpn.as_ref().to_vec(), handler.into()));
        self
    }

    /// Adds an in-memory address lookup (tests / known peers cache).
    pub fn memory_lookup(mut self, lookup: MemoryLookup) -> Self {
        self.lookup = Some(lookup);
        self
    }

    pub async fn bind(self) -> Result<Net> {
        let cfg = self.cfg;
        let mut b = if cfg.n0_discovery {
            Endpoint::builder(presets::N0)
        } else {
            Endpoint::builder(presets::Minimal)
        }
        .secret_key(cfg.secret_key.clone())
        .transport_config(
            QuicTransportConfig::builder()
                .stream_receive_window(VarInt::from_u32(STREAM_WINDOW))
                .receive_window(VarInt::from_u32(CONNECTION_WINDOW))
                .build(),
        )
        .relay_mode(cfg.relay.mode());
        if force_relay() {
            // No IP transports: every connection goes through the relay.
            tracing::warn!("QBL_FORCE_RELAY=1: direct paths are disabled, relay only");
            b = b.clear_ip_transports();
        } else if !cfg.bind_addrs.is_empty() {
            b = b.clear_ip_transports();
            for a in &cfg.bind_addrs {
                b = b
                    .bind_addr(*a)
                    .map_err(|e| CoreError::Network(format!("bind addr {a}: {e}")))?;
            }
        }
        if let Some(l) = self.lookup {
            b = b.address_lookup(l);
        }
        let endpoint = b
            .bind()
            .await
            .map_err(|e| CoreError::Network(format!("bind: {e}")))?;

        let gossip = Gossip::builder().spawn(endpoint.clone());
        let mut rb = Router::builder(endpoint)
            .accept(iroh_gossip::ALPN, gossip.clone());
        if let Some(blobs) = &self.blobs {
            rb = rb.accept(iroh_blobs::ALPN, blobs.clone());
        }
        for (alpn, h) in self.extra {
            rb = rb.accept(alpn, h);
        }
        Ok(Net {
            router: rb.spawn(),
            gossip,
            relay: cfg.relay,
        })
    }
}

/// Running network stack.
pub struct Net {
    router: Router,
    gossip: Gossip,
    relay: RelayChoice,
}

impl Net {
    pub fn builder(cfg: NetConfig) -> NetBuilder {
        NetBuilder {
            cfg,
            blobs: None,
            extra: Vec::new(),
            lookup: None,
        }
    }

    pub fn endpoint(&self) -> &Endpoint {
        self.router.endpoint()
    }

    pub fn id(&self) -> EndpointId {
        self.router.endpoint().id()
    }

    pub fn gossip(&self) -> &Gossip {
        &self.gossip
    }

    /// Kind of path currently in use to `id` (based on active transport addresses).
    pub async fn conn_type(&self, id: EndpointId) -> ConnKind {
        use iroh::endpoint::TransportAddrUsage;
        let Some(info) = self.endpoint().remote_info(id).await else {
            return ConnKind::None;
        };
        let (mut ip, mut relay) = (false, false);
        for a in info.addrs() {
            if !matches!(a.usage(), TransportAddrUsage::Active) {
                continue;
            }
            ip |= a.addr().is_ip();
            relay |= a.addr().is_relay();
        }
        match (ip, relay) {
            (true, true) => ConnKind::Mixed,
            (true, false) => ConnKind::Direct,
            (false, true) => ConnKind::Relay,
            (false, false) => ConnKind::None,
        }
    }

    pub fn net_status(&self) -> NetStatus {
        let ep = self.endpoint();
        let home = ep.home_relay_status().get();
        let connected = home.iter().find(|r| r.is_connected());
        let direct_addrs_count = ep.addr().ip_addrs().count();
        let relay_url = match &self.relay {
            RelayChoice::Custom(u) => Some(u.to_string()),
            _ => None,
        };
        let online = match self.relay {
            RelayChoice::Disabled => direct_addrs_count > 0,
            _ => connected.is_some(),
        };
        NetStatus {
            online,
            relay_url,
            home_relay: connected.map(|r| r.url().to_string()),
            direct_addrs_count,
        }
    }

    /// Stops protocols (blobs store is shut down by its handler) and closes the endpoint.
    pub async fn shutdown(self) -> Result<()> {
        self.close().await
    }

    /// Same as [`Net::shutdown`] but through a shared reference.
    pub async fn close(&self) -> Result<()> {
        self.router
            .shutdown()
            .await
            .map_err(|e| CoreError::Internal(format!("router shutdown: {e}")))?;
        self.router.endpoint().close().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh_blobs::store::fs::FsStore;

    fn cfg() -> NetConfig {
        let mut c = NetConfig::new(SecretKey::generate(), RelayChoice::Disabled);
        c.n0_discovery = false;
        c.bind_addrs = vec!["127.0.0.1:0".parse().expect("addr")];
        c
    }

    #[tokio::test]
    async fn bind_status_conn_type_shutdown() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let lookup = MemoryLookup::new();
        let store = FsStore::load(tmp.path().join("s")).await.map_err(|e| CoreError::Internal(e.to_string()))?;
        let a = Net::builder(cfg())
            .blobs(&store, None)
            .memory_lookup(lookup.clone())
            .bind()
            .await?;
        let b = Net::builder(cfg()).memory_lookup(lookup.clone()).bind().await?;
        let st = a.net_status();
        assert!(st.online && st.direct_addrs_count > 0 && st.home_relay.is_none());
        assert_eq!(b.conn_type(a.id()).await, ConnKind::None);

        lookup.add_endpoint_info(a.endpoint().addr());
        let conn = b
            .endpoint()
            .connect(a.id(), iroh_gossip::ALPN)
            .await
            .map_err(|e| CoreError::Network(e.to_string()))?;
        assert_eq!(b.conn_type(a.id()).await, ConnKind::Direct);
        drop(conn);
        b.shutdown().await?;
        a.shutdown().await
    }
}
