//! Core → UI events, see contracts/ipc.md.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc};
use tokio::time::{MissedTickBehavior, interval};

const BUS_CAPACITY: usize = 256;
const BATCH_PERIOD: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransferKind {
    Share,
    Download,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressItem {
    pub id: String,
    pub kind: TransferKind,
    pub state: String,
    pub done: u64,
    pub total: u64,
    /// Bytes per second.
    pub down_rate: u64,
    /// Bytes per second.
    pub up_rate: u64,
    pub eta_s: Option<u64>,
    pub peers: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnType {
    Direct,
    Relay,
    Mixed,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeerState {
    Active,
    Queued,
    Idle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeerInfo {
    pub endpoint_id: String,
    pub nickname: Option<String>,
    pub conn_type: ConnType,
    pub rtt_ms: Option<u32>,
    /// Bytes per second.
    pub down_rate: u64,
    /// Bytes per second.
    pub up_rate: u64,
    /// 0.0..=1.0.
    pub progress: Option<f32>,
    pub state: PeerState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnlinePeer {
    pub endpoint_id: String,
    pub nickname: String,
}

/// Serialized as `{"type": <variant>, "payload": <data>}`. The tag is adjacent
/// because serde cannot internally tag a list or a non-object value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum CoreEvent {
    TransferProgress(Vec<ProgressItem>),
    TransferState {
        id: String,
        state: String,
        error: Option<String>,
    },
    PeersUpdate {
        id: String,
        peers: Vec<PeerInfo>,
    },
    RoomEvent(serde_json::Value),
    RoomPresence {
        id: String,
        online: Vec<OnlinePeer>,
    },
    NetStatus {
        online: bool,
        relay_url: Option<String>,
        home_relay: Option<String>,
        direct_addrs_count: usize,
    },
    /// A friend was added or changed (nickname, online, unread, removed_by_peer): `FriendDto`.
    FriendUpdate(serde_json::Value),
    FriendRemoved {
        endpoint_id: String,
    },
    /// Entered codes waiting for their creator: `FriendRedeemDto[]`.
    FriendPending(serde_json::Value),
    /// Own direct-chat events acknowledged by the friend.
    DmDelivered {
        id: String,
        event_ids: Vec<String>,
    },
    /// A pull of a direct chat brought `count` new messages of the friend.
    DmCaughtUp {
        friend: String,
        count: u32,
    },
}

/// Fan-out of `CoreEvent`s. A slow subscriber gets `RecvError::Lagged` and loses old events.
#[derive(Debug, Clone)]
pub struct EventBus {
    tx: broadcast::Sender<CoreEvent>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        Self {
            tx: broadcast::Sender::new(BUS_CAPACITY),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.tx.subscribe()
    }

    pub fn emit(&self, event: CoreEvent) {
        // An error only means that nobody is subscribed.
        let _ = self.tx.send(event);
    }
}

/// Collects progress and emits one `TransferProgress` batch per 500 ms,
/// keeping only the latest item for each (id, kind).
#[derive(Debug, Clone)]
pub struct ProgressBatcher {
    tx: mpsc::UnboundedSender<ProgressItem>,
}

impl ProgressBatcher {
    /// Starts the flushing task; it ends once every clone of the batcher is dropped.
    /// Must be called within a tokio runtime.
    pub fn spawn(bus: EventBus) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<ProgressItem>();
        tokio::spawn(async move {
            let mut pending = BTreeMap::new();
            let mut tick = interval(BATCH_PERIOD);
            tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    item = rx.recv() => match item {
                        Some(item) => {
                            pending.insert((item.id.clone(), item.kind), item);
                        }
                        None => break,
                    },
                    _ = tick.tick() => flush(&bus, &mut pending),
                }
            }
            flush(&bus, &mut pending);
        });
        Self { tx }
    }

    pub fn update(&self, item: ProgressItem) {
        // The task only stops with the runtime; progress is then of no use.
        let _ = self.tx.send(item);
    }
}

fn flush(bus: &EventBus, pending: &mut BTreeMap<(String, TransferKind), ProgressItem>) {
    if !pending.is_empty() {
        let batch = std::mem::take(pending).into_values().collect();
        bus.emit(CoreEvent::TransferProgress(batch));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::broadcast::error::TryRecvError;
    use tokio::time::sleep;

    fn item(id: &str, kind: TransferKind, done: u64) -> ProgressItem {
        ProgressItem {
            id: id.into(),
            kind,
            state: "Downloading".into(),
            done,
            total: 100,
            down_rate: 0,
            up_rate: 0,
            eta_s: None,
            peers: 1,
        }
    }

    #[test]
    fn every_variant_serializes_with_type_tag() {
        let events = [
            CoreEvent::TransferProgress(vec![item("a", TransferKind::Share, 1)]),
            CoreEvent::TransferState {
                id: "a".into(),
                state: "Paused".into(),
                error: None,
            },
            CoreEvent::PeersUpdate {
                id: "a".into(),
                peers: vec![],
            },
            CoreEvent::RoomEvent(serde_json::json!("not an object")),
            CoreEvent::RoomPresence {
                id: "r".into(),
                online: vec![],
            },
            CoreEvent::NetStatus {
                online: true,
                relay_url: None,
                home_relay: None,
                direct_addrs_count: 2,
            },
        ];
        for event in events {
            let json = serde_json::to_value(&event).unwrap();
            assert!(json["type"].is_string(), "{json}");
            assert_eq!(serde_json::from_value::<CoreEvent>(json).unwrap(), event);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn batches_latest_per_transfer() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let batcher = ProgressBatcher::spawn(bus);
        sleep(Duration::from_millis(1)).await;

        batcher.update(item("a", TransferKind::Download, 1));
        batcher.update(item("a", TransferKind::Download, 2));
        batcher.update(item("a", TransferKind::Share, 3));
        sleep(Duration::from_millis(400)).await;
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));

        sleep(Duration::from_millis(200)).await;
        let expected = vec![
            item("a", TransferKind::Share, 3),
            item("a", TransferKind::Download, 2),
        ];
        assert_eq!(rx.try_recv(), Ok(CoreEvent::TransferProgress(expected)));

        // Nothing new, nothing sent.
        sleep(Duration::from_secs(2)).await;
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));

        batcher.update(item("b", TransferKind::Share, 4));
        drop(batcher);
        sleep(Duration::from_millis(1)).await;
        assert!(matches!(rx.try_recv(), Ok(CoreEvent::TransferProgress(v)) if v.len() == 1));
    }
}
