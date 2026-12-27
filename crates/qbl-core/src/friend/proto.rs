//! `qbl/friend/1`: redeeming a friend code and "removed you" (contracts/formats.md).
//!
//! One bi-stream, frames = `u32 LE length` + postcard, ≤ 4096 bytes. The identity of the
//! client is the authenticated `remote_id` of the connection, never a field of a message.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Boxed future of a backend call.
pub(crate) type BoxFuture<T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>;

pub const ALPN: &[u8] = b"qbl/friend/1";
pub(crate) const VERSION: u16 = 1;
const MAX_FRAME: usize = 4096;
const STEP_TIMEOUT: Duration = Duration::from_secs(10);
const REMOVED_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum FriendReq {
    Redeem { version: u16, token: [u8; 16], nickname: String },
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum FriendResp {
    Accepted { nickname: String },
    Used,
    Expired,
    Revoked,
    Unknown,
    Ok,
}

/// What the server side needs from the friends service.
pub(crate) trait FriendBackend: Send + Sync + 'static {
    fn on_redeem(
        &self,
        client: EndpointId,
        token: [u8; 16],
        nickname: String,
    ) -> BoxFuture<FriendResp>;
    fn on_removed(&self, client: EndpointId);
}

/// Late-bound backend: the handler is registered before the friends service exists.
#[derive(Default)]
pub(crate) struct LateFriends(pub OnceLock<Arc<dyn FriendBackend>>);

#[derive(Clone)]
pub(crate) struct FriendHandler {
    pub backend: Arc<LateFriends>,
}

impl std::fmt::Debug for FriendHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FriendHandler")
    }
}

async fn write<T: Serialize>(send: &mut SendStream, msg: &T) -> Option<()> {
    let bytes = postcard::to_stdvec(msg).ok()?;
    if bytes.len() > MAX_FRAME {
        return None;
    }
    let len = u32::try_from(bytes.len()).ok()?;
    send.write_all(&len.to_le_bytes()).await.ok()?;
    send.write_all(&bytes).await.ok()
}

async fn read<T: DeserializeOwned>(recv: &mut RecvStream) -> Option<T> {
    let step = async {
        let mut len = [0u8; 4];
        recv.read_exact(&mut len).await.ok()?;
        let len = u32::from_le_bytes(len) as usize;
        if len > MAX_FRAME {
            return None;
        }
        let mut buf = vec![0u8; len];
        recv.read_exact(&mut buf).await.ok()?;
        postcard::from_bytes(&buf).ok()
    };
    tokio::time::timeout(STEP_TIMEOUT, step).await.ok().flatten()
}

impl ProtocolHandler for FriendHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let client = conn.remote_id();
        let (mut send, mut recv) = conn.accept_bi().await.map_err(AcceptError::from_err)?;
        let Some(backend) = self.backend.0.get().cloned() else {
            return Ok(());
        };
        if let Some(req) = read::<FriendReq>(&mut recv).await {
            let resp = match req {
                FriendReq::Redeem { version, token, nickname } => {
                    if version != VERSION {
                        FriendResp::Unknown
                    } else {
                        let nickname: String = nickname.chars().take(64).collect();
                        backend.on_redeem(client, token, nickname).await
                    }
                }
                FriendReq::Removed => {
                    backend.on_removed(client);
                    FriendResp::Ok
                }
            };
            let _ = write(&mut send, &resp).await;
        }
        let _ = send.finish();
        let _ = tokio::time::timeout(STEP_TIMEOUT, conn.closed()).await;
        Ok(())
    }
}

async fn exchange(endpoint: &Endpoint, addr: EndpointAddr, req: &FriendReq, timeout: Duration) -> Option<FriendResp> {
    let run = async {
        let conn = endpoint.connect(addr, ALPN).await.ok()?;
        let (mut send, mut recv) = conn.open_bi().await.ok()?;
        write(&mut send, req).await?;
        let _ = send.finish();
        let resp = read::<FriendResp>(&mut recv).await;
        conn.close(0u32.into(), b"done");
        resp
    };
    tokio::time::timeout(timeout, run).await.ok().flatten()
}

/// Redeems `token` at its creator. `None` = the creator could not be reached.
pub(crate) async fn redeem(
    endpoint: &Endpoint,
    creator: EndpointAddr,
    token: [u8; 16],
    nickname: String,
) -> Option<FriendResp> {
    let req = FriendReq::Redeem { version: VERSION, token, nickname };
    exchange(endpoint, creator, &req, STEP_TIMEOUT * 2).await
}

/// Best effort: tells a former friend that we removed them.
pub(crate) async fn notify_removed(endpoint: &Endpoint, friend: EndpointId) -> bool {
    exchange(endpoint, EndpointAddr::new(friend), &FriendReq::Removed, REMOVED_TIMEOUT)
        .await
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_fit_and_roundtrip() {
        let req = FriendReq::Redeem { version: VERSION, token: [7; 16], nickname: "я".repeat(64) };
        let bytes = postcard::to_stdvec(&req).unwrap();
        assert!(bytes.len() <= MAX_FRAME);
        assert_eq!(postcard::from_bytes::<FriendReq>(&bytes).unwrap(), req);
        for resp in [
            FriendResp::Accepted { nickname: "a".into() },
            FriendResp::Used,
            FriendResp::Expired,
            FriendResp::Revoked,
            FriendResp::Unknown,
            FriendResp::Ok,
        ] {
            let b = postcard::to_stdvec(&resp).unwrap();
            assert_eq!(postcard::from_bytes::<FriendResp>(&b).unwrap(), resp);
        }
    }
}
