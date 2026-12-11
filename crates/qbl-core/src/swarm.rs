//! Swarm of a share: a gossip topic per root hash (contracts/formats.md).
//!
//! - topic = `blake3("qbl/share" || root)`, messages sealed with a key derived from the
//!   root, so only holders of the invite can read or write them;
//! - a newcomer asks `Want`; peers with data answer `Have { have_bytes }` and repeat it
//!   periodically: seeds with the complete share and receivers still downloading (they
//!   serve the verified part they already have); `Gone` when a peer leaves;
//! - `Stopped` is signed by the original sender (the first provider of the invite):
//!   seeds stop serving the share, their files stay. A seed that was offline at that
//!   moment learns it later from the sender through `qbl/hello` (`Reply::Stopped`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use iroh::{EndpointId, SecretKey, Signature};
use iroh_gossip::{Event, Gossip, GossipReceiver, GossipSender, TopicId};
use n0_future::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use crate::sealed;

const KEY_CONTEXT: &str = "qbl share key v1";
const STOPPED_DOMAIN: &[u8] = b"qbl share stopped v1";

pub(crate) fn topic_id(root: &[u8; 32]) -> TopicId {
    let mut h = blake3::Hasher::new();
    h.update(b"qbl/share");
    h.update(root);
    TopicId::from_bytes(*h.finalize().as_bytes())
}

fn share_key(root: &[u8; 32]) -> [u8; 32] {
    blake3::derive_key(KEY_CONTEXT, root)
}

fn stopped_payload(root: &[u8; 32]) -> Vec<u8> {
    [STOPPED_DOMAIN, root.as_slice()].concat()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Msg {
    /// A newcomer asks seeds to announce themselves.
    Want { endpoint_id: [u8; 32] },
    Have { endpoint_id: [u8; 32], have_bytes: u64 },
    Gone { endpoint_id: [u8; 32] },
    Stopped { root_hash: [u8; 32], signature: Vec<u8> },
}

impl Msg {
    pub(crate) fn seal(&self, root: &[u8; 32]) -> Bytes {
        let plain = postcard::to_stdvec(self).unwrap_or_default();
        Bytes::from(sealed::seal(&share_key(root), &plain))
    }

    pub(crate) fn open(root: &[u8; 32], data: &[u8]) -> Option<Self> {
        let plain = sealed::open(&share_key(root), data)?;
        postcard::from_bytes(&plain).ok()
    }

    pub(crate) fn stopped(root: &[u8; 32], key: &SecretKey) -> Self {
        Msg::Stopped {
            root_hash: *root,
            signature: stopped_signature(root, key),
        }
    }
}

/// Signature of the original sender that `root` is stopped.
pub(crate) fn stopped_signature(root: &[u8; 32], key: &SecretKey) -> Vec<u8> {
    key.sign(&stopped_payload(root)).to_bytes().to_vec()
}

/// `Stopped` for `root` with a valid signature of `origin`.
pub(crate) fn verify_stopped(root: &[u8; 32], origin: &EndpointId, msg: &Msg) -> bool {
    let Msg::Stopped { root_hash, signature } = msg else {
        return false;
    };
    if root_hash != root {
        return false;
    }
    let Ok(sig) = <[u8; 64]>::try_from(signature.as_slice()) else {
        return false;
    };
    origin
        .verify(&stopped_payload(root), &Signature::from_bytes(&sig))
        .is_ok()
}

/// Notifications for the node.
#[derive(Debug)]
pub(crate) enum SwarmEvent {
    /// The original sender stopped the share (signature checked).
    Stopped([u8; 32]),
}

struct Topic {
    sender: GossipSender,
    origin: EndpointId,
    /// `Some(bytes)` while we serve (a part of) the share to the swarm.
    seeding: Option<u64>,
    /// Peers with data and how much they have.
    providers: HashMap<EndpointId, u64>,
    changed: Arc<Notify>,
    task: JoinHandle<()>,
}

struct Shared {
    me: EndpointId,
    secret: SecretKey,
    topics: Mutex<HashMap<[u8; 32], Topic>>,
    events: mpsc::UnboundedSender<SwarmEvent>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, HashMap<[u8; 32], Topic>> {
        self.topics.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct Swarm {
    gossip: Gossip,
    shared: Arc<Shared>,
}

impl Swarm {
    pub(crate) fn new(gossip: Gossip, secret: SecretKey) -> (Self, mpsc::UnboundedReceiver<SwarmEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            me: secret.public(),
            secret,
            topics: Mutex::new(HashMap::new()),
            events: tx,
        });
        (Self { gossip, shared }, rx)
    }

    /// Subscribes to the topic of `root` (no-op when already joined) and asks for seeds.
    pub(crate) async fn join(&self, root: [u8; 32], origin: EndpointId, bootstrap: Vec<EndpointId>) {
        if self.shared.lock().contains_key(&root) {
            return;
        }
        let me = self.shared.me;
        let bootstrap: Vec<EndpointId> = bootstrap.into_iter().filter(|p| *p != me).collect();
        let topic = match self.gossip.subscribe(topic_id(&root), bootstrap).await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("swarm subscribe: {e}");
                return;
            }
        };
        let (sender, receiver) = topic.split();
        let task = tokio::spawn(receive(self.shared.clone(), root, receiver));
        let want = Msg::Want {
            endpoint_id: *me.as_bytes(),
        }
        .seal(&root);
        {
            let mut topics = self.shared.lock();
            if topics.contains_key(&root) {
                task.abort();
                return;
            }
            topics.insert(
                root,
                Topic {
                    sender: sender.clone(),
                    origin,
                    seeding: None,
                    providers: HashMap::new(),
                    changed: Arc::new(Notify::new()),
                    task,
                },
            );
        }
        let _ = sender.broadcast(want).await;
    }

    /// Starts (`Some(bytes)`) or stops announcing ourselves as a seed.
    pub(crate) async fn set_seeding(&self, root: &[u8; 32], have: Option<u64>) {
        let sender = {
            let mut topics = self.shared.lock();
            let Some(t) = topics.get_mut(root) else {
                return;
            };
            t.seeding = have;
            t.sender.clone()
        };
        let me = *self.shared.me.as_bytes();
        let msg = match have {
            Some(have_bytes) => Msg::Have {
                endpoint_id: me,
                have_bytes,
            },
            None => Msg::Gone { endpoint_id: me },
        };
        let _ = sender.broadcast(msg.seal(root)).await;
    }

    /// Peers with data announced in the topic (without the invite providers), the ones
    /// with the most data first.
    pub(crate) fn providers(&self, root: &[u8; 32]) -> Vec<EndpointId> {
        let mut list: Vec<(EndpointId, u64)> = self
            .shared
            .lock()
            .get(root)
            .map(|t| t.providers.iter().map(|(id, have)| (*id, *have)).collect())
            .unwrap_or_default();
        list.sort_by_key(|(_, have)| std::cmp::Reverse(*have));
        list.into_iter().map(|(id, _)| id).collect()
    }

    /// Bytes `peer` announced for `root` (`None` = it announced nothing).
    pub(crate) fn have_of(&self, root: &[u8; 32], peer: &EndpointId) -> Option<u64> {
        self.shared.lock().get(root).and_then(|t| t.providers.get(peer).copied())
    }

    /// Adds peers found elsewhere (rendezvous) to the topic of `root`.
    pub(crate) async fn add_peers(&self, root: &[u8; 32], peers: Vec<EndpointId>) {
        let me = self.shared.me;
        let peers: Vec<EndpointId> = peers.into_iter().filter(|p| *p != me).collect();
        let sender = self.shared.lock().get(root).map(|t| t.sender.clone());
        if let (Some(sender), false) = (sender, peers.is_empty()) {
            let _ = sender.join_peers(peers).await;
        }
    }

    /// Whether we announce data for `root`.
    pub(crate) fn is_seeding(&self, root: &[u8; 32]) -> bool {
        self.shared.lock().get(root).is_some_and(|t| t.seeding.is_some())
    }

    /// Fires when the set of seeds of `root` grows.
    pub(crate) fn changed(&self, root: &[u8; 32]) -> Option<Arc<Notify>> {
        self.shared.lock().get(root).map(|t| t.changed.clone())
    }

    /// Broadcasts a signed `Stopped` (we must be the original sender).
    pub(crate) async fn broadcast_stopped(&self, root: &[u8; 32]) {
        let sender = self.shared.lock().get(root).map(|t| t.sender.clone());
        if let Some(sender) = sender {
            let msg = Msg::stopped(root, &self.shared.secret);
            let _ = sender.broadcast(msg.seal(root)).await;
        }
    }

    /// Sends a raw message to the topic (tests: forged messages).
    pub(crate) async fn broadcast_raw(&self, root: &[u8; 32], msg: &Msg) {
        let sender = self.shared.lock().get(root).map(|t| t.sender.clone());
        if let Some(sender) = sender {
            let _ = sender.broadcast(msg.seal(root)).await;
        }
    }

    /// Leaves the topic, saying `Gone` first when we were seeding.
    pub(crate) async fn leave(&self, root: &[u8; 32]) {
        let topic = self.shared.lock().remove(root);
        if let Some(t) = topic {
            if t.seeding.is_some() {
                let gone = Msg::Gone {
                    endpoint_id: *self.shared.me.as_bytes(),
                };
                let _ = t.sender.broadcast(gone.seal(root)).await;
            }
            t.task.abort();
        }
    }

    /// Periodic re-announcement of the shares we seed.
    pub(crate) async fn announce(&self) {
        let me = *self.shared.me.as_bytes();
        let list: Vec<(GossipSender, Bytes)> = self
            .shared
            .lock()
            .iter()
            .filter_map(|(root, t)| {
                t.seeding.map(|have_bytes| {
                    let msg = Msg::Have {
                        endpoint_id: me,
                        have_bytes,
                    };
                    (t.sender.clone(), msg.seal(root))
                })
            })
            .collect();
        for (sender, msg) in list {
            let _ = sender.broadcast(msg).await;
        }
    }

    pub(crate) async fn shutdown(&self) {
        let roots: Vec<[u8; 32]> = self.shared.lock().keys().copied().collect();
        for root in roots {
            self.leave(&root).await;
        }
    }
}

async fn receive(shared: Arc<Shared>, root: [u8; 32], mut rx: GossipReceiver) {
    while let Some(item) = rx.next().await {
        let event = match item {
            Ok(e) => e,
            Err(e) => {
                tracing::debug!("swarm receive: {e}");
                break;
            }
        };
        match event {
            Event::Received(m) => {
                let Some(msg) = Msg::open(&root, &m.content) else {
                    continue;
                };
                handle(&shared, &root, msg).await;
            }
            // A new neighbour may be a newcomer that did not hear our last `Have`.
            Event::NeighborUp(_) => reannounce(&shared, &root).await,
            _ => {}
        }
    }
}

async fn reannounce(shared: &Shared, root: &[u8; 32]) {
    let me = *shared.me.as_bytes();
    let out = shared.lock().get(root).and_then(|t| {
        t.seeding.map(|have_bytes| {
            (
                t.sender.clone(),
                Msg::Have {
                    endpoint_id: me,
                    have_bytes,
                }
                .seal(root),
            )
        })
    });
    if let Some((sender, msg)) = out {
        let _ = sender.broadcast(msg).await;
    }
}

async fn handle(shared: &Shared, root: &[u8; 32], msg: Msg) {
    match &msg {
        Msg::Want { .. } => reannounce(shared, root).await,
        Msg::Have { endpoint_id, have_bytes } => {
            let Ok(id) = EndpointId::from_bytes(endpoint_id) else {
                return;
            };
            if id == shared.me {
                return;
            }
            let mut topics = shared.lock();
            if let Some(t) = topics.get_mut(root)
                && t.providers.insert(id, *have_bytes).is_none()
            {
                t.changed.notify_one();
            }
        }
        Msg::Gone { endpoint_id } => {
            if let Ok(id) = EndpointId::from_bytes(endpoint_id)
                && let Some(t) = shared.lock().get_mut(root) {
                    t.providers.remove(&id);
                }
        }
        Msg::Stopped { .. } => {
            let valid = {
                let mut topics = shared.lock();
                let Some(t) = topics.get_mut(root) else {
                    return;
                };
                let valid = t.origin != shared.me && verify_stopped(root, &t.origin, &msg);
                if valid {
                    t.providers.clear();
                }
                valid
            };
            if valid {
                let _ = shared.events.send(SwarmEvent::Stopped(*root));
            } else {
                tracing::debug!("ignored a Stopped with a bad signature");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> SecretKey {
        SecretKey::from_bytes(&[n; 32])
    }

    #[test]
    fn messages_roundtrip_only_with_the_root() {
        let root = [1u8; 32];
        let msg = Msg::Have {
            endpoint_id: [2; 32],
            have_bytes: 10,
        };
        let sealed = msg.seal(&root);
        assert_eq!(Msg::open(&root, &sealed), Some(msg));
        assert_eq!(Msg::open(&[9u8; 32], &sealed), None);
    }

    #[test]
    fn stopped_requires_origin_signature() {
        let root = [3u8; 32];
        let origin = key(1);
        let good = Msg::stopped(&root, &origin);
        assert!(verify_stopped(&root, &origin.public(), &good));
        // Signed by someone else.
        let forged = Msg::stopped(&root, &key(2));
        assert!(!verify_stopped(&root, &origin.public(), &forged));
        // Signature of another share replayed.
        let other = Msg::stopped(&[4u8; 32], &origin);
        assert!(!verify_stopped(&root, &origin.public(), &other));
        // Garbage.
        let junk = Msg::Stopped {
            root_hash: root,
            signature: vec![0; 10],
        };
        assert!(!verify_stopped(&root, &origin.public(), &junk));
    }

    #[test]
    fn topics_differ_per_root() {
        assert_ne!(topic_id(&[1; 32]), topic_id(&[2; 32]));
    }
}
