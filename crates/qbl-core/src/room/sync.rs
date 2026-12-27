//! `qbl/room-sync/1`: catch-up of a room log from an online member (contracts/formats.md).
//!
//! One bi-stream, length-prefixed postcard frames:
//! client `Hello{topic}` → server `Challenge{nonce}` → client `Proof` →
//! server `Accepted | RoomFull | Denied` → client `Request{after, limit}` →
//! server `Batch{events, more}` → (repeat `Request` while `more`).

use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointId};
use serde::{Deserialize, Serialize};
use serde::de::DeserializeOwned;

use super::crypto::sync_proof;
use super::event::SignedEvent;
use super::id::RoomSecret;
use crate::store::EventKey;

pub const ALPN: &[u8] = b"qbl/room-sync/1";
pub const MAX_BATCH: u32 = 1000;
const MAX_FRAME: usize = 8 * 1024 * 1024;
const STEP_TIMEOUT: Duration = Duration::from_secs(15);
/// Upper bound of one catch-up, to not loop forever on a misbehaving peer.
pub(crate) const MAX_EVENTS: usize = 100_000;

#[derive(Debug, Serialize, Deserialize)]
enum ClientMsg {
    Hello { topic: [u8; 32] },
    Proof { proof: [u8; 32] },
    Request { after: Option<EventKey>, limit: u32 },
}

#[derive(Debug, Serialize, Deserialize)]
enum ServerMsg {
    Challenge { nonce: [u8; 32] },
    Unknown,
    Accepted,
    RoomFull,
    Denied,
    Batch { events: Vec<SignedEvent>, more: bool },
}

/// What the server side needs from the rooms.
pub(crate) trait SyncBackend: Send + Sync + 'static {
    fn room_by_topic(&self, topic: &[u8; 32]) -> Option<RoomSecret>;
    /// `false` while saved rooms are still loading: no "unknown" answers yet, a
    /// direct chat would read one as "the friend removed you".
    fn restored(&self) -> bool {
        true
    }
    /// `false` = the room is full for this (unknown) client.
    fn admit(&self, room: &RoomSecret, client: &EndpointId) -> bool;
    fn events_after(
        &self,
        room: &RoomSecret,
        after: Option<EventKey>,
        limit: usize,
    ) -> Vec<(EventKey, SignedEvent)>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PullError {
    RoomFull,
    /// The peer answered that it does not know the room (a friend who removed the chat).
    Unknown,
    /// Unreachable or the exchange failed.
    Failed,
}

async fn write<T: Serialize>(send: &mut SendStream, msg: &T) -> Option<()> {
    let bytes = postcard::to_stdvec(msg).ok()?;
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

#[derive(Clone)]
pub(crate) struct SyncHandler {
    pub backend: Arc<dyn SyncBackend>,
}

impl std::fmt::Debug for SyncHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SyncHandler")
    }
}

impl ProtocolHandler for SyncHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let client = conn.remote_id();
        let (mut send, mut recv) = conn.accept_bi().await.map_err(AcceptError::from_err)?;
        self.serve(client, &mut send, &mut recv).await;
        let _ = send.finish();
        let _ = tokio::time::timeout(STEP_TIMEOUT, conn.closed()).await;
        Ok(())
    }
}

impl SyncHandler {
    async fn serve(&self, client: EndpointId, send: &mut SendStream, recv: &mut RecvStream) -> Option<()> {
        let ClientMsg::Hello { topic } = read(recv).await? else {
            return None;
        };
        let Some(room) = self.backend.room_by_topic(&topic) else {
            if self.backend.restored() {
                write(send, &ServerMsg::Unknown).await?;
            }
            return None;
        };
        let nonce: [u8; 32] = rand::random();
        write(send, &ServerMsg::Challenge { nonce }).await?;
        let ClientMsg::Proof { proof } = read(recv).await? else {
            return None;
        };
        let expected = sync_proof(&room.room_key(), &nonce, client.as_bytes());
        if !constant_time_eq(&proof, &expected) {
            write(send, &ServerMsg::Denied).await?;
            return None;
        }
        if !self.backend.admit(&room, &client) {
            write(send, &ServerMsg::RoomFull).await?;
            return None;
        }
        write(send, &ServerMsg::Accepted).await?;
        loop {
            let ClientMsg::Request { after, limit } = read(recv).await? else {
                return None;
            };
            let limit = limit.clamp(1, MAX_BATCH) as usize;
            let backend = self.backend.clone();
            let page = tokio::task::spawn_blocking(move || backend.events_after(&room, after, limit + 1))
                .await
                .ok()?;
            let more = page.len() > limit;
            let events = page.into_iter().take(limit).map(|(_, e)| e).collect();
            write(send, &ServerMsg::Batch { events, more }).await?;
            if !more {
                return Some(());
            }
        }
    }
}

fn constant_time_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Client: events of `room` that `peer` has after `after` (sorted as the peer stores them).
pub(crate) async fn pull(
    endpoint: &Endpoint,
    peer: EndpointId,
    room: &RoomSecret,
    mut after: Option<EventKey>,
) -> Result<Vec<SignedEvent>, PullError> {
    let fail = |_| PullError::Failed;
    let conn = tokio::time::timeout(STEP_TIMEOUT, endpoint.connect(peer, ALPN))
        .await
        .map_err(fail)?
        .map_err(|_| PullError::Failed)?;
    let (mut send, mut recv) = conn.open_bi().await.map_err(|_| PullError::Failed)?;
    let topic = *room.topic_id().as_bytes();
    write(&mut send, &ClientMsg::Hello { topic }).await.ok_or(PullError::Failed)?;
    let nonce = match read(&mut recv).await.ok_or(PullError::Failed)? {
        ServerMsg::Challenge { nonce } => nonce,
        ServerMsg::Unknown => return Err(PullError::Unknown),
        _ => return Err(PullError::Failed),
    };
    let me = endpoint.id();
    let proof = sync_proof(&room.room_key(), &nonce, me.as_bytes());
    write(&mut send, &ClientMsg::Proof { proof }).await.ok_or(PullError::Failed)?;
    match read(&mut recv).await.ok_or(PullError::Failed)? {
        ServerMsg::Accepted => {}
        ServerMsg::RoomFull => {
            conn.close(0u32.into(), b"full");
            return Err(PullError::RoomFull);
        }
        _ => return Err(PullError::Failed),
    }
    let mut out = Vec::new();
    loop {
        write(&mut send, &ClientMsg::Request { after, limit: MAX_BATCH })
            .await
            .ok_or(PullError::Failed)?;
        let ServerMsg::Batch { events, more } = read(&mut recv).await.ok_or(PullError::Failed)? else {
            return Err(PullError::Failed);
        };
        // The cursor of the next page is the last event of this one.
        if let Some(last) = events.last()
            && let Some(ev) = last.verify(&topic) {
                after = Some(EventKey {
                    lamport: ev.ev.lamport,
                    id: ev.id,
                });
            }
        out.extend(events);
        if !more || out.len() >= MAX_EVENTS {
            break;
        }
    }
    let _ = send.finish();
    conn.close(0u32.into(), b"done");
    Ok(out)
}
