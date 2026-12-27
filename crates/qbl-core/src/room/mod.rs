//! Persistent rooms (US3): create/join by ID, chat and shared files over a gossip topic,
//! history catch-up through `qbl/room-sync/1`, online members through pkarr rendezvous.
//!
//! The member limit is best-effort without a central node: members answer `RoomFull` to
//! the sync of an unknown client when the room is full, and a joining client does not
//! subscribe to the topic after `RoomFull`.

pub mod crypto;
pub mod event;
pub mod id;
pub(crate) mod sync;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use iroh::{Endpoint, EndpointId, SecretKey};
use iroh_gossip::{Event, Gossip, GossipReceiver, GossipSender};
use n0_future::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use self::event::{Body, DEFAULT_MEMBERS, MAX_MEMBERS, RoomEvent, SignedEvent, Unsigned};
use self::id::RoomSecret;
use crate::channel::announce::{AnnounceV1, LocalAnnounce};
use crate::channel::doc::SignedDoc;
use crate::channel::manifest::{PublisherPub, SignedManifest};
#[cfg(test)]
use crate::channel::manifest::PublisherSecret;
use crate::rendezvous::Rendezvous;
use self::sync::{PullError, SyncBackend};
use crate::events::{CoreEvent, EventBus, OnlinePeer};
use crate::store::{DmRecord, EventKey, RoomRecord, Store};
use crate::{CoreError, Result, now_secs};

const PRESENCE_EVERY: Duration = Duration::from_secs(60);
const PRESENCE_TTL: Duration = Duration::from_secs(150);
const PUBLISH_EVERY: Duration = Duration::from_secs(30 * 60);
const MAX_KNOWN_PEERS: usize = 64;
/// Upper bound on cached member announcements per channel (prevents unbounded growth).
const MAX_ANNOUNCES: usize = MAX_KNOWN_PEERS;
/// Catch-up asks for events from a little before our newest one, so that events created
/// concurrently while we were away (with smaller Lamport times) are not missed.
const CATCH_UP_WINDOW: u64 = 200;
const JOIN_RESOLVE_RETRIES: u32 = 2;
const JOIN_RESOLVE_PAUSE: Duration = Duration::from_secs(2);
/// A channel without online peers looks them up again this often.
const CHANNEL_RESOLVE_EVERY: Duration = Duration::from_secs(30);
/// Direct chat: unacknowledged events are nudged this often while the friend is online.
const DM_NUDGE_EVERY: Duration = Duration::from_secs(10);
/// Direct chat: the friend is looked up again this often while offline (research R5).
const DM_REJOIN_EVERY: Duration = Duration::from_secs(30);
/// Direct chat: a probe pull (detects "removed you") this often while the friend is offline.
const DM_PROBE_EVERY: Duration = Duration::from_secs(5 * 60);
/// Prefix of the public id of a direct chat: `dm-<friend endpoint id>` (research R9).
pub const DM_PREFIX: &str = "dm-";
/// Tolerated clock difference between the friends when telling old history from new.
const DM_CLOCK_SKEW: u64 = 10 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
enum RoomMsg {
    Event(SignedEvent),
    Presence { endpoint_id: [u8; 32], nickname: String },
    /// Channel only (specs/003-channel-docs-blobs research R3). Last: a 002 node cannot
    /// decode it and skips the message; `Presence` stays byte-identical.
    Announce(AnnounceV1),
    /// Direct chat only (specs/004-friends-direct-messages research R4). Last: a 003 node
    /// cannot decode it and skips the message.
    Dm(DmMsg),
}

/// Delivery messages of a direct chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum DmMsg {
    /// "Pull from me": I have events you may not have.
    Nudge,
    /// Events of the sender I have: `ids` (≤ [`MAX_ACK_IDS`]) and everything ≤ `through`.
    Ack { ids: Vec<[u8; 32]>, through: Option<EventKey> },
}

pub(crate) const MAX_ACK_IDS: usize = 64;

/// What a channel room hands to `channel::Channel`.
#[derive(Debug, Clone)]
pub(crate) enum ChannelIn {
    Release(SignedManifest),
    /// An accepted document header; `from` relayed it (a source of the content).
    Doc { doc: SignedDoc, from: EndpointId },
}

/// ((root hash, file), author nickname).
pub(crate) type RoomFileEntry = (([u8; 32], FileInfo), Option<String>);
/// A document header in the log: its key, the signed doc and its rank.
type DocLogEntry = (EventKey, SignedDoc, (u64, [u8; 32]));

#[derive(Debug, Clone)]
pub(crate) struct FileInfo {
    pub author: EndpointId,
    pub name: String,
    pub size: u64,
    pub file_count: u32,
    pub invite: String,
    pub wall_time: u64,
}

/// In-memory state of a joined room, rebuilt from the log at start.
struct Live {
    secret: RoomSecret,
    topic: [u8; 32],
    sender: Option<GossipSender>,
    task: Option<JoinHandle<()>>,
    presence: HashMap<EndpointId, (String, Instant)>,
    lamport: u64,
    name: String,
    member_limit: u8,
    created_by: Option<EndpointId>,
    nicknames: HashMap<EndpointId, String>,
    files: HashMap<[u8; 32], FileInfo>,
    last_publish: Option<Instant>,
    /// Update channel: only `Release` events signed by this publisher are accepted.
    channel: Option<ChannelLive>,
    /// How long presence and announcements stay valid (overridden by tests).
    presence_ttl: Duration,
    /// Direct chat: only the two of us take part.
    dm: Option<DmLive>,
}

/// Direct-chat part of a [`Live`] (specs/004-friends-direct-messages).
#[derive(Debug, Clone)]
pub(crate) struct DmLive {
    pub friend: EndpointId,
    pub me: EndpointId,
    /// Watermark of the last complete pull from the friend (research R3).
    pub synced: Option<EventKey>,
    /// The catch-up of this session is done: live events may be acked one by one.
    pub acked_live: bool,
    /// The friend removed us (research R7): sending is refused.
    pub removed: bool,
    /// The log has an event of the friend: they had this chat. Only then an `Unknown`
    /// answer of their node means "removed" (not "has not opened it yet").
    pub friend_seen: bool,
    /// Last `Nudge` sent / last reconnect attempt / last probe pull.
    pub last_nudge: Option<Instant>,
    pub last_rejoin: Option<Instant>,
    pub last_probe: Option<Instant>,
}

impl DmLive {
    pub(crate) fn new(me: EndpointId, friend: EndpointId, synced: Option<EventKey>) -> Self {
        Self { friend, me, synced, acked_live: false, removed: false, friend_seen: false, last_nudge: None, last_rejoin: None, last_probe: None }
    }
}

/// Channel part of a [`Live`] (specs/002-update-channel, research R1).
struct ChannelLive {
    publisher: PublisherPub,
    /// New manifests and document headers, in arrival order (consumer: `channel::Channel`).
    releases: mpsc::UnboundedSender<ChannelIn>,
    last_resolve: Option<Instant>,
    /// Last successful pull of the log from a member.
    last_answer: Option<Instant>,
    /// Manifest ids already in the log: a relayed copy under a new Lamport time is a
    /// new event, but must not grow the log (each pull sends the whole log).
    seen: HashSet<[u8; 32]>,
    /// Document header ids already in the log (relays are duplicates).
    seen_docs: HashSet<[u8; 32]>,
    /// Best header per kind: rank `(seq, body)` and its log key.
    doc_best: HashMap<String, ((u64, [u8; 32]), EventKey)>,
    /// Our part of `Announce`, set by the channel.
    local: LocalAnnounce,
    /// Announcements of the others, expire with `PRESENCE_TTL`.
    announces: HashMap<EndpointId, (AnnounceV1, Instant)>,
    /// Test hook: no `Announce` is sent (a 002-like member).
    muted: bool,
}

impl ChannelLive {
    fn new(publisher: PublisherPub, releases: mpsc::UnboundedSender<ChannelIn>) -> Self {
        Self {
            publisher,
            releases,
            last_resolve: None,
            last_answer: None,
            seen: HashSet::new(),
            seen_docs: HashSet::new(),
            doc_best: HashMap::new(),
            local: LocalAnnounce::default(),
            announces: HashMap::new(),
            muted: false,
        }
    }
}

impl Live {
    fn new(secret: RoomSecret, rec: &RoomRecord) -> Self {
        Self {
            secret,
            topic: *secret.topic_id().as_bytes(),
            sender: None,
            task: None,
            presence: HashMap::new(),
            lamport: 0,
            name: rec.name.clone(),
            member_limit: rec.member_limit,
            created_by: rec.created_by.and_then(|b| EndpointId::from_bytes(&b).ok()),
            nicknames: HashMap::new(),
            files: HashMap::new(),
            last_publish: None,
            channel: None,
            presence_ttl: PRESENCE_TTL,
            dm: None,
        }
    }

    fn online(&self) -> Vec<EndpointId> {
        let now = Instant::now();
        self.presence
            .iter()
            .filter(|(_, (_, seen))| now.duration_since(*seen) < self.presence_ttl)
            .map(|(id, _)| *id)
            .collect()
    }

    /// Where a catch-up pull starts. A channel always pulls the whole log: a relayed
    /// manifest with a huge Lamport time must not move the cursor past new releases
    /// (specs/002-update-channel research R1).
    fn catch_up_after(&self) -> Option<EventKey> {
        if self.channel.is_some() {
            return None;
        }
        if let Some(dm) = &self.dm {
            return dm.synced;
        }
        (self.lamport > CATCH_UP_WINDOW).then(|| EventKey {
            lamport: self.lamport - CATCH_UP_WINDOW,
            id: [0; 32],
        })
    }

    /// Room rules that need the state; `true` = the event is accepted.
    /// May `client` pull this room's log over `qbl/room-sync/1`? A direct chat
    /// serves only the friend; a room serves known members while it has room.
    fn admits_client(&self, client: &EndpointId) -> bool {
        if let Some(dm) = &self.dm {
            return *client == dm.friend;
        }
        let online = self.online();
        let known = online.contains(client) || self.nicknames.contains_key(client);
        // Online members plus us.
        known || online.len() + 1 < self.member_limit as usize
    }

    fn admits(&self, ev: &RoomEvent) -> bool {
        let Ok(author) = EndpointId::from_bytes(&ev.ev.author) else {
            return false;
        };
        if let Some(ch) = &self.channel {
            // In a channel only valid manifests of the publisher count; the event author
            // is whoever relayed it.
            return match &ev.ev.body {
                Body::Release { manifest } => match manifest.verify(&self.topic, &ch.publisher) {
                    Ok(_) => !ch.seen.contains(&manifest.id()),
                    Err(reason) => {
                        tracing::warn!(reason = reason.as_str(), "release.rejected");
                        false
                    }
                },
                Body::Document { kind, doc } => match doc.verify(&self.topic, &ch.publisher, kind) {
                    Ok(d) => {
                        // Only a header better than the best one of its kind (spec FR-004).
                        if ch.seen_docs.contains(&doc.id()) {
                            return false;
                        }
                        let rank = (d.seq, doc.body());
                        match ch.doc_best.get(kind) {
                            Some((best, _)) if rank == *best => false,
                            Some((best, _)) if !crate::channel::doc::better(rank, *best) => {
                                tracing::info!(kind, seq = d.seq, reason = "stale", "doc.rejected");
                                false
                            }
                            _ => true,
                        }
                    }
                    Err(reason) => {
                        tracing::warn!(reason = reason.as_str(), "doc.rejected");
                        false
                    }
                },
                _ => false,
            };
        }
        if let Some(dm) = &self.dm {
            if author != dm.me && author != dm.friend {
                return false;
            }
            return match &ev.ev.body {
                Body::Chat { .. } | Body::Join { .. } | Body::FileShared { .. } => true,
                Body::FileRemoved { root_hash } => {
                    self.files.get(root_hash).is_none_or(|f| f.author == author)
                }
                Body::Meta { .. } | Body::Leave | Body::Release { .. } | Body::Document { .. } => false,
            };
        }
        match &ev.ev.body {
            // Channel bodies are never part of a room.
            Body::Release { .. } | Body::Document { .. } => false,
            Body::Meta { .. } => self.created_by.is_none_or(|c| c == author),
            Body::FileRemoved { root_hash } => {
                self.files.get(root_hash).is_none_or(|f| f.author == author)
            }
            _ => true,
        }
    }

    /// Updates the derived state with an accepted event.
    fn apply(&mut self, ev: &RoomEvent) {
        let Ok(author) = EndpointId::from_bytes(&ev.ev.author) else {
            return;
        };
        self.lamport = self.lamport.max(ev.ev.lamport);
        if let Some(dm) = self.dm.as_mut()
            && author == dm.friend
        {
            dm.friend_seen = true;
        }
        match (self.channel.as_mut(), &ev.ev.body) {
            (Some(ch), Body::Release { manifest }) => {
                ch.seen.insert(manifest.id());
            }
            (Some(ch), Body::Document { kind, doc }) => {
                ch.seen_docs.insert(doc.id());
                if let Some(rank) = doc.rank()
                    && ch.doc_best.get(kind).is_none_or(|(best, _)| crate::channel::doc::better(rank, *best))
                {
                    let key = EventKey { lamport: ev.ev.lamport, id: ev.id };
                    ch.doc_best.insert(kind.clone(), (rank, key));
                }
            }
            _ => {}
        }
        match &ev.ev.body {
            Body::Meta { name, member_limit } => {
                self.created_by.get_or_insert(author);
                self.name = name.trim().to_owned();
                self.member_limit = *member_limit;
            }
            Body::Join { nickname } => {
                self.nicknames.insert(author, nickname.clone());
            }
            Body::FileShared {
                root_hash,
                name,
                size,
                file_count,
                invite,
            } => {
                self.files.insert(
                    *root_hash,
                    FileInfo {
                        author,
                        name: name.clone(),
                        size: *size,
                        file_count: *file_count,
                        invite: invite.clone(),
                        wall_time: ev.ev.wall_time,
                    },
                );
            }
            Body::FileRemoved { root_hash } => {
                self.files.remove(root_hash);
            }
            Body::Chat { .. } | Body::Leave | Body::Release { .. } | Body::Document { .. } => {}
        }
    }
}

/// Late-bound sync backend: the protocol handler is registered before the rooms exist.
#[derive(Default)]
pub(crate) struct LateBackend(pub OnceLock<Arc<dyn SyncBackend>>);

impl SyncBackend for LateBackend {
    fn room_by_topic(&self, topic: &[u8; 32]) -> Option<RoomSecret> {
        self.0.get()?.room_by_topic(topic)
    }
    fn admit(&self, room: &RoomSecret, client: &EndpointId) -> bool {
        self.0.get().is_some_and(|b| b.admit(room, client))
    }
    fn events_after(
        &self,
        room: &RoomSecret,
        after: Option<EventKey>,
        limit: usize,
    ) -> Vec<(EventKey, SignedEvent)> {
        self.0
            .get()
            .map(|b| b.events_after(room, after, limit))
            .unwrap_or_default()
    }
}

pub(crate) struct Shared {
    me: EndpointId,
    key: SecretKey,
    gossip: Gossip,
    endpoint: Endpoint,
    db: Arc<Store>,
    bus: EventBus,
    rooms: Mutex<HashMap<[u8; 16], Live>>,
    nickname: Mutex<String>,
    rendezvous: Option<Arc<Rendezvous>>,
    /// Test hook of [`Rooms::debug_drop_acks`].
    drop_acks: Mutex<Option<([u8; 16], u32)>>,
    /// Saved rooms and chats are loaded: until then "unknown room" may be a lie.
    restored: std::sync::atomic::AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, HashMap<[u8; 16], Live>> {
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn nickname(&self) -> String {
        self.nickname
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl SyncBackend for Shared {
    fn restored(&self) -> bool {
        self.restored.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn room_by_topic(&self, topic: &[u8; 32]) -> Option<RoomSecret> {
        self.lock().values().find(|l| &l.topic == topic).map(|l| l.secret)
    }

    fn admit(&self, room: &RoomSecret, client: &EndpointId) -> bool {
        let rooms = self.lock();
        let Some(live) = rooms.get(&room.0) else {
            return false;
        };
        live.admits_client(client)
    }

    fn events_after(
        &self,
        room: &RoomSecret,
        after: Option<EventKey>,
        limit: usize,
    ) -> Vec<(EventKey, SignedEvent)> {
        self.db
            .room_events_after::<SignedEvent>(&room.0, after, limit)
            .unwrap_or_default()
    }
}

/// Rooms of the node.
pub(crate) struct Rooms {
    pub shared: Arc<Shared>,
}

/// `RoomDto` of contracts/ipc.md.
#[derive(Debug, Clone, Serialize)]
pub struct RoomInfo {
    pub id: String,
    pub id_text: String,
    pub name: String,
    pub member_limit: u8,
    pub unread_count: u32,
    pub online_count: u32,
}

/// `RoomFileDto` of contracts/ipc.md.
#[derive(Debug, Clone, Serialize)]
pub struct RoomFile {
    pub root_hash: String,
    pub name: String,
    pub size: u64,
    pub file_count: u32,
    pub author: String,
    pub author_nickname: Option<String>,
    pub wall_time: u64,
    pub mine: bool,
    pub download_id: Option<String>,
}

pub fn cursor(key: &EventKey) -> String {
    format!("{:016x}{}", key.lamport, data_encoding::HEXLOWER.encode(&key.id))
}

pub fn parse_cursor(text: &str) -> Result<EventKey> {
    let bad = || CoreError::NotFound(format!("bad cursor {text:?}"));
    if text.len() != 16 + 64 || !text.is_ascii() {
        return Err(bad());
    }
    let (lamport_hex, id_hex) = text.as_bytes().split_at(16);
    let lamport = std::str::from_utf8(lamport_hex)
        .ok()
        .and_then(|h| u64::from_str_radix(h, 16).ok())
        .ok_or_else(bad)?;
    let id: [u8; 32] = data_encoding::HEXLOWER
        .decode(id_hex)
        .map_err(|_| bad())?
        .try_into()
        .map_err(|_| bad())?;
    Ok(EventKey { lamport, id })
}

fn body_json(body: &Body) -> Value {
    let hex = |b: &[u8; 32]| data_encoding::HEXLOWER.encode(b);
    match body {
        Body::Chat { text } => json!({ "type": "Chat", "text": text }),
        Body::FileShared {
            root_hash,
            name,
            size,
            file_count,
            ..
        } => json!({
            "type": "FileShared", "root_hash": hex(root_hash), "name": name,
            "size": size, "file_count": file_count,
        }),
        Body::FileRemoved { root_hash } => json!({ "type": "FileRemoved", "root_hash": hex(root_hash) }),
        Body::Meta { name, member_limit } => {
            json!({ "type": "Meta", "name": name, "member_limit": member_limit })
        }
        Body::Join { nickname } => json!({ "type": "Join", "nickname": nickname }),
        Body::Leave => json!({ "type": "Leave" }),
        Body::Release { .. } => json!({ "type": "Release" }),
        Body::Document { kind, .. } => json!({ "type": "Document", "kind": kind }),
    }
}

impl Rooms {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        key: SecretKey,
        gossip: Gossip,
        endpoint: Endpoint,
        db: Arc<Store>,
        bus: EventBus,
        nickname: String,
        rendezvous: Option<Arc<Rendezvous>>,
    ) -> Self {
        let shared = Arc::new(Shared {
            me: key.public(),
            key,
            gossip,
            endpoint,
            db,
            bus,
            rooms: Mutex::new(HashMap::new()),
            nickname: Mutex::new(nickname),
            rendezvous,
            drop_acks: Mutex::new(None),
            restored: Default::default(),
        });
        Self { shared }
    }

    pub(crate) fn set_nickname(&self, nickname: &str) {
        *self
            .shared
            .nickname
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = nickname.to_owned();
    }

    /// Id of a room for the UI: hex of the secret, or `dm-<friend>` for a direct chat (its
    /// secret never leaves the core).
    pub(crate) fn public_id(&self, secret: &RoomSecret) -> String {
        match self.shared.lock().get(&secret.0).and_then(|l| l.dm.as_ref().map(|d| d.friend)) {
            Some(friend) => format!("{DM_PREFIX}{friend}"),
            None => secret.hex(),
        }
    }

    fn dm_friend(&self, secret: &RoomSecret) -> Option<EndpointId> {
        self.shared.lock().get(&secret.0).and_then(|l| l.dm.as_ref().map(|d| d.friend))
    }

    fn pending_set(&self, secret: &RoomSecret) -> HashSet<EventKey> {
        self.shared.db.pending_keys(&secret.0).unwrap_or_default().into_iter().collect()
    }

    fn event_dto(&self, secret: &RoomSecret, key: &EventKey, ev: &Unsigned) -> Value {
        let pending = self.dm_friend(secret).map(|_| self.pending_set(secret));
        self.event_dto_ext(secret, key, ev, pending.as_ref(), false)
    }

    /// `pending`: unacknowledged own events of a direct chat; `live`: came by gossip.
    fn event_dto_ext(
        &self,
        secret: &RoomSecret,
        key: &EventKey,
        ev: &Unsigned,
        pending: Option<&HashSet<EventKey>>,
        live: bool,
    ) -> Value {
        let author = EndpointId::from_bytes(&ev.author).ok();
        let mine = author == Some(self.shared.me);
        let friend = self.dm_friend(secret);
        let nickname = author.and_then(|a| {
            if a == self.shared.me {
                return Some(self.shared.nickname());
            }
            self.shared
                .lock()
                .get(&secret.0)
                .and_then(|l| l.nicknames.get(&a).cloned().or_else(|| l.presence.get(&a).map(|p| p.0.clone())))
        });
        json!({
            "id": cursor(key),
            "room": self.public_id(secret),
            "author": author.map(|a| a.to_string()).unwrap_or_default(),
            "author_nickname": nickname,
            "lamport": ev.lamport,
            "wall_time": ev.wall_time,
            "mine": mine,
            "body": body_json(&ev.body),
            "dm": friend.map(|f| f.to_string()),
            "delivered": friend.filter(|_| mine).map(|_| !pending.is_some_and(|p| p.contains(key))),
            "live": live,
        })
    }

    /// Validates, applies and stores an event; emits it to the UI when new.
    /// Returns the cursor of the event when it was accepted (new or already known).
    fn ingest(&self, secret: &RoomSecret, signed: &SignedEvent) -> Option<EventKey> {
        self.ingest_ex(secret, signed, false).map(|(k, _)| k)
    }

    /// [`Self::ingest`] that also tells whether the event is new; `live` = came by gossip.
    fn ingest_ex(&self, secret: &RoomSecret, signed: &SignedEvent, live: bool) -> Option<(EventKey, bool)> {
        let topic = *secret.topic_id().as_bytes();
        let ev = signed.verify(&topic)?;
        let key = EventKey {
            lamport: ev.ev.lamport,
            id: ev.id,
        };
        {
            let mut rooms = self.shared.lock();
            let live = rooms.get_mut(&secret.0)?;
            if !live.admits(&ev) {
                tracing::debug!("room event rejected by room rules");
                return None;
            }
        }
        let added = self.shared.db.append_room_event(&secret.0, key, signed).ok()?;
        if added {
            let meta_changed;
            let replaced;
            {
                let mut rooms = self.shared.lock();
                let live = rooms.get_mut(&secret.0)?;
                // Re-check under the lock: another ingest may have applied a better event
                // while we were writing to the database.
                if !live.admits(&ev) {
                    drop(rooms);
                    let _ = self.shared.db.delete_room_event(&secret.0, &key);
                    return None;
                }
                replaced = match (&live.channel, &ev.ev.body) {
                    (Some(ch), Body::Document { kind, .. }) => {
                        ch.doc_best.get(kind).map(|(_, k)| *k).filter(|k| *k != key)
                    }
                    _ => None,
                };
                live.apply(&ev);
                meta_changed = matches!(ev.ev.body, Body::Meta { .. });
            }
            // One header per kind in the log: the log stays small for 002 pulls (R2).
            if let Some(old) = replaced {
                let _ = self.shared.db.delete_room_event(&secret.0, &old);
            }
            if let Body::Document { doc, .. } = &ev.ev.body {
                if let Some(ch) = self.shared.lock().get(&secret.0).and_then(|l| l.channel.as_ref()) {
                    let from = EndpointId::from_bytes(&ev.ev.author).unwrap_or(self.shared.me);
                    let _ = ch.releases.send(ChannelIn::Doc { doc: doc.clone(), from });
                }
                return Some((key, true));
            }
            if meta_changed {
                self.save_record(secret);
            }
            if let Body::Release { manifest } = &ev.ev.body {
                if let Some(ch) = self.shared.lock().get(&secret.0).and_then(|l| l.channel.as_ref()) {
                    let _ = ch.releases.send(ChannelIn::Release(manifest.clone()));
                }
                return Some((key, true));
            }
            let friend = self.dm_friend(secret);
            if let Some(friend) = friend
                && *friend.as_bytes() == ev.ev.author
                && matches!(ev.ev.body, Body::Chat { .. } | Body::FileShared { .. })
            {
                // Unread by arrival, not by Lamport time (research R8). History from before
                // this friendship (a copy kept by the friend) is not new.
                let wall = ev.ev.wall_time;
                let counted = self.shared.db.update_dm(&secret.0, |rec| {
                    if wall.saturating_add(DM_CLOCK_SKEW) >= rec.joined_at {
                        rec.unread = rec.unread.saturating_add(1);
                    }
                });
                if matches!(counted, Ok(Some(_))) {
                    self.shared.bus.emit(CoreEvent::FriendUpdate(json!({ "endpoint_id": friend.to_string() })));
                }
            }
            let pending = friend.map(|_| self.pending_set(secret));
            self.shared
                .bus
                .emit(CoreEvent::RoomEvent(self.event_dto_ext(secret, &key, &ev.ev, pending.as_ref(), live)));
        }
        Some((key, added))
    }

    fn save_record(&self, secret: &RoomSecret) {
        let Some((name, limit, creator)) = self
            .shared
            .lock()
            .get(&secret.0)
            .map(|l| (l.name.clone(), l.member_limit, l.created_by))
        else {
            return;
        };
        if let Ok(Some(mut rec)) = self.shared.db.get_room(&secret.0) {
            rec.name = name;
            rec.member_limit = limit;
            rec.created_by = creator.map(|c| *c.as_bytes());
            let _ = self.shared.db.put_room(&rec);
        }
    }

    /// Creates, signs, stores and broadcasts our own event.
    async fn publish_event(&self, secret: &RoomSecret, body: Body) -> Result<(EventKey, Value)> {
        let (lamport, sender, dm) = {
            let rooms = self.shared.lock();
            let live = rooms
                .get(&secret.0)
                .ok_or_else(|| CoreError::NotFound("room".into()))?;
            if live.dm.as_ref().is_some_and(|d| d.removed) {
                return Err(CoreError::FriendRemoved);
            }
            // A relayed event may carry any Lamport time, u64::MAX included.
            (live.lamport.saturating_add(1), live.sender.clone(), live.dm.is_some())
        };
        let ev = Unsigned {
            room: *secret.topic_id().as_bytes(),
            author: *self.shared.me.as_bytes(),
            lamport,
            wall_time: now_secs(),
            body,
        };
        if !ev.body.validate() {
            return Err(CoreError::Internal("invalid room event".into()));
        }
        let signed = SignedEvent::create(&self.shared.key, &ev);
        if dm {
            // Pending before the event exists, so that no ack can race ahead of it.
            let key = EventKey { lamport, id: signed.id() };
            self.shared.db.add_pending(&secret.0, &key)?;
        }
        let key = self
            .ingest(secret, &signed)
            .ok_or_else(|| CoreError::Internal("room event rejected".into()))?;
        if let Some(sender) = sender {
            let msg = seal_msg(secret, &RoomMsg::Event(signed));
            let sent = if msg.len() > sender.max_content_size() {
                tracing::debug!(bytes = msg.len(), "room event too big for gossip");
                false
            } else {
                match sender.broadcast(msg).await {
                    Ok(()) => true,
                    Err(e) => {
                        tracing::debug!("room event broadcast: {e}");
                        false
                    }
                }
            };
            // The friend pulls what gossip could not carry (research R4).
            if dm && !sent {
                self.send_dm(secret, DmMsg::Nudge).await;
            }
        }
        Ok((key, self.event_dto(secret, &key, &ev)))
    }

    /// Subscribes to the topic and starts the receive loop.
    async fn subscribe(&self, secret: RoomSecret, bootstrap: Vec<EndpointId>) -> Result<()> {
        let me = self.shared.me;
        let bootstrap: Vec<EndpointId> = bootstrap.into_iter().filter(|p| *p != me).collect();
        let topic = self
            .shared
            .gossip
            .subscribe(secret.topic_id(), bootstrap)
            .await
            .map_err(|e| CoreError::Network(format!("room topic: {e}")))?;
        let (sender, receiver) = topic.split();
        let this = self.clone_handle();
        let task = tokio::spawn(async move { this.receive(secret, receiver).await });
        let mut rooms = self.shared.lock();
        if let Some(live) = rooms.get_mut(&secret.0) {
            if let Some(old) = live.task.replace(task) {
                old.abort();
            }
            live.sender = Some(sender);
        } else {
            task.abort();
        }
        Ok(())
    }

    async fn receive(&self, secret: RoomSecret, mut rx: GossipReceiver) {
        while let Some(item) = rx.next().await {
            let Ok(event) = item else { break };
            match event {
                Event::Received(m) => {
                    let Some(msg) = open_msg(&secret, &m.content) else {
                        continue;
                    };
                    match msg {
                        RoomMsg::Event(signed) => {
                            let accepted = self.ingest_ex(&secret, &signed, true);
                            self.ack_live(&secret, &signed, accepted.is_some()).await;
                        }
                        RoomMsg::Presence {
                            endpoint_id,
                            nickname,
                        } => {
                            if let Ok(id) = EndpointId::from_bytes(&endpoint_id) {
                                self.on_presence(&secret, id, nickname);
                            }
                        }
                        RoomMsg::Announce(a) => self.on_announce(&secret, a),
                        RoomMsg::Dm(m) => self.on_dm(&secret, m).await,
                    }
                }
                Event::NeighborUp(peer) => {
                    self.remember_peer(&secret, peer);
                    self.send_presence(&secret).await;
                    // Whoever we meet may have events we missed (and vice versa).
                    let this = self.clone_handle();
                    tokio::spawn(async move { this.catch_up_from(&secret, peer).await });
                }
                _ => {}
            }
        }
    }

    fn on_presence(&self, secret: &RoomSecret, id: EndpointId, nickname: String) {
        if id == self.shared.me {
            return;
        }
        let changed = {
            let mut rooms = self.shared.lock();
            let Some(live) = rooms.get_mut(&secret.0) else {
                return;
            };
            if live.dm.as_ref().is_some_and(|d| d.friend != id) {
                return;
            }
            let nickname: String = nickname.chars().take(64).collect();
            let ttl = live.presence_ttl;
            let prev = live.presence.insert(id, (nickname.clone(), Instant::now()));
            prev.is_none_or(|(n, seen)| n != nickname || seen.elapsed() >= ttl)
        };
        self.remember_peer(secret, id);
        if changed {
            if self.dm_friend(secret) == Some(id)
                && let Ok(Some(mut f)) = self.shared.db.get_friend(id.as_bytes())
            {
                let nick: String = nickname.chars().take(64).collect();
                if !nick.is_empty() && f.nickname != nick {
                    f.nickname = nick;
                    let _ = self.shared.db.put_friend(&f);
                }
            }
            self.emit_presence(secret);
        }
    }

    fn emit_presence(&self, secret: &RoomSecret) {
        let online = self.presence(secret);
        self.shared.bus.emit(CoreEvent::RoomPresence {
            id: self.public_id(secret),
            online,
        });
        if let Some(friend) = self.dm_friend(secret) {
            self.shared.bus.emit(CoreEvent::FriendUpdate(json!({ "endpoint_id": friend.to_string() })));
        }
    }

    /// Online members including us.
    pub(crate) fn presence(&self, secret: &RoomSecret) -> Vec<OnlinePeer> {
        let mut out = vec![OnlinePeer {
            endpoint_id: self.shared.me.to_string(),
            nickname: self.shared.nickname(),
        }];
        let rooms = self.shared.lock();
        if let Some(live) = rooms.get(&secret.0) {
            let now = Instant::now();
            for (id, (nick, seen)) in &live.presence {
                if now.duration_since(*seen) < live.presence_ttl {
                    out.push(OnlinePeer {
                        endpoint_id: id.to_string(),
                        nickname: nick.clone(),
                    });
                }
            }
        }
        out
    }

    async fn send_presence(&self, secret: &RoomSecret) {
        let sender = self.shared.lock().get(&secret.0).and_then(|l| l.sender.clone());
        if let Some(sender) = sender {
            let msg = RoomMsg::Presence {
                endpoint_id: *self.shared.me.as_bytes(),
                nickname: self.shared.nickname(),
            };
            let _ = sender.broadcast(seal_msg(secret, &msg)).await;
            self.send_announce(secret, &sender).await;
        }
    }

    /// `Announce` of a channel, right after `Presence`, fitted to one gossip message.
    async fn send_announce(&self, secret: &RoomSecret, sender: &GossipSender) {
        let local = match self.shared.lock().get(&secret.0).and_then(|l| l.channel.as_ref()) {
            Some(ch) if !ch.muted => ch.local.clone(),
            _ => return,
        };
        let max = sender.max_content_size();
        let a = local.build(*self.shared.me.as_bytes(), max, |a| {
            seal_msg(secret, &RoomMsg::Announce(a.clone())).len()
        });
        let msg = seal_msg(secret, &RoomMsg::Announce(a));
        if msg.len() <= max {
            let _ = sender.broadcast(msg).await;
        } else {
            tracing::warn!(bytes = msg.len(), "announce does not fit a gossip message");
        }
    }

    fn on_announce(&self, secret: &RoomSecret, a: AnnounceV1) {
        if !a.validate() {
            return;
        }
        let Ok(id) = EndpointId::from_bytes(&a.endpoint_id) else { return };
        if id == self.shared.me {
            return;
        }
        let mut rooms = self.shared.lock();
        let Some(live) = rooms.get_mut(&secret.0) else { return };
        let ttl = live.presence_ttl;
        let Some(ch) = live.channel.as_mut() else { return };
        if !ch.announces.contains_key(&id) {
            ch.announces.retain(|_, (_, seen)| seen.elapsed() < ttl);
            if ch.announces.len() >= MAX_ANNOUNCES {
                return;
            }
        }
        ch.announces.insert(id, (a, Instant::now()));
    }

    /// Delivery messages of a direct chat (research R4); ignored elsewhere.
    async fn on_dm(&self, secret: &RoomSecret, msg: DmMsg) {
        let Some(friend) = self.dm_friend(secret) else { return };
        match msg {
            DmMsg::Nudge => {
                // Answers with an ack even when the pull brings nothing (a lost ack).
                let this = self.clone_handle();
                let secret = *secret;
                tokio::spawn(async move {
                    let _ = this.catch_up_from(&secret, friend).await;
                });
            }
            DmMsg::Ack { mut ids, through } => {
                ids.truncate(MAX_ACK_IDS);
                let gone = self.shared.db.remove_pending(&secret.0, &ids, through).unwrap_or_default();
                if !gone.is_empty() {
                    self.shared.bus.emit(CoreEvent::DmDelivered {
                        id: self.public_id(secret),
                        event_ids: gone.iter().map(cursor).collect(),
                    });
                }
            }
        }
    }

    /// Sends a delivery message of a direct chat.
    async fn send_dm(&self, secret: &RoomSecret, msg: DmMsg) {
        let sender = self.shared.lock().get(&secret.0).and_then(|l| l.sender.clone());
        if let Some(sender) = sender {
            let _ = sender.broadcast(seal_msg(secret, &RoomMsg::Dm(msg))).await;
        }
    }

    /// Acks a live event of the friend once the catch-up of this session is done; before
    /// that, the ack `through` the watermark covers it.
    async fn ack_live(&self, secret: &RoomSecret, signed: &SignedEvent, accepted: bool) {
        if !accepted {
            return;
        }
        let ready = self
            .shared
            .lock()
            .get(&secret.0)
            .and_then(|l| l.dm.as_ref())
            .is_some_and(|d| d.acked_live);
        if !ready {
            return;
        }
        let Some(friend) = self.dm_friend(secret) else { return };
        let from_friend = postcard::from_bytes::<Unsigned>(&signed.payload).is_ok_and(|u| u.author == *friend.as_bytes());
        if from_friend {
            if self.debug_drop_ack(secret) {
                return;
            }
            self.send_dm(secret, DmMsg::Ack { ids: vec![signed.id()], through: None }).await;
        }
    }

    fn remember_peer(&self, secret: &RoomSecret, peer: EndpointId) {
        let db = &self.shared.db;
        let mut peers = db.get_room_peers(&secret.0).unwrap_or_default();
        let b = *peer.as_bytes();
        peers.retain(|p| *p != b);
        peers.insert(0, b);
        peers.truncate(MAX_KNOWN_PEERS);
        let _ = db.put_room_peers(&secret.0, &peers);
    }

    fn catch_up_start(&self, secret: &RoomSecret) -> Option<EventKey> {
        self.shared.lock().get(&secret.0).and_then(Live::catch_up_after)
    }

    async fn catch_up_from(&self, secret: &RoomSecret, peer: EndpointId) -> std::result::Result<(), PullError> {
        let after = self.catch_up_start(secret);
        let friend = self.dm_friend(secret);
        if friend.is_some_and(|f| f != peer) {
            return Err(PullError::Failed);
        }
        let events = match sync::pull(&self.shared.endpoint, peer, secret, after).await {
            Ok(e) => e,
            Err(e) => {
                if e == PullError::Unknown && friend.is_some() {
                    self.on_peer_forgot_dm(secret);
                }
                return Err(e);
            }
        };
        let topic = *secret.topic_id().as_bytes();
        let mut max_key = None;
        let mut new_chats = 0u32;
        let joined_at = self.shared.db.get_dm(&secret.0).ok().flatten().map(|r| r.joined_at).unwrap_or(0);
        for e in &events {
            if let Some((key, added)) = self.ingest_ex(secret, e, false) {
                max_key = max_key.max(Some(key));
                if added
                    && friend.is_some()
                    && e.verify(&topic).is_some_and(|ev| {
                        friend.is_some_and(|f| ev.ev.author == *f.as_bytes())
                            && matches!(ev.ev.body, Body::Chat { .. })
                            && ev.ev.wall_time.saturating_add(DM_CLOCK_SKEW) >= joined_at
                    })
                {
                    new_chats += 1;
                }
            }
        }
        if let Some(friend) = friend {
            let complete = events.len() < sync::MAX_EVENTS;
            let synced = {
                let mut rooms = self.shared.lock();
                let Some(dm) = rooms.get_mut(&secret.0).and_then(|l| l.dm.as_mut()) else {
                    return Ok(());
                };
                if complete {
                    dm.synced = dm.synced.max(max_key);
                }
                dm.acked_live = true;
                dm.synced
            };
            let _ = self.shared.db.update_dm(&secret.0, |rec| {
                rec.synced = rec.synced.max(synced);
            });
            if new_chats > 0 {
                self.shared.bus.emit(CoreEvent::DmCaughtUp { friend: friend.to_string(), count: new_chats });
            }
            if !self.debug_drop_ack(secret) {
                self.send_dm(secret, DmMsg::Ack { ids: Vec::new(), through: synced }).await;
            }
        }
        Ok(())
    }

    /// The friend's node answered that it has no such chat: it removed us (research R7).
    fn on_peer_forgot_dm(&self, secret: &RoomSecret) {
        let friend = {
            let mut rooms = self.shared.lock();
            let Some(dm) = rooms.get_mut(&secret.0).and_then(|l| l.dm.as_mut()) else { return };
            if dm.removed || !dm.friend_seen {
                return;
            }
            dm.removed = true;
            dm.friend
        };
        if let Ok(Some(mut f)) = self.shared.db.get_friend(friend.as_bytes()) {
            f.removed_by_peer = true;
            let _ = self.shared.db.put_friend(&f);
        }
        self.shared.bus.emit(CoreEvent::FriendUpdate(json!({ "endpoint_id": friend.to_string() })));
    }

    /// Peers that may be online: rendezvous record and the local cache.
    async fn bootstrap_candidates(&self, secret: &RoomSecret, extra: &[EndpointId]) -> Vec<EndpointId> {
        let me = self.shared.me;
        let mut out: Vec<EndpointId> = extra.to_vec();
        let friend = self.dm_friend(secret);
        if let Some(f) = friend {
            // A direct chat has no rendezvous record: the friend is known.
            out.insert(0, f);
        } else if let Some(r) = &self.shared.rendezvous {
            out.extend(r.resolve(&secret.spot()).await);
        }
        for b in self.shared.db.get_room_peers(&secret.0).unwrap_or_default() {
            if let Ok(p) = EndpointId::from_bytes(&b) {
                out.push(p);
            }
        }
        let mut seen = Vec::new();
        out.retain(|p| *p != me && !seen.contains(p) && {
            seen.push(*p);
            true
        });
        out
    }

    async fn publish_rendezvous(&self, secret: &RoomSecret) {
        let Some(r) = &self.shared.rendezvous else {
            return;
        };
        if self.dm_friend(secret).is_some() {
            return;
        }
        let (online, channel) = self
            .shared
            .lock()
            .get(&secret.0)
            .map(|l| (l.online(), l.channel.is_some()))
            .unwrap_or_default();
        if channel {
            // A channel record outlives its writers: the publisher leaves, clients keep
            // serving. A member that does not see the others online yet must not drop them,
            // so the record is merged (me, online, earlier ones), not replaced.
            r.announce(&secret.spot(), self.shared.me, &online).await;
        } else {
            let mut peers = vec![self.shared.me];
            peers.extend(online);
            r.publish(&secret.spot(), &peers).await;
        }
        if let Some(l) = self.shared.lock().get_mut(&secret.0) {
            l.last_publish = Some(Instant::now());
        }
    }

    fn clone_handle(&self) -> Rooms {
        Rooms {
            shared: self.shared.clone(),
        }
    }

    fn spawn_publish(&self, secret: RoomSecret) {
        if self.shared.rendezvous.is_none() || self.dm_friend(&secret).is_some() {
            return;
        }
        let this = self.clone_handle();
        tokio::spawn(async move { this.publish_rendezvous(&secret).await });
    }

    fn load_live(&self, secret: RoomSecret, rec: &RoomRecord) {
        self.load_live_with(secret, rec, |_| {});
    }

    /// Rebuilds the state from the log; `init` runs before the log is applied.
    fn load_live_with(&self, secret: RoomSecret, rec: &RoomRecord, init: impl FnOnce(&mut Live)) {
        let mut live = Live::new(secret, rec);
        init(&mut live);
        let topic = live.topic;
        let mut after = None;
        loop {
            let page = self
                .shared
                .db
                .room_events_after::<SignedEvent>(&secret.0, after, 1000)
                .unwrap_or_default();
            if page.is_empty() {
                break;
            }
            for (key, signed) in &page {
                if let Some(ev) = signed.verify(&topic) {
                    live.apply(&ev);
                }
                after = Some(*key);
            }
        }
        self.shared.lock().insert(secret.0, live);
    }

    // ---- API ---------------------------------------------------------------------------

    pub(crate) async fn create(&self, name: &str, member_limit: Option<u8>) -> Result<RoomInfo> {
        let name = name.trim().to_owned();
        let member_limit = member_limit.unwrap_or(DEFAULT_MEMBERS);
        let meta = Body::Meta {
            name: name.clone(),
            member_limit,
        };
        if !meta.validate() {
            return Err(CoreError::Internal("room name 1–64 chars, limit 2–50".into()));
        }
        let secret = RoomSecret::random();
        let rec = RoomRecord {
            id: secret.0,
            name: name.clone(),
            member_limit,
            created_by: Some(*self.shared.me.as_bytes()),
            joined_at: now_secs(),
            last_read: None,
        };
        self.shared.db.put_room(&rec)?;
        self.load_live(secret, &rec);
        self.subscribe(secret, Vec::new()).await?;
        self.publish_event(&secret, meta).await?;
        self.publish_event(
            &secret,
            Body::Join {
                nickname: self.shared.nickname(),
            },
        )
        .await?;
        self.spawn_publish(secret);
        self.info(&secret)
    }

    /// Joins by ID. `extra` = known addresses of members (tests, invite links later).
    pub(crate) async fn join(&self, id_text: &str, extra: &[EndpointId]) -> Result<RoomInfo> {
        let secret = RoomSecret::parse(id_text)?;
        if self.shared.lock().contains_key(&secret.0) {
            return self.info(&secret);
        }
        let mut candidates = self.bootstrap_candidates(&secret, extra).await;
        // A room created a moment ago may not be in the rendezvous record yet.
        for _ in 0..JOIN_RESOLVE_RETRIES {
            if !candidates.is_empty() || self.shared.rendezvous.is_none() {
                break;
            }
            tokio::time::sleep(JOIN_RESOLVE_PAUSE).await;
            candidates = self.bootstrap_candidates(&secret, extra).await;
        }
        if candidates.is_empty() {
            return Err(CoreError::RoomNotFound);
        }
        let mut full = false;
        let mut history = None;
        let mut reached = Vec::new();
        for peer in &candidates {
            match sync::pull(&self.shared.endpoint, *peer, &secret, None).await {
                Ok(events) => {
                    reached.push(*peer);
                    if history.is_none() {
                        history = Some(events);
                    }
                    break;
                }
                Err(PullError::RoomFull) => full = true,
                Err(PullError::Failed | PullError::Unknown) => {}
            }
        }
        let Some(events) = history else {
            return Err(if full { CoreError::RoomFull } else { CoreError::RoomNotFound });
        };
        let rec = RoomRecord {
            id: secret.0,
            name: "…".into(),
            member_limit: DEFAULT_MEMBERS,
            created_by: None,
            joined_at: now_secs(),
            last_read: None,
        };
        self.shared.db.put_room(&rec)?;
        self.load_live(secret, &rec);
        match self.finish_join(secret, &events, &reached, &candidates).await {
            Ok(info) => Ok(info),
            Err(e) => {
                // Do not leave a half-joined room behind.
                let live = self.shared.lock().remove(&secret.0);
                if let Some(t) = live.and_then(|mut l| l.task.take()) {
                    t.abort();
                }
                let _ = self.shared.db.delete_room(&secret.0);
                Err(e)
            }
        }
    }

    async fn finish_join(
        &self,
        secret: RoomSecret,
        events: &[SignedEvent],
        reached: &[EndpointId],
        candidates: &[EndpointId],
    ) -> Result<RoomInfo> {
        for e in events {
            self.ingest(&secret, e);
        }
        self.save_record(&secret);
        for p in reached {
            self.remember_peer(&secret, *p);
        }
        let mut bootstrap = reached.to_vec();
        bootstrap.extend(candidates.iter().copied().filter(|p| !reached.contains(p)).take(4));
        self.subscribe(secret, bootstrap).await?;
        self.publish_event(
            &secret,
            Body::Join {
                nickname: self.shared.nickname(),
            },
        )
        .await?;
        self.send_presence(&secret).await;
        // Mark the history as read: it is not "new" for someone who just joined.
        self.mark_read(&secret)?;
        self.spawn_publish(secret);
        self.info(&secret)
    }

    /// Re-joins the rooms of the database at start; the network part runs in background.
    pub(crate) async fn restore(&self) -> Result<()> {
        for rec in self.shared.db.list_rooms()? {
            let secret = RoomSecret(rec.id);
            self.load_live(secret, &rec);
            let this = self.clone_handle();
            tokio::spawn(async move {
                let bootstrap = this.bootstrap_candidates(&secret, &[]).await;
                if let Err(e) = this.subscribe(secret, bootstrap.clone()).await {
                    tracing::warn!("room restore: {e}");
                    return;
                }
                for peer in bootstrap.into_iter().take(4) {
                    if this.catch_up_from(&secret, peer).await.is_ok() {
                        break;
                    }
                }
                this.send_presence(&secret).await;
                this.publish_rendezvous(&secret).await;
            });
        }
        let removed: HashSet<[u8; 32]> = self
            .shared
            .db
            .list_friends()?
            .into_iter()
            .filter(|f| f.removed_by_peer)
            .map(|f| f.endpoint_id)
            .collect();
        for (id, rec) in self.shared.db.list_dms()? {
            let Ok(friend) = EndpointId::from_bytes(&rec.friend) else { continue };
            let secret = RoomSecret(id);
            self.open_dm(secret, friend, &rec, removed.contains(&rec.friend), false).await;
        }
        self.shared.restored.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    // ---- direct chats (specs/004-friends-direct-messages) --------------------------------

    /// Loads a direct chat and joins it in the background: catch-up at the friend first,
    /// then (for a new friendship) `Join`, so that our next events get a fresh Lamport time.
    /// An open chat is reset instead: watermark cleared, `removed` dropped (research R7).
    pub(crate) async fn open_dm(&self, secret: RoomSecret, friend: EndpointId, rec: &DmRecord, removed: bool, join: bool) {
        let exists = {
            let mut rooms = self.shared.lock();
            match rooms.get_mut(&secret.0).and_then(|l| l.dm.as_mut()) {
                Some(dm) => {
                    dm.synced = rec.synced;
                    dm.removed = removed;
                    true
                }
                None => false,
            }
        };
        if !exists {
            let room = RoomRecord {
                id: secret.0,
                name: String::new(),
                member_limit: 2,
                created_by: None,
                joined_at: rec.joined_at,
                last_read: None,
            };
            self.load_live_with(secret, &room, |live| {
                let mut dm = DmLive::new(self.shared.me, friend, rec.synced);
                dm.removed = removed;
                live.dm = Some(dm);
            });
        }
        if join {
            // A new friendship: history kept from an earlier one says nothing about
            // whether the friend has opened this chat yet, so an `Unknown` answer
            // must not mark it removed until the friend's new events arrive.
            if let Some(dm) = self.shared.lock().get_mut(&secret.0).and_then(|l| l.dm.as_mut()) {
                dm.friend_seen = false;
            }
        }
        let this = self.clone_handle();
        tokio::spawn(async move {
            if !exists {
                let bootstrap = this.bootstrap_candidates(&secret, &[]).await;
                if let Err(e) = this.subscribe(secret, bootstrap).await {
                    tracing::warn!("dm subscribe: {e}");
                    return;
                }
            } else {
                let sender = this.shared.lock().get(&secret.0).and_then(|l| l.sender.clone());
                if let Some(sender) = sender {
                    let _ = sender.join_peers(vec![friend]).await;
                }
            }
            let _ = this.catch_up_from(&secret, friend).await;
            if join {
                let nickname = this.shared.nickname();
                if let Err(e) = this.publish_event(&secret, Body::Join { nickname }).await {
                    tracing::debug!("dm join: {e}");
                }
            }
            this.send_presence(&secret).await;
        });
    }

    /// Leaves a direct chat (no `Leave` event: the friend learns it by `Removed`).
    pub(crate) fn close_dm(&self, secret: &RoomSecret) {
        let live = self.shared.lock().remove(&secret.0);
        if let Some(mut l) = live
            && let Some(t) = l.task.take()
        {
            t.abort();
        }
    }

    /// Secret of the open direct chat with `friend`.
    pub(crate) fn dm_of(&self, friend: &EndpointId) -> Option<RoomSecret> {
        self.shared
            .lock()
            .values()
            .find(|l| l.dm.as_ref().is_some_and(|d| d.friend == *friend))
            .map(|l| l.secret)
    }

    pub(crate) fn dm_online(&self, secret: &RoomSecret) -> bool {
        let rooms = self.shared.lock();
        rooms.get(&secret.0).is_some_and(|l| l.dm.as_ref().is_some_and(|d| l.online().contains(&d.friend)))
    }

    /// Marks the chat as removed by the friend (`Removed` received).
    pub(crate) fn dm_set_removed(&self, secret: &RoomSecret) {
        if let Some(dm) = self.shared.lock().get_mut(&secret.0).and_then(|l| l.dm.as_mut()) {
            dm.removed = true;
        }
    }

    /// Nudges, reconnects and probes direct chats (research R4–R5). Called every second.
    async fn dm_tick(&self, secret: &RoomSecret) {
        enum Act {
            Nothing,
            Nudge,
            Rejoin(EndpointId, bool),
        }
        let has_pending = !self.shared.db.pending_keys(&secret.0).unwrap_or_default().is_empty();
        let act = {
            let mut rooms = self.shared.lock();
            let Some(live) = rooms.get_mut(&secret.0) else { return };
            let online = live.online();
            let Some(dm) = live.dm.as_mut() else { return };
            let due = |t: Option<Instant>, every: Duration| t.is_none_or(|t| t.elapsed() >= every);
            if online.contains(&dm.friend) {
                if has_pending && due(dm.last_nudge, DM_NUDGE_EVERY) {
                    dm.last_nudge = Some(Instant::now());
                    Act::Nudge
                } else {
                    Act::Nothing
                }
            } else if due(dm.last_rejoin, DM_REJOIN_EVERY) {
                dm.last_rejoin = Some(Instant::now());
                let probe = due(dm.last_probe, DM_PROBE_EVERY);
                if probe {
                    dm.last_probe = Some(Instant::now());
                }
                Act::Rejoin(dm.friend, probe)
            } else {
                Act::Nothing
            }
        };
        match act {
            Act::Nothing => {}
            Act::Nudge => self.send_dm(secret, DmMsg::Nudge).await,
            Act::Rejoin(friend, probe) => {
                // In the background: a slow subscribe must not hold up the tick of
                // every other room (`last_rejoin` keeps these 30 s apart).
                let this = self.clone_handle();
                let secret = *secret;
                tokio::spawn(async move {
                    let sender = this.shared.lock().get(&secret.0).and_then(|l| l.sender.clone());
                    match sender {
                        Some(sender) => {
                            let _ = sender.join_peers(vec![friend]).await;
                        }
                        None => {
                            let bootstrap = this.bootstrap_candidates(&secret, &[]).await;
                            let _ = this.subscribe(secret, bootstrap).await;
                        }
                    }
                    if probe {
                        let _ = this.catch_up_from(&secret, friend).await;
                    }
                });
            }
        }
    }

    /// Test hook: the next acks of this chat are dropped.
    pub(crate) fn debug_drop_acks(&self, secret: &RoomSecret, n: u32) {
        *self.shared.drop_acks.lock().unwrap_or_else(PoisonError::into_inner) = Some((secret.0, n));
    }

    fn debug_drop_ack(&self, secret: &RoomSecret) -> bool {
        let mut g = self.shared.drop_acks.lock().unwrap_or_else(PoisonError::into_inner);
        match g.as_mut() {
            Some((s, n)) if *s == secret.0 && *n > 0 => {
                *n -= 1;
                true
            }
            _ => false,
        }
    }

    pub(crate) async fn leave(&self, secret: &RoomSecret) -> Result<()> {
        if self.shared.lock().contains_key(&secret.0) {
            let _ = self.publish_event(secret, Body::Leave).await;
        }
        let live = self.shared.lock().remove(&secret.0);
        if let Some(mut l) = live
            && let Some(t) = l.task.take() {
                t.abort();
            }
        self.shared.db.delete_room(&secret.0)?;
        Ok(())
    }

    pub(crate) fn info(&self, secret: &RoomSecret) -> Result<RoomInfo> {
        let rec = self
            .shared
            .db
            .get_room(&secret.0)?
            .ok_or_else(|| CoreError::NotFound("room".into()))?;
        let me = self.shared.me;
        let unread = self
            .shared
            .db
            .room_events_after::<SignedEvent>(&secret.0, rec.last_read, 10_000)?
            .into_iter()
            .filter(|(_, s)| {
                postcard::from_bytes::<Unsigned>(&s.payload)
                    .map(|u| u.author != *me.as_bytes())
                    .unwrap_or(false)
            })
            .count();
        let (name, limit, online) = self
            .shared
            .lock()
            .get(&secret.0)
            .map(|l| (l.name.clone(), l.member_limit, l.online().len()))
            .unwrap_or((rec.name.clone(), rec.member_limit, 0));
        Ok(RoomInfo {
            id: secret.hex(),
            id_text: secret.display(),
            name,
            member_limit: limit,
            unread_count: u32::try_from(unread).unwrap_or(u32::MAX),
            online_count: u32::try_from(online + 1).unwrap_or(u32::MAX),
        })
    }

    pub(crate) fn list(&self) -> Result<Vec<RoomInfo>> {
        let mut out = Vec::new();
        let mut recs = self.shared.db.list_rooms()?;
        recs.sort_by_key(|r| std::cmp::Reverse(r.joined_at));
        for rec in recs {
            out.push(self.info(&RoomSecret(rec.id))?);
        }
        Ok(out)
    }

    pub(crate) fn messages(&self, secret: &RoomSecret, before: Option<&str>, limit: usize) -> Result<Vec<Value>> {
        let before = before.map(parse_cursor).transpose()?;
        let topic = *secret.topic_id().as_bytes();
        let page = self
            .shared
            .db
            .room_events_before::<SignedEvent>(&secret.0, before, limit.clamp(1, 500))?;
        let pending = self.dm_friend(secret).map(|_| self.pending_set(secret));
        Ok(page
            .into_iter()
            .filter_map(|(key, signed)| {
                let ev = signed.verify(&topic)?;
                Some(self.event_dto_ext(secret, &key, &ev.ev, pending.as_ref(), false))
            })
            .collect())
    }

    pub(crate) fn mark_read(&self, secret: &RoomSecret) -> Result<()> {
        if let Some(rec) = self.shared.db.get_dm(&secret.0)? {
            if rec.unread != 0 {
                self.shared.db.update_dm(&secret.0, |r| r.unread = 0)?;
                if let Some(friend) = self.dm_friend(secret) {
                    self.shared.bus.emit(CoreEvent::FriendUpdate(json!({ "endpoint_id": friend.to_string() })));
                }
            }
            return Ok(());
        }
        let last = self
            .shared
            .db
            .room_events_before::<SignedEvent>(&secret.0, None, 1)?
            .into_iter()
            .next()
            .map(|(k, _)| k);
        if let Some(mut rec) = self.shared.db.get_room(&secret.0)? {
            rec.last_read = last;
            self.shared.db.put_room(&rec)?;
        }
        Ok(())
    }

    pub(crate) async fn send(&self, secret: &RoomSecret, text: &str) -> Result<Value> {
        let text = text.trim_end().to_owned();
        Ok(self.publish_event(secret, Body::Chat { text }).await?.1)
    }

    pub(crate) async fn share_file(
        &self,
        secret: &RoomSecret,
        root_hash: [u8; 32],
        name: String,
        size: u64,
        file_count: u32,
        invite: String,
    ) -> Result<Value> {
        let body = Body::FileShared {
            root_hash,
            name,
            size,
            file_count,
            invite,
        };
        Ok(self.publish_event(secret, body).await?.1)
    }

    pub(crate) async fn remove_file(&self, secret: &RoomSecret, root_hash: [u8; 32]) -> Result<Value> {
        let mine = self
            .shared
            .lock()
            .get(&secret.0)
            .and_then(|l| l.files.get(&root_hash).map(|f| f.author == self.shared.me))
            .unwrap_or(false);
        if !mine {
            return Err(CoreError::Internal("only the author can remove a file".into()));
        }
        Ok(self.publish_event(secret, Body::FileRemoved { root_hash }).await?.1)
    }

    pub(crate) fn file(&self, secret: &RoomSecret, root_hash: &[u8; 32]) -> Option<FileInfo> {
        self.shared.lock().get(&secret.0)?.files.get(root_hash).cloned()
    }

    pub(crate) fn online_peers(&self, secret: &RoomSecret) -> Vec<EndpointId> {
        self.shared
            .lock()
            .get(&secret.0)
            .map(|l| l.online())
            .unwrap_or_default()
    }

    /// Files of the room with the author nickname, newest first.
    pub(crate) fn files(&self, secret: &RoomSecret) -> Vec<RoomFileEntry> {
        let rooms = self.shared.lock();
        let Some(live) = rooms.get(&secret.0) else {
            return Vec::new();
        };
        let mut list: Vec<_> = live
            .files
            .iter()
            .map(|(h, f)| ((*h, f.clone()), live.nicknames.get(&f.author).cloned()))
            .collect();
        list.sort_by_key(|((_, f), _)| std::cmp::Reverse(f.wall_time));
        list
    }

    pub(crate) fn me(&self) -> EndpointId {
        self.shared.me
    }

    /// Every second: presence broadcasts, expiry and rendezvous refresh.
    pub(crate) async fn tick(&self, n: u32) {
        let secrets: Vec<RoomSecret> = self.shared.lock().values().map(|l| l.secret).collect();
        for secret in secrets {
            if n.is_multiple_of(PRESENCE_EVERY.as_secs() as u32) {
                self.send_presence(&secret).await;
            }
            let (expired, publish) = {
                let mut rooms = self.shared.lock();
                let Some(live) = rooms.get_mut(&secret.0) else {
                    continue;
                };
                let ttl = live.presence_ttl;
                let before = live.presence.len();
                live.presence
                    .retain(|_, (_, seen)| seen.elapsed() < ttl);
                if let Some(ch) = live.channel.as_mut() {
                    ch.announces.retain(|_, (_, seen)| seen.elapsed() < ttl);
                }
                let publish = live.last_publish.is_none_or(|t| t.elapsed() >= PUBLISH_EVERY);
                (live.presence.len() != before, publish)
            };
            if expired {
                self.emit_presence(&secret);
            }
            self.channel_tick(&secret).await;
            self.dm_tick(&secret).await;
            if publish {
                if let Some(l) = self.shared.lock().get_mut(&secret.0) {
                    l.last_publish = Some(Instant::now());
                }
                self.spawn_publish(secret);
            }
        }
    }

    // ---- update channels (specs/002-update-channel) -------------------------------------

    /// Opens the room of a channel (`secret` = [`RoomSecret::channel_room`]). Does not wait
    /// for the network: peers are looked up in the background and again every
    /// [`CHANNEL_RESOLVE_EVERY`] while nobody is online. Stored manifests are not replayed
    /// on the returned receiver: read them with [`Self::channel_manifests`].
    pub(crate) async fn open_channel(
        &self,
        secret: RoomSecret,
        publisher: PublisherPub,
        extra: Vec<EndpointId>,
    ) -> Result<mpsc::UnboundedReceiver<ChannelIn>> {
        let (tx, rx) = mpsc::unbounded_channel();
        let rec = RoomRecord {
            id: secret.0,
            name: "channel".into(),
            member_limit: MAX_MEMBERS,
            created_by: None,
            joined_at: now_secs(),
            last_read: None,
        };
        {
            if let Some(old) = self.shared.lock().remove(&secret.0)
                && let Some(t) = old.task
            {
                t.abort();
            }
        }
        let mut live = Live::new(secret, &rec);
        live.channel = Some(ChannelLive::new(publisher, tx));
        self.shared.lock().insert(secret.0, live);
        let seen: HashSet<[u8; 32]> = self.channel_manifests(&secret).iter().map(SignedManifest::id).collect();
        let docs = self.channel_doc_log(&secret);
        if let Some(ch) = self.shared.lock().get_mut(&secret.0).and_then(|l| l.channel.as_mut()) {
            ch.seen = seen;
            for (key, kind, doc) in docs {
                ch.seen_docs.insert(doc.id());
                if let Some(rank) = doc.rank() {
                    ch.doc_best.insert(kind, (rank, key));
                }
            }
        }
        self.subscribe(secret, Vec::new()).await?;
        let this = self.clone_handle();
        tokio::spawn(async move { this.channel_resolve(&secret, &extra).await });
        Ok(rx)
    }

    /// Looks peers up (rendezvous, cache, `extra`), joins them on the topic and pulls the log.
    /// Returns how many peers answered the pull.
    pub(crate) async fn channel_resolve(&self, secret: &RoomSecret, extra: &[EndpointId]) -> usize {
        if let Some(ch) = self.shared.lock().get_mut(&secret.0).and_then(|l| l.channel.as_mut()) {
            ch.last_resolve = Some(Instant::now());
        }
        let candidates = self.bootstrap_candidates(secret, extra).await;
        let sender = self.shared.lock().get(&secret.0).and_then(|l| l.sender.clone());
        if let Some(sender) = &sender
            && !candidates.is_empty()
        {
            let _ = sender.join_peers(candidates.clone()).await;
        }
        let mut answered = 0;
        for peer in candidates.into_iter().take(4) {
            if self.catch_up_from(secret, peer).await.is_ok() {
                self.remember_peer(secret, peer);
                answered += 1;
                if let Some(ch) = self.shared.lock().get_mut(&secret.0).and_then(|l| l.channel.as_mut()) {
                    ch.last_answer = Some(Instant::now());
                }
            }
        }
        self.send_presence(secret).await;
        self.publish_rendezvous(secret).await;
        answered
    }

    async fn channel_tick(&self, secret: &RoomSecret) {
        let due = {
            let rooms = self.shared.lock();
            let Some(live) = rooms.get(&secret.0) else { return };
            let Some(ch) = &live.channel else { return };
            live.online().is_empty()
                && ch.last_resolve.is_none_or(|t| t.elapsed() >= CHANNEL_RESOLVE_EVERY)
        };
        if due {
            if let Some(ch) = self.shared.lock().get_mut(&secret.0).and_then(|l| l.channel.as_mut()) {
                ch.last_resolve = Some(Instant::now());
            }
            let this = self.clone_handle();
            let secret = *secret;
            tokio::spawn(async move { this.channel_resolve(&secret, &[]).await });
        }
    }

    /// When a member last answered a pull of the channel log.
    pub(crate) fn channel_last_answer(&self, secret: &RoomSecret) -> Option<Instant> {
        self.shared.lock().get(&secret.0)?.channel.as_ref()?.last_answer
    }

    /// Valid manifests of the channel log, in log order.
    pub(crate) fn channel_manifests(&self, secret: &RoomSecret) -> Vec<SignedManifest> {
        let (topic, publisher) = {
            let rooms = self.shared.lock();
            let Some(live) = rooms.get(&secret.0) else { return Vec::new() };
            let Some(ch) = &live.channel else { return Vec::new() };
            (live.topic, ch.publisher)
        };
        let mut out = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .shared
                .db
                .room_events_after::<SignedEvent>(&secret.0, after, 1000)
                .unwrap_or_default();
            if page.is_empty() {
                break;
            }
            for (key, signed) in &page {
                after = Some(*key);
                if let Some(ev) = signed.verify(&topic)
                    && let Body::Release { manifest } = ev.ev.body
                    && manifest.verify(&topic, &publisher).is_ok()
                {
                    out.push(manifest);
                }
            }
        }
        out
    }

    /// Best document header per kind from the log; worse ones are deleted (one header per
    /// kind, research R2), so this also repairs a log left by a crash between the two.
    fn channel_doc_log(&self, secret: &RoomSecret) -> Vec<(EventKey, String, SignedDoc)> {
        let (topic, publisher) = {
            let rooms = self.shared.lock();
            let Some(live) = rooms.get(&secret.0) else { return Vec::new() };
            let Some(ch) = &live.channel else { return Vec::new() };
            (live.topic, ch.publisher)
        };
        let mut best: HashMap<String, DocLogEntry> = HashMap::new();
        let mut worse = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .shared
                .db
                .room_events_after::<SignedEvent>(&secret.0, after, 1000)
                .unwrap_or_default();
            if page.is_empty() {
                break;
            }
            for (key, signed) in &page {
                after = Some(*key);
                let Some(ev) = signed.verify(&topic) else { continue };
                let Body::Document { kind, doc } = ev.ev.body else { continue };
                let Ok(d) = doc.verify(&topic, &publisher, &kind) else {
                    worse.push(*key);
                    continue;
                };
                let rank = (d.seq, doc.body());
                match best.get(&kind) {
                    Some((old, _, r)) if !crate::channel::doc::better(rank, *r) => {
                        if old != key {
                            worse.push(*key);
                        }
                    }
                    prev => {
                        if let Some((old, _, _)) = prev {
                            worse.push(*old);
                        }
                        best.insert(kind, (*key, doc, rank));
                    }
                }
            }
        }
        for key in worse {
            let _ = self.shared.db.delete_room_event(&secret.0, &key);
        }
        best.into_iter().map(|(kind, (key, doc, _))| (key, kind, doc)).collect()
    }

    /// Current best document headers of the channel log.
    pub(crate) fn channel_docs(&self, secret: &RoomSecret) -> Vec<SignedDoc> {
        self.channel_doc_log(secret).into_iter().map(|(_, _, d)| d).collect()
    }

    /// Publishes a document header (signed by the publisher key).
    pub(crate) async fn publish_doc(&self, secret: &RoomSecret, kind: String, doc: SignedDoc) -> Result<()> {
        self.publish_event(secret, Body::Document { kind, doc }).await.map(|_| ())
    }

    /// Sets our part of the channel `Announce`; `now` = send it right away.
    pub(crate) async fn set_channel_announce(&self, secret: &RoomSecret, local: LocalAnnounce, now: bool) {
        if let Some(ch) = self.shared.lock().get_mut(&secret.0).and_then(|l| l.channel.as_mut()) {
            ch.local = local;
        } else {
            return;
        }
        if now {
            let sender = self.shared.lock().get(&secret.0).and_then(|l| l.sender.clone());
            if let Some(sender) = sender {
                self.send_announce(secret, &sender).await;
            }
        }
    }

    /// Sends `Presence` and `Announce` now (e.g. after a `Permission` answer).
    pub(crate) async fn announce_now(&self, secret: &RoomSecret) {
        self.send_presence(secret).await;
    }

    /// Unexpired announcements of the online members.
    pub(crate) fn channel_announces(&self, secret: &RoomSecret) -> Vec<(EndpointId, AnnounceV1, Instant)> {
        let rooms = self.shared.lock();
        let Some(live) = rooms.get(&secret.0) else { return Vec::new() };
        let Some(ch) = &live.channel else { return Vec::new() };
        let ttl = live.presence_ttl;
        ch.announces
            .iter()
            .filter(|(_, (_, seen))| seen.elapsed() < ttl)
            .map(|(id, (a, seen))| (*id, a.clone(), *seen))
            .collect()
    }

    /// Test hook: sets the expiry time of presence and announcements for this room.
    pub(crate) fn debug_set_presence_ttl(&self, secret: &RoomSecret, ttl: Duration) {
        if let Some(live) = self.shared.lock().get_mut(&secret.0) {
            live.presence_ttl = ttl;
        }
    }

    /// The check of the blob gate: `peer` online in the channel room (research R4).
    pub(crate) fn online_check(&self) -> crate::share::OnlineCheck {
        let shared = self.shared.clone();
        Box::new(move |room, peer| shared.lock().get(room).is_some_and(|l| l.online().contains(peer)))
    }


    /// Publishes a manifest (the caller signed it with the publisher key).
    pub(crate) async fn publish_release(&self, secret: &RoomSecret, manifest: SignedManifest) -> Result<()> {
        self.publish_event(secret, Body::Release { manifest }).await.map(|_| ())
    }

    /// Test hook: broadcasts a `Release` event with any manifest and Lamport time, without
    /// checking it locally (forgeries, relays of old manifests).
    pub(crate) async fn debug_broadcast_release(&self, secret: &RoomSecret, manifest: SignedManifest, lamport: u64) {
        let ev = Unsigned {
            room: *secret.topic_id().as_bytes(),
            author: *self.shared.me.as_bytes(),
            lamport,
            wall_time: now_secs(),
            body: Body::Release { manifest },
        };
        let signed = SignedEvent::create(&self.shared.key, &ev);
        let sender = self.shared.lock().get(&secret.0).and_then(|l| l.sender.clone());
        if let Some(sender) = sender {
            let _ = sender.broadcast(seal_msg(secret, &RoomMsg::Event(signed))).await;
        }
    }

    /// Test hook: broadcasts a `Document` event with any header, unchecked locally.
    pub(crate) async fn debug_broadcast_doc(&self, secret: &RoomSecret, kind: String, doc: SignedDoc, lamport: u64) {
        let ev = Unsigned {
            room: *secret.topic_id().as_bytes(),
            author: *self.shared.me.as_bytes(),
            lamport,
            wall_time: now_secs(),
            body: Body::Document { kind, doc },
        };
        let signed = SignedEvent::create(&self.shared.key, &ev);
        let sender = self.shared.lock().get(&secret.0).and_then(|l| l.sender.clone());
        if let Some(sender) = sender {
            let _ = sender.broadcast(seal_msg(secret, &RoomMsg::Event(signed))).await;
        }
    }

    /// Number of `Document` events in the channel log (tests: one per kind).
    pub(crate) fn debug_doc_events(&self, secret: &RoomSecret) -> usize {
        let mut n = 0;
        let mut after = None;
        loop {
            let page = self
                .shared
                .db
                .room_events_after::<SignedEvent>(&secret.0, after, 1000)
                .unwrap_or_default();
            if page.is_empty() {
                break;
            }
            for (key, signed) in &page {
                after = Some(*key);
                if let Ok(ev) = postcard::from_bytes::<Unsigned>(&signed.payload)
                    && matches!(ev.body, Body::Document { .. })
                {
                    n += 1;
                }
            }
        }
        n
    }

    /// Test hook: stops sending `Announce` (a member that behaves like a 002 node).
    pub(crate) fn debug_mute_announce(&self, secret: &RoomSecret) {
        if let Some(ch) = self.shared.lock().get_mut(&secret.0).and_then(|l| l.channel.as_mut()) {
            ch.muted = true;
        }
    }

    /// Leaves the topic of a channel; its log stays in the database.
    pub(crate) fn close_channel(&self, secret: &RoomSecret) {
        let live = self.shared.lock().remove(&secret.0);
        if let Some(mut l) = live
            && let Some(t) = l.task.take()
        {
            t.abort();
        }
    }

    pub(crate) async fn shutdown(&self) {
        let lives: Vec<Live> = self.shared.lock().drain().map(|(_, l)| l).collect();
        for mut l in lives {
            if let Some(t) = l.task.take() {
                t.abort();
            }
        }
    }
}

impl crate::Node {
    fn room_secret(id: &str) -> Result<RoomSecret> {
        RoomSecret::from_hex(id).map_err(|_| CoreError::RoomNotFound)
    }

    fn joined(&self, id: &str) -> Result<RoomSecret> {
        if let Some(friend) = id.strip_prefix(DM_PREFIX) {
            let friend: EndpointId = friend.parse().map_err(|_| CoreError::RoomNotFound)?;
            return self.inner.rooms.dm_of(&friend).ok_or(CoreError::RoomNotFound);
        }
        let secret = Self::room_secret(id)?;
        if self.inner.rooms.shared.lock().contains_key(&secret.0) {
            Ok(secret)
        } else {
            Err(CoreError::RoomNotFound)
        }
    }

    pub async fn room_create(&self, name: &str, member_limit: Option<u8>) -> Result<RoomInfo> {
        self.inner.rooms.create(name, member_limit).await
    }

    pub async fn room_join(&self, id_text: &str) -> Result<RoomInfo> {
        if crate::friend::code::classify(id_text) == crate::friend::code::Kind::Friend {
            return Err(CoreError::FriendCodeInRoomField);
        }
        self.inner.rooms.join(id_text, &[]).await
    }

    /// Test hook: joins with known member addresses instead of the rendezvous.
    #[doc(hidden)]
    pub async fn room_join_via(&self, id_text: &str, members: &[iroh::EndpointAddr]) -> Result<RoomInfo> {
        for m in members {
            self.inner.lookup.add_endpoint_info(m.clone());
        }
        let ids: Vec<EndpointId> = members.iter().map(|m| m.id).collect();
        self.inner.rooms.join(id_text, &ids).await
    }

    pub fn room_list(&self) -> Result<Vec<RoomInfo>> {
        self.inner.rooms.list()
    }

    pub async fn room_leave(&self, id: &str) -> Result<()> {
        if id.starts_with(DM_PREFIX) {
            return Err(CoreError::Internal("a direct chat is removed with friend_remove".into()));
        }
        let secret = Self::room_secret(id)?;
        self.inner.rooms.leave(&secret).await
    }

    pub fn room_messages(&self, id: &str, before: Option<&str>, limit: usize) -> Result<Vec<Value>> {
        let secret = self.joined(id)?;
        self.inner.rooms.messages(&secret, before, limit)
    }

    pub async fn room_send(&self, id: &str, text: &str) -> Result<Value> {
        let secret = self.joined(id)?;
        self.inner.rooms.send(&secret, text).await
    }

    /// Creates a share (or reuses the existing one) and announces it in the room.
    pub async fn room_share_file(&self, id: &str, path: impl AsRef<std::path::Path>) -> Result<Value> {
        let secret = self.joined(id)?;
        let share = self.create_share(path).await?;
        let invite = self.share_invite_text(&crate::id_to_hex(&share.id)).await?;
        self.inner
            .rooms
            .share_file(&secret, share.id, share.name, share.total_size, share.file_count, invite)
            .await
    }

    /// Starts the download of a room file. Online members are added as swarm bootstrap,
    /// so the file comes from whoever of them has it even if the author is offline.
    pub async fn room_download_file(
        &self,
        id: &str,
        root_hash: &str,
        target_dir: Option<std::path::PathBuf>,
    ) -> Result<crate::store::DownloadRecord> {
        let secret = self.joined(id)?;
        let root = crate::id_from_hex(root_hash)?;
        let file = self
            .inner
            .rooms
            .file(&secret, &root)
            .ok_or_else(|| CoreError::NotFound("room file".into()))?;
        let invite = crate::invite::InviteV1::decode(&file.invite)?;
        let mut bootstrap: Vec<EndpointId> = invite.providers.iter().map(|p| p.id).collect();
        bootstrap.extend(self.inner.rooms.online_peers(&secret));
        self.inner.swarm.join(root, file.author, bootstrap).await;
        self.start_download(&file.invite, target_dir, None).await
    }

    pub async fn room_remove_file(&self, id: &str, root_hash: &str) -> Result<Value> {
        let secret = self.joined(id)?;
        let root = crate::id_from_hex(root_hash)?;
        self.inner.rooms.remove_file(&secret, root).await
    }

    pub async fn room_files(&self, id: &str) -> Result<Vec<RoomFile>> {
        let secret = self.joined(id)?;
        let me = self.inner.rooms.me();
        let mut out = Vec::new();
        for ((root, f), nick) in self.inner.rooms.files(&secret) {
            let has_download = self.inner.db(move |db| db.get_download(&root)).await?.is_some();
            out.push(RoomFile {
                root_hash: crate::id_to_hex(&root),
                name: f.name,
                size: f.size,
                file_count: f.file_count,
                author: f.author.to_string(),
                author_nickname: if f.author == me { Some(self.inner.nickname()) } else { nick },
                wall_time: f.wall_time,
                mine: f.author == me,
                download_id: has_download.then(|| crate::id_to_hex(&root)),
            });
        }
        Ok(out)
    }

    pub fn room_presence(&self, id: &str) -> Result<Vec<OnlinePeer>> {
        let secret = self.joined(id)?;
        Ok(self.inner.rooms.presence(&secret))
    }

    pub fn room_mark_read(&self, id: &str) -> Result<()> {
        let secret = self.joined(id)?;
        self.inner.rooms.mark_read(&secret)
    }
}

fn seal_msg(secret: &RoomSecret, msg: &RoomMsg) -> Bytes {
    let plain = postcard::to_stdvec(msg).unwrap_or_default();
    Bytes::from(crypto::seal(&secret.room_key(), &plain))
}

fn open_msg(secret: &RoomSecret, data: &[u8]) -> Option<RoomMsg> {
    let plain = crypto::open(&secret.room_key(), data)?;
    postcard::from_bytes(&plain).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_roundtrip() {
        let key = EventKey {
            lamport: 42,
            id: [7; 32],
        };
        assert_eq!(parse_cursor(&cursor(&key)).unwrap(), key);
        assert!(parse_cursor("nope").is_err());
    }

    #[test]
    fn room_rules() {
        let creator = SecretKey::from_bytes(&[1; 32]);
        let other = SecretKey::from_bytes(&[2; 32]);
        let secret = RoomSecret([3; 16]);
        let rec = RoomRecord {
            id: secret.0,
            name: "r".into(),
            member_limit: 20,
            created_by: None,
            joined_at: 0,
            last_read: None,
        };
        let mut live = Live::new(secret, &rec);
        let topic = live.topic;
        let mk = |k: &SecretKey, lamport: u64, body: Body| {
            SignedEvent::create(
                k,
                &Unsigned {
                    room: topic,
                    author: *k.public().as_bytes(),
                    lamport,
                    wall_time: lamport,
                    body,
                },
            )
            .verify(&topic)
            .unwrap()
        };
        let meta = mk(&creator, 1, Body::Meta { name: "Room".into(), member_limit: 5 });
        assert!(live.admits(&meta));
        live.apply(&meta);
        assert_eq!(live.created_by, Some(creator.public()));
        let hijack = mk(&other, 2, Body::Meta { name: "Mine".into(), member_limit: 50 });
        assert!(!live.admits(&hijack), "only the creator changes Meta");

        let file = mk(
            &creator,
            3,
            Body::FileShared {
                root_hash: [9; 32],
                name: "f".into(),
                size: 1,
                file_count: 1,
                invite: "qbl1x".into(),
            },
        );
        live.apply(&file);
        let foreign_remove = mk(&other, 4, Body::FileRemoved { root_hash: [9; 32] });
        assert!(!live.admits(&foreign_remove));
        let own_remove = mk(&creator, 5, Body::FileRemoved { root_hash: [9; 32] });
        assert!(live.admits(&own_remove));
        live.apply(&own_remove);
        assert!(live.files.is_empty());
        assert_eq!(live.lamport, 5);
    }

    fn dm_live() -> (Live, SecretKey, SecretKey, SecretKey) {
        let me = SecretKey::from_bytes(&[1; 32]);
        let friend = SecretKey::from_bytes(&[2; 32]);
        let stranger = SecretKey::from_bytes(&[3; 32]);
        let secret = RoomSecret([5; 16]);
        let rec = RoomRecord { id: secret.0, name: String::new(), member_limit: 2, created_by: None, joined_at: 0, last_read: None };
        let mut live = Live::new(secret, &rec);
        live.dm = Some(DmLive::new(me.public(), friend.public(), None));
        (live, me, friend, stranger)
    }

    #[test]
    fn dm_rules() {
        let (mut live, me, friend, stranger) = dm_live();
        let topic = live.topic;
        let chat = |k: &SecretKey, l| event(topic, k, l, Body::Chat { text: "hi".into() });
        assert!(live.admits(&chat(&me, 1)));
        assert!(live.admits(&chat(&friend, 2)));
        assert!(!live.admits(&chat(&stranger, 3)), "a third author is rejected");
        assert!(live.admits(&event(topic, &friend, 4, Body::Join { nickname: "f".into() })));
        assert!(!live.admits(&event(topic, &me, 5, Body::Meta { name: "x".into(), member_limit: 2 })));
        assert!(!live.admits(&event(topic, &friend, 6, Body::Leave)));
        let file = event(
            topic,
            &friend,
            7,
            Body::FileShared { root_hash: [9; 32], name: "f".into(), size: 1, file_count: 1, invite: "qbl1x".into() },
        );
        assert!(live.admits(&file));
        live.apply(&file);
        assert!(!live.admits(&event(topic, &me, 8, Body::FileRemoved { root_hash: [9; 32] })));
        assert!(live.admits(&event(topic, &friend, 9, Body::FileRemoved { root_hash: [9; 32] })));
    }

    #[test]
    fn dm_sync_serves_only_the_friend() {
        let (mut live, me, friend, stranger) = dm_live();
        assert!(live.admits_client(&friend.public()));
        assert!(!live.admits_client(&stranger.public()), "a third node gets nothing");
        assert!(!live.admits_client(&me.public()));
        // Even a stranger seen in the room (nickname known) is not served.
        live.nicknames.insert(stranger.public(), "s".into());
        assert!(!live.admits_client(&stranger.public()));
    }

    #[test]
    fn dm_catch_up_uses_the_watermark() {
        let (mut live, me, _, _) = dm_live();
        live.apply(&event(live.topic, &me, 5000, Body::Chat { text: "x".into() }));
        assert_eq!(live.catch_up_after(), None, "no watermark: the whole log");
        let mark = EventKey { lamport: 17, id: [4; 32] };
        live.dm.as_mut().unwrap().synced = Some(mark);
        assert_eq!(live.catch_up_after(), Some(mark));
    }

    /// The enum of a 003 node: it skips `RoomMsg::Dm` and still reads its own messages.
    #[test]
    fn v003_decoder_skips_dm() {
        #[derive(Debug, Serialize, Deserialize)]
        enum RoomMsg003 {
            Event(SignedEvent),
            Presence { endpoint_id: [u8; 32], nickname: String },
            Announce(AnnounceV1),
        }
        let (presence, event) = v002_messages();
        for msg in [presence, event] {
            let bytes = postcard::to_stdvec(&msg).unwrap();
            assert!(postcard::from_bytes::<RoomMsg003>(&bytes).is_ok());
        }
        for dm in [
            DmMsg::Nudge,
            DmMsg::Ack { ids: vec![[1; 32]], through: Some(EventKey { lamport: 1, id: [2; 32] }) },
        ] {
            let bytes = postcard::to_stdvec(&RoomMsg::Dm(dm.clone())).unwrap();
            assert!(postcard::from_bytes::<RoomMsg003>(&bytes).is_err(), "003 skips Dm");
            assert!(matches!(postcard::from_bytes::<RoomMsg>(&bytes).unwrap(), RoomMsg::Dm(d) if d == dm));
        }
    }

    fn channel_live(publisher: PublisherPub) -> (Live, mpsc::UnboundedReceiver<ChannelIn>) {
        let secret = RoomSecret([4; 16]).channel_room();
        let rec = RoomRecord {
            id: secret.0,
            name: "channel".into(),
            member_limit: MAX_MEMBERS,
            created_by: None,
            joined_at: 0,
            last_read: None,
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let mut live = Live::new(secret, &rec);
        live.channel = Some(ChannelLive::new(publisher, tx));
        (live, rx)
    }

    fn event(topic: [u8; 32], k: &SecretKey, lamport: u64, body: Body) -> RoomEvent {
        SignedEvent::create(
            k,
            &Unsigned {
                room: topic,
                author: *k.public().as_bytes(),
                lamport,
                wall_time: 1,
                body,
            },
        )
        .verify(&topic)
        .unwrap()
    }

    fn manifest(topic: [u8; 32], key: &PublisherSecret) -> SignedManifest {
        use crate::channel::manifest::ManifestV1;
        SignedManifest::sign(
            key,
            &ManifestV1 {
                channel: topic,
                version: "1.0.0".into(),
                build_id: String::new(),
                file_name: "a.zip".into(),
                size: 1,
                blake3: [0; 32],
                collection_root: [0; 32],
                notes: String::new(),
                published_at: 0,
            },
        )
    }

    /// Messages as a 002 node (38fda90) encodes them, before `seal` (research R10).
    fn v002_messages() -> (RoomMsg, RoomMsg) {
        let presence = RoomMsg::Presence { endpoint_id: [7; 32], nickname: "seed".into() };
        let author = SecretKey::from_bytes(&[1; 32]);
        let publisher = PublisherSecret::from_hex(&"02".repeat(32)).unwrap();
        let topic = [3; 32];
        let ev = Unsigned {
            room: topic,
            author: *author.public().as_bytes(),
            lamport: 5,
            wall_time: 1_700_000_000,
            body: Body::Release { manifest: manifest(topic, &publisher) },
        };
        (presence, RoomMsg::Event(SignedEvent::create(&author, &ev)))
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v002").join(name)
    }

    /// The bytes of `Presence` and `Event(Release)` stay those of 002, in both directions.
    /// `QBL_WRITE_FIXTURES=1` rewrites the files (only on the 002 layout).
    #[test]
    fn fixtures_v002_roundtrip() {
        let (presence, event) = v002_messages();
        let secret = RoomSecret([3; 16]);
        let publisher = PublisherSecret::from_hex(&"02".repeat(32)).unwrap().public();
        for (name, msg) in [("presence.bin", presence), ("release_event.bin", event)] {
            let bytes = postcard::to_stdvec(&msg).unwrap();
            let path = fixture(name);
            if std::env::var_os("QBL_WRITE_FIXTURES").is_some() {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, &bytes).unwrap();
            }
            let stored = std::fs::read(&path).expect("fixture of 002");
            assert_eq!(bytes, stored, "{name}: encoding changed");
            let decoded: RoomMsg = postcard::from_bytes(&stored).unwrap();
            assert_eq!(postcard::to_stdvec(&decoded).unwrap(), stored, "{name}: roundtrip");
            if let RoomMsg::Event(signed) = &decoded {
                let ev = signed.verify(&[3; 32]).expect("002 release event verifies");
                let Body::Release { manifest } = ev.ev.body else {
                    panic!("expected Release");
                };
                assert!(manifest.verify(&[3; 32], &publisher).is_ok());
            }
            let sealed = seal_msg(&secret, &decoded);
            assert!(open_msg(&secret, &sealed).is_some(), "{name}: seal/open roundtrip");
        }
    }

    /// The enums of a 002 node (38fda90), to check what it makes of 003 messages.
    mod v002 {
        use serde::{Deserialize, Serialize};
        #[derive(Debug, Serialize, Deserialize)]
        pub enum RoomMsg {
            Event(crate::room::event::SignedEvent),
            Presence { endpoint_id: [u8; 32], nickname: String },
        }
        #[derive(Debug, Serialize, Deserialize)]
        pub enum Body {
            Chat { text: String },
            FileShared { root_hash: [u8; 32], name: String, size: u64, file_count: u32, invite: String },
            FileRemoved { root_hash: [u8; 32] },
            Meta { name: String, member_limit: u8 },
            Join { nickname: String },
            Leave,
            Release { manifest: crate::channel::manifest::SignedManifest },
        }
        #[derive(Debug, Serialize, Deserialize)]
        pub struct Unsigned {
            pub room: [u8; 32],
            pub author: [u8; 32],
            pub lamport: u64,
            pub wall_time: u64,
            pub body: Body,
        }
    }

    /// A 002 node skips `Announce` and cannot read the body of a `Document` event (so it
    /// drops it), while it still reads `Presence` and `Release` of a 003 node.
    #[test]
    fn v002_decoder_skips_003_messages() {
        use crate::channel::announce::{AnnounceV1, DocRef, HaveSet};
        let announce = RoomMsg::Announce(AnnounceV1 {
            endpoint_id: [1; 32],
            mirror: true,
            docs: vec![DocRef { kind: "catalog".into(), seq: 1, body: [2; 32], content: [3; 32] }],
            have: HaveSet::Prefixes(vec![[4; 8]]),
        });
        let bytes = postcard::to_stdvec(&announce).unwrap();
        assert!(postcard::from_bytes::<v002::RoomMsg>(&bytes).is_err());

        let author = SecretKey::from_bytes(&[1; 32]);
        let key = PublisherSecret::generate();
        let topic = [3; 32];
        let doc = crate::channel::doc::SignedDoc::sign(
            &key,
            &crate::channel::doc::DocV1 { channel: topic, kind: "catalog".into(), seq: 1, size: 2, blake3: [0; 32] },
        );
        let ev = Unsigned {
            room: topic,
            author: *author.public().as_bytes(),
            lamport: 9,
            wall_time: 1,
            body: Body::Document { kind: "catalog".into(), doc },
        };
        let msg = RoomMsg::Event(SignedEvent::create(&author, &ev));
        let bytes = postcard::to_stdvec(&msg).unwrap();
        let Ok(v002::RoomMsg::Event(signed)) = postcard::from_bytes::<v002::RoomMsg>(&bytes) else {
            panic!("the event envelope is the same");
        };
        assert!(postcard::from_bytes::<v002::Unsigned>(&signed.payload).is_err(), "002 drops the body");

        let (presence, release) = v002_messages();
        for m in [presence, release] {
            let bytes = postcard::to_stdvec(&m).unwrap();
            assert!(postcard::from_bytes::<v002::RoomMsg>(&bytes).is_ok());
        }
    }

    /// A `qbl/room-sync/1` page containing a 002 `Release` and a 003 `Document` (with an
    /// older header deleted) lets a 002 decoder skip the document and still read the release.
    #[test]
    fn v002_sync_batch_with_003_document_still_delivers_release() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(dir.path()).unwrap();
        let publisher = PublisherSecret::from_hex(&"02".repeat(32)).unwrap();
        let (mut live, _rx) = channel_live(publisher.public());
        let secret = live.secret;
        // Use the channel topic captured in `release_event.bin` so the manifest verifies verbatim.
        live.topic = [3; 32];
        let topic = live.topic;
        let relay = SecretKey::from_bytes(&[1; 32]);

        let raw_release = std::fs::read(fixture("release_event.bin")).unwrap();
        let RoomMsg::Event(v002_ev) = postcard::from_bytes(&raw_release).unwrap() else {
            panic!("expected Event");
        };
        let v002_body = v002_ev.verify(&[3; 32]).unwrap().ev.body;
        let rel_ev = event(topic, &relay, 1, v002_body);
        assert!(live.admits(&rel_ev));
        live.apply(&rel_ev);
        db.append_room_event(&secret.0, EventKey { lamport: rel_ev.ev.lamport, id: rel_ev.id }, &rel_ev.signed).unwrap();

        let mk_doc = |seq: u64, lamport: u64| {
            let doc = crate::channel::doc::SignedDoc::sign(
                &publisher,
                &crate::channel::doc::DocV1 { channel: topic, kind: "catalog".into(), seq, size: 2, blake3: [0; 32] },
            );
            event(topic, &relay, lamport, Body::Document { kind: "catalog".into(), doc })
        };
        for ev in [mk_doc(1, 2), mk_doc(2, 3)] {
            assert!(live.admits(&ev));
            let replaced = live.channel.as_ref().unwrap().doc_best.get("catalog").map(|(_, k)| *k);
            let key = EventKey { lamport: ev.ev.lamport, id: ev.id };
            db.append_room_event(&secret.0, key, &ev.signed).unwrap();
            live.apply(&ev);
            if let Some(old) = replaced {
                db.delete_room_event(&secret.0, &old).unwrap();
            }
        }

        let batch: Vec<(EventKey, SignedEvent)> = db.room_events_after(&secret.0, None, 1000).unwrap();
        assert_eq!(batch.len(), 2, "one release and one document header remain");
        let mut releases = 0;
        let mut skipped_docs = 0;
        for (_, signed) in &batch {
            match postcard::from_bytes::<v002::Unsigned>(&signed.payload) {
                Ok(u) => {
                    if let v002::Body::Release { manifest } = u.body {
                        assert!(manifest.verify(&topic, &publisher.public()).is_ok());
                        releases += 1;
                    }
                }
                Err(_) => skipped_docs += 1,
            }
        }
        assert_eq!((releases, skipped_docs), (1, 1));
    }

    /// Equal seq: the same header wins whatever the order of arrival (spec FR-004).
    #[test]
    fn channel_doc_tie_break_is_order_independent() {
        use crate::channel::doc::{DocV1, SignedDoc};
        let publisher = PublisherSecret::generate();
        let relay = SecretKey::from_bytes(&[5; 32]);
        let mk = |topic: [u8; 32], content: &[u8], lamport: u64| {
            let d = DocV1 { channel: topic, kind: "marks".into(), seq: 3, size: content.len() as u64, blake3: *blake3::hash(content).as_bytes() };
            let doc = SignedDoc::sign(&publisher, &d);
            (doc.clone(), event(topic, &relay, lamport, Body::Document { kind: "marks".into(), doc }))
        };
        let mut winners = Vec::new();
        for order in [[b"aa".as_slice(), b"bb".as_slice()], [b"bb".as_slice(), b"aa".as_slice()]] {
            let (mut live, _rx) = channel_live(publisher.public());
            let topic = live.topic;
            for (i, content) in order.iter().enumerate() {
                let (_, ev) = mk(topic, content, i as u64 + 1);
                if live.admits(&ev) {
                    live.apply(&ev);
                }
            }
            let (_, dup) = mk(topic, order[0], 9);
            let best = live.channel.as_ref().unwrap().doc_best.get("marks").unwrap().0;
            winners.push(best);
            // A relay of either one again is not admitted.
            assert!(!live.admits(&dup) || best.1 != mk(topic, order[0], 9).0.body());
        }
        assert_eq!(winners[0], winners[1]);
    }

    #[test]
    fn channel_accepts_only_releases_of_the_publisher() {
        use crate::channel::manifest::PublisherSecret;
        let publisher = PublisherSecret::generate();
        let (live, _rx) = channel_live(publisher.public());
        let topic = live.topic;
        let relay = SecretKey::from_bytes(&[5; 32]);
        let good = event(topic, &relay, 1, Body::Release { manifest: manifest(topic, &publisher) });
        assert!(live.admits(&good), "any node may relay a valid manifest");
        let forged = event(
            topic,
            &relay,
            2,
            Body::Release { manifest: manifest(topic, &PublisherSecret::generate()) },
        );
        assert!(!live.admits(&forged));
        let foreign_channel = event(topic, &relay, 3, Body::Release { manifest: manifest([8; 32], &publisher) });
        assert!(!live.admits(&foreign_channel));
        for body in [
            Body::Chat { text: "hi".into() },
            Body::Meta { name: "x".into(), member_limit: 5 },
            Body::Join { nickname: "n".into() },
            Body::FileShared {
                root_hash: [1; 32],
                name: "f".into(),
                size: 1,
                file_count: 1,
                invite: "qbl1x".into(),
            },
            Body::Leave,
        ] {
            assert!(!live.admits(&event(topic, &relay, 4, body)));
        }
    }

    #[test]
    fn rooms_reject_releases() {
        use crate::channel::manifest::PublisherSecret;
        let secret = RoomSecret([3; 16]);
        let rec = RoomRecord {
            id: secret.0,
            name: "r".into(),
            member_limit: 20,
            created_by: None,
            joined_at: 0,
            last_read: None,
        };
        let live = Live::new(secret, &rec);
        let topic = live.topic;
        let k = SecretKey::from_bytes(&[1; 32]);
        let ev = event(topic, &k, 1, Body::Release { manifest: manifest(topic, &PublisherSecret::generate()) });
        assert!(!live.admits(&ev));
        let key = PublisherSecret::generate();
        let doc = crate::channel::doc::SignedDoc::sign(
            &key,
            &crate::channel::doc::DocV1 { channel: topic, kind: "catalog".into(), seq: 1, size: 0, blake3: [0; 32] },
        );
        let ev = event(topic, &k, 2, Body::Document { kind: "catalog".into(), doc });
        assert!(!live.admits(&ev), "a room never accepts channel documents");
    }

    #[test]
    fn channel_catch_up_always_pulls_everything() {
        use crate::channel::manifest::PublisherSecret;
        let (mut live, _rx) = channel_live(PublisherSecret::generate().public());
        live.lamport = u64::MAX / 2;
        assert_eq!(live.catch_up_after(), None);
        live.channel = None;
        assert!(live.catch_up_after().is_some(), "rooms keep the window");
    }

    #[test]
    fn apply_does_not_rollback_doc_best() {
        use crate::channel::doc::{DocV1, SignedDoc};
        let publisher = PublisherSecret::generate();
        let relay = SecretKey::from_bytes(&[7; 32]);
        let (mut live, _rx) = channel_live(publisher.public());
        let topic = live.topic;
        let mk = |seq: u64, lamport: u64| {
            let doc = SignedDoc::sign(
                &publisher,
                &DocV1 { channel: topic, kind: "catalog".into(), seq, size: 1, blake3: [seq as u8; 32] },
            );
            event(topic, &relay, lamport, Body::Document { kind: "catalog".into(), doc })
        };
        let ev3 = mk(3, 1);
        let ev2 = mk(2, 2);
        assert!(live.admits(&ev3));
        live.apply(&ev3);
        let best_before = live.channel.as_ref().unwrap().doc_best.get("catalog").copied().unwrap();
        assert!(!live.admits(&ev2));
        live.apply(&ev2);
        assert_eq!(live.channel.as_ref().unwrap().doc_best.get("catalog").copied().unwrap(), best_before);
    }

    #[tokio::test]
    async fn on_announce_rejects_invalid_and_caps_entries() {
        use crate::channel::announce::{AnnounceV1, DocRef, HaveSet};
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Store::open(dir.path()).unwrap());
        let me_key = SecretKey::from_bytes(&[0; 32]);
        let endpoint = Endpoint::builder(iroh::endpoint::presets::Minimal)
            .secret_key(me_key.clone())
            .relay_mode(iroh::RelayMode::Disabled)
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
            .unwrap()
            .bind()
            .await
            .unwrap();
        let gossip = Gossip::builder().spawn(endpoint.clone());
        let rooms = Rooms::new(
            me_key,
            gossip,
            endpoint.clone(),
            db,
            EventBus::new(),
            "me".into(),
            None,
        );
        let publisher = PublisherSecret::generate();
        let (live, _rx) = channel_live(publisher.public());
        let secret = live.secret;
        rooms.shared.lock().insert(secret.0, live);

        // Invalid announce (k == 0 Bloom, bad doc kind) is ignored.
        let id1 = SecretKey::from_bytes(&[1; 32]).public();
        rooms.on_announce(
            &secret,
            AnnounceV1 {
                endpoint_id: *id1.as_bytes(),
                mirror: false,
                docs: Vec::new(),
                have: HaveSet::Bloom { k: 0, bits: vec![0] },
            },
        );
        rooms.on_announce(
            &secret,
            AnnounceV1 {
                endpoint_id: *id1.as_bytes(),
                mirror: false,
                docs: vec![DocRef { kind: "BAD".into(), seq: 1, body: [0; 32], content: [0; 32] }],
                have: HaveSet::Prefixes(Vec::new()),
            },
        );
        assert!(rooms.channel_announces(&secret).is_empty());

        // Fill up to MAX_ANNOUNCES, then ensure an extra ID does not evict existing members.
        let mut first_id = None;
        for i in 1..=(MAX_ANNOUNCES as u8) {
            let pid = SecretKey::from_bytes(&[i; 32]).public();
            if first_id.is_none() {
                first_id = Some(pid);
            }
            rooms.on_announce(
                &secret,
                AnnounceV1 {
                    endpoint_id: *pid.as_bytes(),
                    mirror: false,
                    docs: Vec::new(),
                    have: HaveSet::Prefixes(vec![[i; 8]]),
                },
            );
        }
        assert_eq!(rooms.channel_announces(&secret).len(), MAX_ANNOUNCES);
        let extra = SecretKey::from_bytes(&[200; 32]).public();
        rooms.on_announce(
            &secret,
            AnnounceV1 {
                endpoint_id: *extra.as_bytes(),
                mirror: false,
                docs: Vec::new(),
                have: HaveSet::Prefixes(vec![[200; 8]]),
            },
        );
        let list = rooms.channel_announces(&secret);
        assert_eq!(list.len(), MAX_ANNOUNCES);
        assert!(list.iter().any(|(id, _, _)| Some(*id) == first_id));
        assert!(!list.iter().any(|(id, _, _)| *id == extra));
        endpoint.close().await;
    }
}
