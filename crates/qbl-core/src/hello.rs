//! `qbl/hello/2`: nicknames and the admission of a receiver to a share (FR-012).
//!
//! One bi-stream per exchange: the client writes a postcard `Hello` and finishes the
//! stream, the server answers with a postcard `Reply`.

use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointId};
use serde::{Deserialize, Serialize};

use crate::share::Provider;

pub const ALPN: &[u8] = b"qbl/hello/2";
const VERSION: u16 = 2;
const MAX_MSG: usize = 4096;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Hello {
    pub version: u16,
    pub nickname: String,
    /// The share the client wants; `None` = only exchange nicknames.
    pub root: Option<[u8; 32]>,
    /// Bytes of the share the client already has (progress shown to the sender).
    pub have: u64,
    /// Only asks whether the share is still served (a seed checking for `Stopped`):
    /// takes no slot or queue place and is not shown as a receiver.
    pub probe: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Reply {
    Welcome { nickname: String },
    /// All slots of the share are taken; 1-based position in the queue.
    Busy { nickname: String, queue_pos: u32 },
    /// Not served here (unknown, paused or broken share).
    NotServed { nickname: String },
    /// The original sender stopped the share: its signature of the `Stopped` payload.
    Stopped { nickname: String, signature: Vec<u8> },
}

impl Reply {
    pub(crate) fn nickname(&self) -> &str {
        match self {
            Reply::Welcome { nickname }
            | Reply::Busy { nickname, .. }
            | Reply::NotServed { nickname }
            | Reply::Stopped { nickname, .. } => nickname,
        }
    }
}

/// Server side.
#[derive(Clone)]
pub(crate) struct HelloHandler {
    pub provider: Arc<Provider>,
    /// Signs the proof that a share was stopped by us.
    pub key: iroh::SecretKey,
}

impl std::fmt::Debug for HelloHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HelloHandler")
    }
}

impl ProtocolHandler for HelloHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let peer = conn.remote_id();
        let served = tokio::time::timeout(TIMEOUT, async {
            let (mut send, mut recv) = conn.accept_bi().await.map_err(AcceptError::from_err)?;
            let bytes = recv.read_to_end(MAX_MSG).await.map_err(AcceptError::from_err)?;
            let hello: Hello = postcard::from_bytes(&bytes).map_err(AcceptError::from_err)?;
            let mut reply = self.provider.on_hello(peer, &hello);
            self.provider.record_rtt(peer, &conn);
            if let (Reply::NotServed { nickname }, Some(root)) = (&reply, hello.root)
                && self.provider.is_stopped(&root)
            {
                reply = Reply::Stopped {
                    nickname: nickname.clone(),
                    signature: crate::swarm::stopped_signature(&root, &self.key),
                };
            }
            let out = postcard::to_stdvec(&reply).map_err(AcceptError::from_err)?;
            send.write_all(&out).await.map_err(AcceptError::from_err)?;
            send.finish()?;
            Ok::<_, AcceptError>(())
        })
        .await;
        match served {
            Ok(r) => r?,
            Err(_) => return Ok(()),
        }
        // Let the client read the reply and close.
        let _ = tokio::time::timeout(TIMEOUT, conn.closed()).await;
        Ok(())
    }
}

/// Client side: asks `peer` about `root`; also the round-trip time of the connection.
/// `None` when the peer is unreachable or speaks something else.
pub(crate) async fn ask(
    endpoint: &Endpoint,
    peer: EndpointId,
    nickname: &str,
    root: Option<[u8; 32]>,
    have: u64,
    probe: bool,
) -> Option<(Reply, Option<u32>)> {
    let exchange = async {
        let conn = endpoint.connect(peer, ALPN).await.ok()?;
        let (mut send, mut recv) = conn.open_bi().await.ok()?;
        let hello = Hello {
            version: VERSION,
            nickname: nickname.to_owned(),
            root,
            have,
            probe,
        };
        send.write_all(&postcard::to_stdvec(&hello).ok()?).await.ok()?;
        send.finish().ok()?;
        let bytes = recv.read_to_end(MAX_MSG).await.ok()?;
        let rtt = crate::share::conn_rtt(&conn);
        conn.close(0u32.into(), b"bye");
        postcard::from_bytes::<Reply>(&bytes).ok().map(|r| (r, rtt))
    };
    tokio::time::timeout(TIMEOUT, exchange).await.ok().flatten()
}
