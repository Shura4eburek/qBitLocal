//! Persistent state in `state.redb`. Values are postcard-encoded.
//!
//! postcard is not self-describing: adding or reordering record fields (or adding
//! enum variants anywhere but at the end) breaks decoding of stored values.

use std::fmt::Display;
use std::fs;
use std::ops::Bound;
use std::path::{Path, PathBuf};

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{CoreError, Result};

const FILE_NAME: &str = "state.redb";
const EVENT_KEY_LEN: usize = 16 + 8 + 32;

/// Table with a fixed-size byte key and a postcard value.
type Table<const N: usize> = TableDefinition<'static, [u8; N], &'static [u8]>;

const SHARES: Table<32> = TableDefinition::new("shares");
const DOWNLOADS: Table<32> = TableDefinition::new("downloads");
const ROOMS: Table<16> = TableDefinition::new("rooms");
const ROOM_PEERS: Table<16> = TableDefinition::new("room_peers");
/// Key: room_id ‖ lamport (big-endian) ‖ event_id, so byte order is (room, lamport, id).
const ROOM_EVENTS: Table<EVENT_KEY_LEN> = TableDefinition::new("room_events");
/// Update channels by channel ID (specs/002-update-channel, data-model ChannelRecord).
const CHANNELS: Table<16> = TableDefinition::new("channels");
/// Documents per channel and kind: channel_id ‖ blake3(kind) → [`DocState`]
/// (specs/003-channel-docs-blobs research R8). New tables only: 002 records stay as they are.
const CHANNEL_DOCS: Table<48> = TableDefinition::new("channel_docs");
/// Hash cache of provided files: channel_id ‖ blake3(path) → [`BlobFileRecord`].
const CHANNEL_BLOBS: Table<48> = TableDefinition::new("channel_blobs");
/// Publisher: last published seq per channel and kind (channel_id ‖ blake3(kind) → u64).
const CHANNEL_PUB_DOCS: Table<48> = TableDefinition::new("channel_pub_docs");
/// Friends by EndpointId (specs/004-friends-direct-messages, data-model FriendRecord).
const FRIENDS: Table<32> = TableDefinition::new("friends");
/// Direct chats by their derived room secret → [`DmRecord`]. Their events live in
/// `room_events`; `rooms` never holds a direct chat.
const DM_ROOMS: Table<16> = TableDefinition::new("dm_rooms");
/// Own direct-chat events not yet acknowledged by the friend: secret ‖ lamport ‖ id → ().
const DM_PENDING: Table<EVENT_KEY_LEN> = TableDefinition::new("dm_pending");
/// Friend codes created here, by token → [`FriendCodeRecord`].
const FRIEND_CODES: Table<16> = TableDefinition::new("friend_codes");
/// Entered friend codes waiting for their creator, by creator EndpointId → [`FriendRedeem`].
const FRIEND_REDEEMS: Table<32> = TableDefinition::new("friend_redeems");

/// A friend (data-model.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRecord {
    pub endpoint_id: [u8; 32],
    /// Last known nickname, ≤ 64 chars.
    pub nickname: String,
    /// Local name, ≤ 64 chars.
    pub alias: Option<String>,
    /// Unix seconds.
    pub added_at: u64,
    /// The friend removed us: sending is refused.
    pub removed_by_peer: bool,
}

/// A direct chat (data-model.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmRecord {
    pub friend: [u8; 32],
    /// Unix seconds.
    pub joined_at: u64,
    /// Watermark: highest key of the last complete pull from the friend.
    pub synced: Option<EventKey>,
    /// Unread `Chat`/`FileShared` events of the friend.
    pub unread: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodeState {
    Active,
    Redeemed { by: [u8; 32], at: u64 },
    Revoked,
}

/// A friend code created on this node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendCodeRecord {
    pub token: [u8; 16],
    /// Unix seconds.
    pub created_at: u64,
    /// Unix seconds; `created_at` + 7 days.
    pub expires_at: u64,
    pub state: CodeState,
}

/// An entered friend code whose creator has not answered yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRedeem {
    /// The `qblf1…` text.
    pub code: String,
    /// Unix seconds.
    pub added_at: u64,
    pub last_error: Option<String>,
}

/// Result of [`Store::redeem_code`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedeemOutcome {
    /// Redeemed now, or earlier by the same node (a lost reply must not burn the code).
    Accepted,
    Used,
    Expired,
    Revoked,
    Unknown,
}

/// Document state of one kind in a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocState {
    pub kind: String,
    /// Content downloaded and checked: what `Channel::document` returns.
    pub current: Option<crate::channel::doc::SignedDoc>,
    /// Header accepted, content still to fetch.
    pub pending: Option<crate::channel::doc::SignedDoc>,
}

/// A hashed file of a provided directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobFileRecord {
    pub path: String,
    pub size: u64,
    /// Modification time, nanoseconds since the Unix epoch.
    pub mtime: u64,
    pub hash: [u8; 32],
}

fn sub_key(channel: &[u8; 16], name: &[u8]) -> [u8; 48] {
    let mut key = [0; 48];
    key[..16].copy_from_slice(channel);
    key[16..].copy_from_slice(blake3::hash(name).as_bytes());
    key
}

/// Role of this node in an update channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelRole {
    Client,
    Seed,
    Publisher,
}

/// An update channel this node has opened. Its events live in `room_events` under the
/// channel room secret (`RoomSecret::channel_room`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRecord {
    /// Channel ID (the secret shown to people, not the derived room secret).
    pub id: [u8; 16],
    pub publisher: [u8; 32],
    pub role: ChannelRole,
    /// Versions kept in the cache.
    pub keep: u8,
    /// Highest valid version seen: (semver text, manifest id). Never decreases.
    pub highest: Option<(String, [u8; 32])>,
    /// Publisher only: last version published from this node.
    pub last_published: Option<String>,
    /// Unix seconds.
    pub joined_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShareState {
    /// Import progress in percent.
    Preparing {
        progress: u8,
    },
    Active,
    Paused,
    Stopped,
    Error {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareRecord {
    /// Root hash of the HashSeq.
    pub id: [u8; 32],
    pub name: String,
    pub source_path: PathBuf,
    pub total_size: u64,
    pub file_count: u32,
    /// Unix seconds.
    pub created_at: u64,
    pub state: ShareState,
    pub uploaded_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadState {
    Queued,
    Connecting,
    Downloading,
    Paused,
    WaitingForPeers,
    Verifying,
    Exporting,
    Completed,
    Error { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadRecord {
    /// Root hash of the HashSeq.
    pub id: [u8; 32],
    /// Encoded invite text.
    pub invite: String,
    pub target_dir: PathBuf,
    /// Selected file indexes; `None` = all.
    pub selected: Option<Vec<u32>>,
    pub state: DownloadState,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub seeding: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRecord {
    /// Room secret.
    pub id: [u8; 16],
    pub name: String,
    pub member_limit: u8,
    /// EndpointId of the creator; unknown until the first `Meta` event arrives.
    pub created_by: Option<[u8; 32]>,
    /// Unix seconds.
    pub joined_at: u64,
    /// Last event read in the UI.
    pub last_read: Option<EventKey>,
}

/// Position of a room event in the log; ordered by (lamport, id).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EventKey {
    pub lamport: u64,
    pub id: [u8; 32],
}

impl EventKey {
    const MIN: Self = Self {
        lamport: 0,
        id: [0; 32],
    };
    const MAX: Self = Self {
        lamport: u64::MAX,
        id: [0xff; 32],
    };

    fn encode(&self, room: &[u8; 16]) -> [u8; EVENT_KEY_LEN] {
        let mut key = [0; EVENT_KEY_LEN];
        key[..16].copy_from_slice(room);
        key[16..24].copy_from_slice(&self.lamport.to_be_bytes());
        key[24..].copy_from_slice(&self.id);
        key
    }

    fn decode(key: &[u8; EVENT_KEY_LEN]) -> Self {
        let mut lamport = [0; 8];
        let mut id = [0; 32];
        lamport.copy_from_slice(&key[16..24]);
        id.copy_from_slice(&key[24..]);
        Self {
            lamport: u64::from_be_bytes(lamport),
            id,
        }
    }
}

pub struct Store {
    db: Database,
}

fn db_err(e: impl Display) -> CoreError {
    CoreError::Internal(format!("database: {e}"))
}

fn encode<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    postcard::to_stdvec(value).map_err(|e| CoreError::Internal(format!("encode: {e}")))
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    postcard::from_bytes(bytes).map_err(|e| CoreError::Internal(format!("decode: {e}")))
}

impl Store {
    /// Opens (or creates) `state.redb` in `data_dir`.
    pub fn open(data_dir: &Path) -> Result<Self> {
        fs::create_dir_all(data_dir)?;
        let db = Database::create(data_dir.join(FILE_NAME)).map_err(db_err)?;
        // Create the tables up front so that reads never hit a missing one.
        let tx = db.begin_write().map_err(db_err)?;
        for table in [SHARES, DOWNLOADS] {
            tx.open_table(table).map_err(db_err)?;
        }
        for table in [ROOMS, ROOM_PEERS] {
            tx.open_table(table).map_err(db_err)?;
        }
        tx.open_table(ROOM_EVENTS).map_err(db_err)?;
        tx.open_table(CHANNELS).map_err(db_err)?;
        for table in [CHANNEL_DOCS, CHANNEL_BLOBS, CHANNEL_PUB_DOCS] {
            tx.open_table(table).map_err(db_err)?;
        }
        for table in [FRIENDS, FRIEND_REDEEMS] {
            tx.open_table(table).map_err(db_err)?;
        }
        for table in [DM_ROOMS, FRIEND_CODES] {
            tx.open_table(table).map_err(db_err)?;
        }
        tx.open_table(DM_PENDING).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(Self { db })
    }

    pub fn put_share(&self, record: &ShareRecord) -> Result<()> {
        self.put(SHARES, record.id, record)
    }

    pub fn get_share(&self, id: &[u8; 32]) -> Result<Option<ShareRecord>> {
        self.get(SHARES, *id)
    }

    pub fn list_shares(&self) -> Result<Vec<ShareRecord>> {
        self.list(SHARES)
    }

    /// Returns whether the record existed.
    pub fn delete_share(&self, id: &[u8; 32]) -> Result<bool> {
        self.delete(SHARES, *id)
    }

    pub fn put_download(&self, record: &DownloadRecord) -> Result<()> {
        self.put(DOWNLOADS, record.id, record)
    }

    pub fn get_download(&self, id: &[u8; 32]) -> Result<Option<DownloadRecord>> {
        self.get(DOWNLOADS, *id)
    }

    pub fn list_downloads(&self) -> Result<Vec<DownloadRecord>> {
        self.list(DOWNLOADS)
    }

    /// Returns whether the record existed.
    pub fn delete_download(&self, id: &[u8; 32]) -> Result<bool> {
        self.delete(DOWNLOADS, *id)
    }

    pub fn put_room(&self, record: &RoomRecord) -> Result<()> {
        self.put(ROOMS, record.id, record)
    }

    pub fn get_room(&self, id: &[u8; 16]) -> Result<Option<RoomRecord>> {
        self.get(ROOMS, *id)
    }

    pub fn list_rooms(&self) -> Result<Vec<RoomRecord>> {
        self.list(ROOMS)
    }

    /// Removes the room together with its events and cached peers.
    pub fn delete_room(&self, id: &[u8; 16]) -> Result<bool> {
        let tx = self.db.begin_write().map_err(db_err)?;
        let existed;
        {
            let mut rooms = tx.open_table(ROOMS).map_err(db_err)?;
            existed = rooms.remove(*id).map_err(db_err)?.is_some();
            let mut peers = tx.open_table(ROOM_PEERS).map_err(db_err)?;
            peers.remove(*id).map_err(db_err)?;
            let mut events = tx.open_table(ROOM_EVENTS).map_err(db_err)?;
            let all = EventKey::MIN.encode(id)..=EventKey::MAX.encode(id);
            events.retain_in(all, |_, _| false).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(existed)
    }

    pub fn put_channel(&self, record: &ChannelRecord) -> Result<()> {
        self.put(CHANNELS, record.id, record)
    }

    pub fn get_channel(&self, id: &[u8; 16]) -> Result<Option<ChannelRecord>> {
        self.get(CHANNELS, *id)
    }

    pub fn list_channels(&self) -> Result<Vec<ChannelRecord>> {
        self.list(CHANNELS)
    }

    /// Returns whether the record existed. The log is removed with `delete_room` of the
    /// channel room secret.
    pub fn delete_channel(&self, id: &[u8; 16]) -> Result<bool> {
        self.delete(CHANNELS, *id)
    }

    /// Replaces the bootstrap cache of a room. Size limit and LRU order are the caller's job.
    pub fn put_room_peers(&self, room: &[u8; 16], peers: &[[u8; 32]]) -> Result<()> {
        self.put(ROOM_PEERS, *room, peers)
    }

    pub fn get_room_peers(&self, room: &[u8; 16]) -> Result<Vec<[u8; 32]>> {
        Ok(self.get(ROOM_PEERS, *room)?.unwrap_or_default())
    }

    /// Appends an event; returns `false` (keeping the old value) if the key is already stored.
    pub fn append_room_event<T: Serialize>(
        &self,
        room: &[u8; 16],
        key: EventKey,
        event: &T,
    ) -> Result<bool> {
        let bytes = encode(event)?;
        let key = key.encode(room);
        let tx = self.db.begin_write().map_err(db_err)?;
        let added;
        {
            let mut table = tx.open_table(ROOM_EVENTS).map_err(db_err)?;
            added = table.get(key).map_err(db_err)?.is_none();
            if added {
                table.insert(key, bytes.as_slice()).map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(added)
    }

    /// Removes one event of the log (a superseded channel document header).
    pub fn delete_room_event(&self, room: &[u8; 16], key: &EventKey) -> Result<bool> {
        self.delete(ROOM_EVENTS, key.encode(room))
    }

    pub fn put_doc_state(&self, channel: &[u8; 16], state: &DocState) -> Result<()> {
        self.put(CHANNEL_DOCS, sub_key(channel, state.kind.as_bytes()), state)
    }

    pub fn list_doc_states(&self, channel: &[u8; 16]) -> Result<Vec<DocState>> {
        self.list_prefix(CHANNEL_DOCS, channel)
    }

    pub fn put_blob_file(&self, channel: &[u8; 16], rec: &BlobFileRecord) -> Result<()> {
        self.put(CHANNEL_BLOBS, sub_key(channel, rec.path.as_bytes()), rec)
    }

    pub fn get_blob_file(&self, channel: &[u8; 16], path: &str) -> Result<Option<BlobFileRecord>> {
        self.get(CHANNEL_BLOBS, sub_key(channel, path.as_bytes()))
    }

    pub fn delete_blob_file(&self, channel: &[u8; 16], path: &str) -> Result<bool> {
        self.delete(CHANNEL_BLOBS, sub_key(channel, path.as_bytes()))
    }

    pub fn put_pub_doc_seq(&self, channel: &[u8; 16], kind: &str, seq: u64) -> Result<()> {
        self.put(CHANNEL_PUB_DOCS, sub_key(channel, kind.as_bytes()), &seq)
    }

    pub fn get_pub_doc_seq(&self, channel: &[u8; 16], kind: &str) -> Result<Option<u64>> {
        self.get(CHANNEL_PUB_DOCS, sub_key(channel, kind.as_bytes()))
    }

    /// Values whose 48-byte key starts with `channel`.
    fn list_prefix<V: DeserializeOwned>(&self, def: Table<48>, channel: &[u8; 16]) -> Result<Vec<V>> {
        let mut lo = [0u8; 48];
        lo[..16].copy_from_slice(channel);
        let mut hi = [0xffu8; 48];
        hi[..16].copy_from_slice(channel);
        let tx = self.db.begin_read().map_err(db_err)?;
        let table = tx.open_table(def).map_err(db_err)?;
        let mut out = Vec::new();
        for entry in table.range(lo..=hi).map_err(db_err)? {
            let (_, value) = entry.map_err(db_err)?;
            out.push(decode(value.value())?);
        }
        Ok(out)
    }

    /// Up to `limit` events strictly after `after` (from the start if `None`), oldest first.
    pub fn room_events_after<T: DeserializeOwned>(
        &self,
        room: &[u8; 16],
        after: Option<EventKey>,
        limit: usize,
    ) -> Result<Vec<(EventKey, T)>> {
        let lower = match after {
            Some(key) => Bound::Excluded(key.encode(room)),
            None => Bound::Included(EventKey::MIN.encode(room)),
        };
        let upper = Bound::Included(EventKey::MAX.encode(room));
        let tx = self.db.begin_read().map_err(db_err)?;
        let table = tx.open_table(ROOM_EVENTS).map_err(db_err)?;
        let mut out = Vec::new();
        for entry in table.range((lower, upper)).map_err(db_err)?.take(limit) {
            let (key, value) = entry.map_err(db_err)?;
            out.push((EventKey::decode(&key.value()), decode(value.value())?));
        }
        Ok(out)
    }

    /// The last `limit` events strictly before `before` (the newest if `None`), oldest first.
    pub fn room_events_before<T: DeserializeOwned>(
        &self,
        room: &[u8; 16],
        before: Option<EventKey>,
        limit: usize,
    ) -> Result<Vec<(EventKey, T)>> {
        let lower = Bound::Included(EventKey::MIN.encode(room));
        let upper = match before {
            Some(key) => Bound::Excluded(key.encode(room)),
            None => Bound::Included(EventKey::MAX.encode(room)),
        };
        let tx = self.db.begin_read().map_err(db_err)?;
        let table = tx.open_table(ROOM_EVENTS).map_err(db_err)?;
        let mut out = Vec::new();
        let range = table.range((lower, upper)).map_err(db_err)?;
        for entry in range.rev().take(limit) {
            let (key, value) = entry.map_err(db_err)?;
            out.push((EventKey::decode(&key.value()), decode(value.value())?));
        }
        out.reverse();
        Ok(out)
    }

    // ---- friends (specs/004-friends-direct-messages) ------------------------------------

    pub fn put_friend(&self, rec: &FriendRecord) -> Result<()> {
        self.put(FRIENDS, rec.endpoint_id, rec)
    }

    pub fn get_friend(&self, id: &[u8; 32]) -> Result<Option<FriendRecord>> {
        self.get(FRIENDS, *id)
    }

    pub fn list_friends(&self) -> Result<Vec<FriendRecord>> {
        self.list(FRIENDS)
    }

    pub fn delete_friend(&self, id: &[u8; 32]) -> Result<bool> {
        self.delete(FRIENDS, *id)
    }

    pub fn put_dm(&self, secret: &[u8; 16], rec: &DmRecord) -> Result<()> {
        self.put(DM_ROOMS, *secret, rec)
    }

    pub fn get_dm(&self, secret: &[u8; 16]) -> Result<Option<DmRecord>> {
        self.get(DM_ROOMS, *secret)
    }

    /// Changes a direct-chat record inside one write transaction (concurrent pulls and
    /// arrivals must not overwrite each other). Returns the new record, `None` if absent.
    pub fn update_dm(&self, secret: &[u8; 16], f: impl FnOnce(&mut DmRecord)) -> Result<Option<DmRecord>> {
        let tx = self.db.begin_write().map_err(db_err)?;
        let out;
        {
            let mut table = tx.open_table(DM_ROOMS).map_err(db_err)?;
            let rec: Option<DmRecord> = match table.get(*secret).map_err(db_err)? {
                Some(v) => Some(decode(v.value())?),
                None => None,
            };
            out = match rec {
                Some(mut rec) => {
                    f(&mut rec);
                    table.insert(*secret, encode(&rec)?.as_slice()).map_err(db_err)?;
                    Some(rec)
                }
                None => None,
            };
        }
        tx.commit().map_err(db_err)?;
        Ok(out)
    }

    /// (secret, record) of every direct chat.
    pub fn list_dms(&self) -> Result<Vec<([u8; 16], DmRecord)>> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let table = tx.open_table(DM_ROOMS).map_err(db_err)?;
        let mut out = Vec::new();
        for entry in table.iter().map_err(db_err)? {
            let (key, value) = entry.map_err(db_err)?;
            out.push((key.value(), decode(value.value())?));
        }
        Ok(out)
    }

    /// Removes a direct chat with its events, pending acks and cached peers.
    pub fn delete_dm(&self, secret: &[u8; 16]) -> Result<bool> {
        let tx = self.db.begin_write().map_err(db_err)?;
        let existed;
        {
            let mut dms = tx.open_table(DM_ROOMS).map_err(db_err)?;
            existed = dms.remove(*secret).map_err(db_err)?.is_some();
            let mut peers = tx.open_table(ROOM_PEERS).map_err(db_err)?;
            peers.remove(*secret).map_err(db_err)?;
            let all = EventKey::MIN.encode(secret)..=EventKey::MAX.encode(secret);
            let mut events = tx.open_table(ROOM_EVENTS).map_err(db_err)?;
            events.retain_in(all.clone(), |_, _| false).map_err(db_err)?;
            let mut pending = tx.open_table(DM_PENDING).map_err(db_err)?;
            pending.retain_in(all, |_, _| false).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(existed)
    }

    pub fn add_pending(&self, secret: &[u8; 16], key: &EventKey) -> Result<()> {
        self.put(DM_PENDING, key.encode(secret), &())
    }

    /// Own events of the chat still waiting for an ack, oldest first.
    pub fn pending_keys(&self, secret: &[u8; 16]) -> Result<Vec<EventKey>> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let table = tx.open_table(DM_PENDING).map_err(db_err)?;
        let mut out = Vec::new();
        for entry in table
            .range(EventKey::MIN.encode(secret)..=EventKey::MAX.encode(secret))
            .map_err(db_err)?
        {
            let (key, _) = entry.map_err(db_err)?;
            out.push(EventKey::decode(&key.value()));
        }
        Ok(out)
    }

    /// Drops pending events listed in `ids` or with a key ≤ `through`; returns the removed keys.
    pub fn remove_pending(
        &self,
        secret: &[u8; 16],
        ids: &[[u8; 32]],
        through: Option<EventKey>,
    ) -> Result<Vec<EventKey>> {
        let keys = self.pending_keys(secret)?;
        let gone: Vec<EventKey> = keys
            .into_iter()
            .filter(|k| ids.contains(&k.id) || through.is_some_and(|t| *k <= t))
            .collect();
        if gone.is_empty() {
            return Ok(gone);
        }
        let tx = self.db.begin_write().map_err(db_err)?;
        {
            let mut table = tx.open_table(DM_PENDING).map_err(db_err)?;
            for k in &gone {
                table.remove(k.encode(secret)).map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(gone)
    }

    pub fn put_friend_code(&self, rec: &FriendCodeRecord) -> Result<()> {
        self.put(FRIEND_CODES, rec.token, rec)
    }

    pub fn get_friend_code(&self, token: &[u8; 16]) -> Result<Option<FriendCodeRecord>> {
        self.get(FRIEND_CODES, *token)
    }

    pub fn list_friend_codes(&self) -> Result<Vec<FriendCodeRecord>> {
        self.list(FRIEND_CODES)
    }

    pub fn delete_friend_code(&self, token: &[u8; 16]) -> Result<bool> {
        self.delete(FRIEND_CODES, *token)
    }

    /// Redeems a code for `by` in one write transaction (research R2).
    pub fn redeem_code(&self, token: &[u8; 16], by: [u8; 32], now: u64) -> Result<RedeemOutcome> {
        let tx = self.db.begin_write().map_err(db_err)?;
        let outcome;
        {
            let mut table = tx.open_table(FRIEND_CODES).map_err(db_err)?;
            let rec: Option<FriendCodeRecord> = match table.get(*token).map_err(db_err)? {
                Some(v) => Some(decode(v.value())?),
                None => None,
            };
            outcome = match rec {
                None => RedeemOutcome::Unknown,
                Some(rec) => match rec.state {
                    CodeState::Redeemed { by: b, .. } if b == by => RedeemOutcome::Accepted,
                    CodeState::Redeemed { .. } => RedeemOutcome::Used,
                    CodeState::Revoked => RedeemOutcome::Revoked,
                    CodeState::Active if now >= rec.expires_at => RedeemOutcome::Expired,
                    CodeState::Active => {
                        let new = FriendCodeRecord {
                            state: CodeState::Redeemed { by, at: now },
                            ..rec
                        };
                        table.insert(*token, encode(&new)?.as_slice()).map_err(db_err)?;
                        RedeemOutcome::Accepted
                    }
                },
            };
        }
        tx.commit().map_err(db_err)?;
        Ok(outcome)
    }

    pub fn put_friend_redeem(&self, creator: &[u8; 32], rec: &FriendRedeem) -> Result<()> {
        self.put(FRIEND_REDEEMS, *creator, rec)
    }

    /// (creator, record) of every waiting code.
    pub fn list_friend_redeems(&self) -> Result<Vec<([u8; 32], FriendRedeem)>> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let table = tx.open_table(FRIEND_REDEEMS).map_err(db_err)?;
        let mut out = Vec::new();
        for entry in table.iter().map_err(db_err)? {
            let (key, value) = entry.map_err(db_err)?;
            out.push((key.value(), decode(value.value())?));
        }
        Ok(out)
    }

    pub fn delete_friend_redeem(&self, creator: &[u8; 32]) -> Result<bool> {
        self.delete(FRIEND_REDEEMS, *creator)
    }

    fn put<const N: usize, V>(&self, def: Table<N>, key: [u8; N], value: &V) -> Result<()>
    where
        V: Serialize + ?Sized,
    {
        let bytes = encode(value)?;
        let tx = self.db.begin_write().map_err(db_err)?;
        {
            let mut table = tx.open_table(def).map_err(db_err)?;
            table.insert(key, bytes.as_slice()).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)
    }

    fn get<const N: usize, V>(&self, def: Table<N>, key: [u8; N]) -> Result<Option<V>>
    where
        V: DeserializeOwned,
    {
        let tx = self.db.begin_read().map_err(db_err)?;
        let table = tx.open_table(def).map_err(db_err)?;
        match table.get(key).map_err(db_err)? {
            Some(value) => decode(value.value()).map(Some),
            None => Ok(None),
        }
    }

    fn list<const N: usize, V>(&self, def: Table<N>) -> Result<Vec<V>>
    where
        V: DeserializeOwned,
    {
        let tx = self.db.begin_read().map_err(db_err)?;
        let table = tx.open_table(def).map_err(db_err)?;
        let mut out = Vec::new();
        for entry in table.iter().map_err(db_err)? {
            let (_, value) = entry.map_err(db_err)?;
            out.push(decode(value.value())?);
        }
        Ok(out)
    }

    fn delete<const N: usize>(&self, def: Table<N>, key: [u8; N]) -> Result<bool> {
        let tx = self.db.begin_write().map_err(db_err)?;
        let existed;
        {
            let mut table = tx.open_table(def).map_err(db_err)?;
            existed = table.remove(key).map_err(db_err)?.is_some();
        }
        tx.commit().map_err(db_err)?;
        Ok(existed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        (dir, store)
    }

    /// A database written by 002 (no 003 tables) opens and its channel record reads.
    #[test]
    fn opens_a_002_database() {
        let dir = tempfile::tempdir().unwrap();
        {
            let db = Database::create(dir.path().join(FILE_NAME)).unwrap();
            let tx = db.begin_write().unwrap();
            {
                let mut t = tx.open_table(CHANNELS).unwrap();
                let rec = ChannelRecord {
                    id: [1; 16],
                    publisher: [2; 32],
                    role: ChannelRole::Seed,
                    keep: 3,
                    highest: Some(("1.0.0".into(), [3; 32])),
                    last_published: None,
                    joined_at: 5,
                };
                t.insert([1; 16], encode(&rec).unwrap().as_slice()).unwrap();
            }
            tx.commit().unwrap();
        }
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.get_channel(&[1; 16]).unwrap().unwrap().keep, 3);
        assert!(store.list_doc_states(&[1; 16]).unwrap().is_empty());
        let st = DocState { kind: "catalog".into(), current: None, pending: None };
        store.put_doc_state(&[1; 16], &st).unwrap();
        store.put_doc_state(&[2; 16], &DocState { kind: "x".into(), current: None, pending: None }).unwrap();
        assert_eq!(store.list_doc_states(&[1; 16]).unwrap(), vec![st]);
        store.put_pub_doc_seq(&[1; 16], "catalog", 4).unwrap();
        assert_eq!(store.get_pub_doc_seq(&[1; 16], "catalog").unwrap(), Some(4));
    }

    fn fixture_v003() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v003/state.redb")
    }

    fn v003_events() -> Vec<(EventKey, crate::room::event::SignedEvent)> {
        use crate::room::event::{Body, SignedEvent, Unsigned};
        let k = iroh::SecretKey::from_bytes(&[1; 32]);
        let topic = *crate::room::id::RoomSecret([3; 16]).topic_id().as_bytes();
        (1..=2u64)
            .map(|lamport| {
                let ev = Unsigned {
                    room: topic,
                    author: *k.public().as_bytes(),
                    lamport,
                    wall_time: 1_700_000_000 + lamport,
                    body: Body::Chat { text: format!("msg {lamport}") },
                };
                let signed = SignedEvent::create(&k, &ev);
                (EventKey { lamport, id: signed.id() }, signed)
            })
            .collect()
    }

    /// Writes the fixture with the tables of 003 only (no friend tables). Run once:
    /// `cargo test -p qbl-core --lib store::tests::make_fixture_v003 -- --ignored`.
    #[test]
    #[ignore]
    fn make_fixture_v003() {
        let path = fixture_v003();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let _ = fs::remove_file(&path);
        let db = Database::create(&path).unwrap();
        let tx = db.begin_write().unwrap();
        {
            for table in [SHARES, DOWNLOADS] {
                tx.open_table(table).unwrap();
            }
            for table in [CHANNEL_DOCS, CHANNEL_BLOBS, CHANNEL_PUB_DOCS] {
                tx.open_table(table).unwrap();
            }
            tx.open_table(CHANNELS).unwrap();
            let rec = RoomRecord {
                id: [3; 16],
                name: "Old room".into(),
                member_limit: 20,
                created_by: Some(*iroh::SecretKey::from_bytes(&[1; 32]).public().as_bytes()),
                joined_at: 1_700_000_000,
                last_read: None,
            };
            tx.open_table(ROOMS).unwrap().insert([3; 16], encode(&rec).unwrap().as_slice()).unwrap();
            tx.open_table(ROOM_PEERS)
                .unwrap()
                .insert([3; 16], encode(&[[9u8; 32]].as_slice()).unwrap().as_slice())
                .unwrap();
            let mut events = tx.open_table(ROOM_EVENTS).unwrap();
            for (k, e) in v003_events() {
                events.insert(k.encode(&[3; 16]), encode(&e).unwrap().as_slice()).unwrap();
            }
        }
        tx.commit().unwrap();
    }

    /// A database of 003 (quickstart №13) opens; rooms and history are intact.
    #[test]
    fn fixture_v003_db_opens() {
        let dir = tempfile::tempdir().unwrap();
        fs::copy(fixture_v003(), dir.path().join(FILE_NAME)).unwrap();
        let store = Store::open(dir.path()).unwrap();
        let rooms = store.list_rooms().unwrap();
        assert_eq!(rooms.len(), 1);
        assert_eq!(rooms[0].name, "Old room");
        let events = store
            .room_events_after::<crate::room::event::SignedEvent>(&[3; 16], None, 10)
            .unwrap();
        assert_eq!(events, v003_events());
        assert_eq!(store.get_room_peers(&[3; 16]).unwrap(), vec![[9u8; 32]]);
        assert!(store.list_friends().unwrap().is_empty());
        assert!(store.list_dms().unwrap().is_empty());
    }

    #[test]
    fn friend_codes_redeem_once_and_idempotently() {
        let (_dir, store) = store();
        let rec = FriendCodeRecord { token: [1; 16], created_at: 10, expires_at: 100, state: CodeState::Active };
        store.put_friend_code(&rec).unwrap();
        assert_eq!(store.redeem_code(&[9; 16], [2; 32], 20).unwrap(), RedeemOutcome::Unknown);
        assert_eq!(store.redeem_code(&[1; 16], [2; 32], 20).unwrap(), RedeemOutcome::Accepted);
        assert_eq!(store.redeem_code(&[1; 16], [2; 32], 30).unwrap(), RedeemOutcome::Accepted);
        assert_eq!(store.redeem_code(&[1; 16], [3; 32], 30).unwrap(), RedeemOutcome::Used);
        store.put_friend_code(&FriendCodeRecord { token: [4; 16], ..rec.clone() }).unwrap();
        assert_eq!(store.redeem_code(&[4; 16], [2; 32], 100).unwrap(), RedeemOutcome::Expired);
        store.put_friend_code(&FriendCodeRecord { token: [5; 16], state: CodeState::Revoked, ..rec }).unwrap();
        assert_eq!(store.redeem_code(&[5; 16], [2; 32], 20).unwrap(), RedeemOutcome::Revoked);
    }

    #[test]
    fn dm_pending_and_delete() {
        let (_dir, store) = store();
        let s = [7; 16];
        store.put_dm(&s, &DmRecord { friend: [1; 32], joined_at: 1, synced: None, unread: 0 }).unwrap();
        for k in [key(1, 1), key(2, 2), key(3, 3)] {
            store.add_pending(&s, &k).unwrap();
            store.append_room_event(&s, k, &"x".to_string()).unwrap();
        }
        store.add_pending(&[8; 16], &key(1, 1)).unwrap();
        let gone = store.remove_pending(&s, &[[3; 32]], Some(key(1, 1))).unwrap();
        assert_eq!(gone, vec![key(1, 1), key(3, 3)]);
        assert_eq!(store.pending_keys(&s).unwrap(), vec![key(2, 2)]);
        assert_eq!(store.list_dms().unwrap().len(), 1);
        assert!(store.delete_dm(&s).unwrap());
        assert!(store.pending_keys(&s).unwrap().is_empty());
        assert!(store.room_events_after::<String>(&s, None, 10).unwrap().is_empty());
        assert_eq!(store.pending_keys(&[8; 16]).unwrap().len(), 1);
        assert!(store.list_rooms().unwrap().is_empty());
    }

    fn key(lamport: u64, id: u8) -> EventKey {
        EventKey {
            lamport,
            id: [id; 32],
        }
    }

    fn texts(events: Vec<(EventKey, String)>) -> Vec<String> {
        events.into_iter().map(|(_, text)| text).collect()
    }

    #[test]
    fn channel_crud_survives_reopen() {
        let (dir, store) = store();
        let rec = ChannelRecord {
            id: [3; 16],
            publisher: [4; 32],
            role: ChannelRole::Seed,
            keep: 3,
            highest: Some(("1.2.0".into(), [5; 32])),
            last_published: None,
            joined_at: 7,
        };
        store.put_channel(&rec).unwrap();
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.get_channel(&rec.id).unwrap(), Some(rec.clone()));
        assert_eq!(store.list_channels().unwrap(), vec![rec.clone()]);
        assert!(store.delete_channel(&rec.id).unwrap());
        assert_eq!(store.get_channel(&rec.id).unwrap(), None);
    }

    #[test]
    fn share_crud_survives_reopen() {
        let (dir, store) = store();
        assert!(store.list_shares().unwrap().is_empty());
        let mut record = ShareRecord {
            id: [1; 32],
            name: "файл".into(),
            source_path: dir.path().join("файл"),
            total_size: 10,
            file_count: 1,
            created_at: 1,
            state: ShareState::Preparing { progress: 5 },
            uploaded_bytes: 0,
        };
        store.put_share(&record).unwrap();
        record.state = ShareState::Active;
        store.put_share(&record).unwrap();
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.get_share(&record.id).unwrap(), Some(record.clone()));
        assert_eq!(store.list_shares().unwrap(), vec![record.clone()]);
        assert!(store.delete_share(&record.id).unwrap());
        assert!(!store.delete_share(&record.id).unwrap());
        assert_eq!(store.get_share(&record.id).unwrap(), None);
    }

    #[test]
    fn download_crud() {
        let (_dir, store) = store();
        let record = DownloadRecord {
            id: [2; 32],
            invite: "qbl1abc".into(),
            target_dir: "out".into(),
            selected: Some(vec![0, 2]),
            state: DownloadState::Error { reason: "x".into() },
            downloaded_bytes: 1,
            total_bytes: 2,
            seeding: true,
        };
        store.put_download(&record).unwrap();
        assert_eq!(
            store.get_download(&record.id).unwrap(),
            Some(record.clone())
        );
        assert_eq!(store.list_downloads().unwrap().len(), 1);
        assert!(store.delete_download(&record.id).unwrap());
        assert!(store.list_downloads().unwrap().is_empty());
    }

    #[test]
    fn room_events_are_ordered_paginated_and_deduplicated() {
        let (_dir, store) = store();
        let room = [3; 16];
        // 256 checks that lamport is ordered numerically, not by its low byte.
        for (k, text) in [
            (key(256, 0), "d"),
            (key(1, 9), "a"),
            (key(2, 2), "c"),
            (key(2, 1), "b"),
        ] {
            assert!(store.append_room_event(&room, k, &text).unwrap());
        }
        assert!(!store.append_room_event(&room, key(1, 9), &"dup").unwrap());
        // Neighbouring rooms must not leak into the range.
        for other in [[2; 16], [4; 16]] {
            store
                .append_room_event(&other, key(2, 1), &"other")
                .unwrap();
        }

        let after = |from, limit| texts(store.room_events_after(&room, from, limit).unwrap());
        assert_eq!(after(None, 10), ["a", "b", "c", "d"]);
        assert_eq!(after(Some(key(2, 1)), 1), ["c"]);
        assert!(after(Some(key(256, 0)), 10).is_empty());

        let before = |to, limit| texts(store.room_events_before(&room, to, limit).unwrap());
        assert_eq!(before(None, 2), ["c", "d"]);
        assert_eq!(before(Some(key(2, 2)), 10), ["a", "b"]);
        assert!(before(Some(key(1, 9)), 10).is_empty());
    }

    #[test]
    fn delete_room_removes_events_and_peers() {
        let (_dir, store) = store();
        let record = RoomRecord {
            id: [5; 16],
            name: "room".into(),
            member_limit: 20,
            created_by: None,
            joined_at: 1,
            last_read: None,
        };
        let other = [6; 16];
        store.put_room(&record).unwrap();
        store.put_room_peers(&record.id, &[[7; 32]]).unwrap();
        for room in [record.id, other] {
            store.append_room_event(&room, key(1, 1), &"x").unwrap();
        }
        assert_eq!(store.get_room(&record.id).unwrap(), Some(record.clone()));
        assert_eq!(store.get_room_peers(&record.id).unwrap(), vec![[7; 32]]);
        assert!(store.delete_room(&record.id).unwrap());
        assert!(store.list_rooms().unwrap().is_empty());
        assert!(store.get_room_peers(&record.id).unwrap().is_empty());
        let count = |room| {
            store
                .room_events_after::<String>(room, None, 10)
                .unwrap()
                .len()
        };
        assert_eq!((count(&record.id), count(&other)), (0, 1));
    }
}
