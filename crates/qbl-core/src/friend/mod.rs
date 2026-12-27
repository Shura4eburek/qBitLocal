//! Friends and direct chats (specs/004-friends-direct-messages).
//!
//! A direct chat is a room whose secret is derived from the X25519 Diffie–Hellman of the
//! two node keys (`pair`), so it never travels over the network. A friend code (`code`)
//! carries the creator's address and a one-time token, redeemed over `qbl/friend/1`.

pub mod code;
pub(crate) mod pair;
pub(crate) mod proto;

use std::sync::Arc;

use iroh::address_lookup::MemoryLookup;
use iroh::{Endpoint, EndpointId, SecretKey};
use serde::Serialize;
use serde_json::json;

use self::code::{FriendCodeV1, Kind};
use self::proto::{BoxFuture, FriendBackend, FriendResp};
use crate::events::{CoreEvent, EventBus};
use crate::room::{DM_PREFIX, Rooms};
use crate::store::{CodeState, DmRecord, FriendCodeRecord, FriendRecord, FriendRedeem, RedeemOutcome, Store};
use crate::{CoreError, Result, now_secs};

/// How long a friend code is valid (FR-005).
/// `last_error` of a code waiting for an offline creator: retried by the tick.
const OFFLINE: &str = "Offline";

pub const CODE_TTL_SECS: u64 = 7 * 24 * 60 * 60;
/// Entered codes waiting for their creator are retried this often (seconds of the tick).
const REDEEM_RETRY_EVERY: u32 = 30;
const MAX_NAME_CHARS: usize = 64;

/// `FriendDto` of contracts/ipc.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FriendInfo {
    pub endpoint_id: String,
    pub short_id: String,
    pub nickname: String,
    pub alias: Option<String>,
    pub online: bool,
    pub unread_count: u32,
    pub removed_by_peer: bool,
    pub added_at: u64,
    pub dm_id: String,
}

/// `FriendCodeDto` of contracts/ipc.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FriendCodeInfo {
    pub token: String,
    pub text: String,
    pub created_at: u64,
    pub expires_at: u64,
}

/// `FriendRedeemDto` of contracts/ipc.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FriendRedeemInfo {
    pub creator: String,
    pub added_at: u64,
    pub last_error: Option<String>,
}

/// `FriendAddResult` of contracts/ipc.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum FriendAdd {
    Added { friend: FriendInfo },
    Pending { creator: String, nickname: Option<String> },
}

/// Friends of the node (research R2, R7).
pub(crate) struct Friends {
    shared: Arc<FriendsShared>,
}

struct FriendsShared {
    key: SecretKey,
    me: EndpointId,
    endpoint: Endpoint,
    lookup: MemoryLookup,
    db: Arc<Store>,
    bus: EventBus,
    rooms: Rooms,
    /// Test hook: the reply to the next `Redeem` is dropped after the code is redeemed.
    drop_reply: std::sync::atomic::AtomicBool,
    /// A retry round of waiting codes is running.
    retrying: std::sync::atomic::AtomicBool,
}

impl Friends {
    pub(crate) fn new(
        key: SecretKey,
        endpoint: Endpoint,
        lookup: MemoryLookup,
        db: Arc<Store>,
        bus: EventBus,
        rooms: Rooms,
    ) -> Self {
        let me = key.public();
        Self {
            shared: Arc::new(FriendsShared {
                key,
                me,
                endpoint,
                lookup,
                db,
                bus,
                rooms,
                drop_reply: Default::default(),
                retrying: Default::default(),
            }),
        }
    }

    fn handle(&self) -> Friends {
        Friends { shared: self.shared.clone() }
    }

    pub(crate) fn backend(&self) -> Arc<dyn FriendBackend> {
        Arc::new(self.handle())
    }

    fn secret_of(&self, friend: &EndpointId) -> Result<crate::room::id::RoomSecret> {
        pair::dm_secret(&self.shared.key, friend)
    }

    pub(crate) fn info(&self, rec: &FriendRecord) -> Result<FriendInfo> {
        let id = EndpointId::from_bytes(&rec.endpoint_id).map_err(|_| CoreError::FriendInvalid)?;
        let secret = self.secret_of(&id)?;
        let unread = self.shared.db.get_dm(&secret.0)?.map(|d| d.unread).unwrap_or(0);
        let text = id.to_string();
        Ok(FriendInfo {
            short_id: text.chars().take(6).collect(),
            dm_id: format!("{DM_PREFIX}{text}"),
            endpoint_id: text,
            nickname: rec.nickname.clone(),
            alias: rec.alias.clone(),
            online: self.shared.rooms.dm_online(&secret),
            unread_count: unread,
            removed_by_peer: rec.removed_by_peer,
            added_at: rec.added_at,
        })
    }

    /// The payload carries `endpoint_id`; the shell reads the full `FriendDto` by it.
    fn emit_update(&self, id: &EndpointId) {
        self.shared.bus.emit(CoreEvent::FriendUpdate(json!({ "endpoint_id": id.to_string() })));
    }

    fn emit_pending(&self) {
        if let Ok(list) = self.pending() {
            self.shared.bus.emit(CoreEvent::FriendPending(json!(list)));
        }
    }

    pub(crate) fn list(&self) -> Result<Vec<FriendInfo>> {
        let mut out = Vec::new();
        for rec in self.shared.db.list_friends()? {
            out.push(self.info(&rec)?);
        }
        out.sort_by_key(|f| std::cmp::Reverse(f.added_at));
        Ok(out)
    }

    pub(crate) fn get(&self, id: &EndpointId) -> Result<FriendInfo> {
        let rec = self
            .shared
            .db
            .get_friend(id.as_bytes())?
            .ok_or_else(|| CoreError::NotFound("friend".into()))?;
        self.info(&rec)
    }

    // ---- codes ------------------------------------------------------------------------

    fn code_info(&self, rec: &FriendCodeRecord) -> FriendCodeInfo {
        let code = FriendCodeV1::new(self.shared.endpoint.addr(), rec.token, rec.expires_at);
        FriendCodeInfo {
            token: data_encoding::HEXLOWER.encode(&rec.token),
            text: code.encode(),
            created_at: rec.created_at,
            expires_at: rec.expires_at,
        }
    }

    pub(crate) fn code_create(&self) -> Result<FriendCodeInfo> {
        let now = now_secs();
        let rec = FriendCodeRecord {
            token: rand::random(),
            created_at: now,
            expires_at: now + CODE_TTL_SECS,
            state: CodeState::Active,
        };
        self.shared.db.put_friend_code(&rec)?;
        Ok(self.code_info(&rec))
    }

    /// Own active codes, newest first.
    pub(crate) fn code_list(&self) -> Result<Vec<FriendCodeInfo>> {
        let now = now_secs();
        let mut recs: Vec<FriendCodeRecord> = self
            .shared
            .db
            .list_friend_codes()?
            .into_iter()
            .filter(|r| r.state == CodeState::Active && r.expires_at > now)
            .collect();
        recs.sort_by_key(|r| std::cmp::Reverse(r.created_at));
        Ok(recs.iter().map(|r| self.code_info(r)).collect())
    }

    pub(crate) fn code_revoke(&self, token: &str) -> Result<()> {
        let bytes = data_encoding::HEXLOWER
            .decode(token.trim().as_bytes())
            .ok()
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
            .ok_or_else(|| CoreError::NotFound("friend code".into()))?;
        let mut rec = self
            .shared
            .db
            .get_friend_code(&bytes)?
            .ok_or_else(|| CoreError::NotFound("friend code".into()))?;
        if rec.state == CodeState::Active {
            rec.state = CodeState::Revoked;
            self.shared.db.put_friend_code(&rec)?;
        }
        Ok(())
    }

    // ---- adding -----------------------------------------------------------------------

    /// Enters a friend code (research R2). The handshake always runs, also for a friend
    /// that is already in the list: it revives a chat the friend removed.
    pub(crate) async fn add(&self, text: &str) -> Result<FriendAdd> {
        match code::classify(text) {
            Kind::Friend => {}
            Kind::Room => return Err(CoreError::RoomIdInFriendField),
            Kind::Invite => return Err(CoreError::InviteInFriendField),
            Kind::Unknown => return Err(CoreError::FriendCodeInvalid),
        }
        let code = FriendCodeV1::decode(text)?;
        if code.creator.id == self.shared.me {
            return Err(CoreError::FriendCodeOwn);
        }
        if code.expires_at <= now_secs() {
            return Err(CoreError::FriendCodeExpired);
        }
        let creator = code.creator.id;
        match self.try_redeem(&code).await {
            Some(resp) => {
                let _ = self.shared.db.delete_friend_redeem(creator.as_bytes());
                self.emit_pending();
                let friend = self.finish_redeem(creator, resp).await?;
                Ok(FriendAdd::Added { friend })
            }
            None => {
                let rec = FriendRedeem { code: code.encode(), added_at: now_secs(), last_error: Some(OFFLINE.into()) };
                self.shared.db.put_friend_redeem(creator.as_bytes(), &rec)?;
                self.emit_pending();
                Ok(FriendAdd::Pending { creator: creator.to_string(), nickname: None })
            }
        }
    }

    async fn try_redeem(&self, code: &FriendCodeV1) -> Option<FriendResp> {
        self.shared.lookup.add_endpoint_info(code.creator.clone());
        let nickname = self.shared.rooms.shared.nickname();
        proto::redeem(&self.shared.endpoint, code.creator.clone(), code.token, nickname).await
    }

    async fn finish_redeem(&self, creator: EndpointId, resp: FriendResp) -> Result<FriendInfo> {
        match resp {
            FriendResp::Accepted { nickname } => {
                self.become_friends(creator, nickname).await?;
                self.get(&creator)
            }
            FriendResp::Used | FriendResp::Unknown | FriendResp::Ok => Err(CoreError::FriendCodeUsed),
            FriendResp::Expired => Err(CoreError::FriendCodeExpired),
            FriendResp::Revoked => Err(CoreError::FriendCodeRevoked),
        }
    }

    /// Both sides: the friend record and the chat (new, or reset after "removed you").
    async fn become_friends(&self, id: EndpointId, nickname: String) -> Result<()> {
        if id == self.shared.me {
            return Err(CoreError::FriendCodeOwn);
        }
        let secret = self.secret_of(&id)?;
        let nickname: String = nickname.chars().take(MAX_NAME_CHARS).collect();
        let rec = match self.shared.db.get_friend(id.as_bytes())? {
            Some(mut r) => {
                r.removed_by_peer = false;
                if !nickname.is_empty() {
                    r.nickname = nickname;
                }
                r
            }
            None => FriendRecord {
                endpoint_id: *id.as_bytes(),
                nickname,
                alias: None,
                added_at: now_secs(),
                removed_by_peer: false,
            },
        };
        self.shared.db.put_friend(&rec)?;
        let dm = match self.shared.db.update_dm(&secret.0, |d| d.synced = None)? {
            Some(d) => d,
            None => {
                let d = DmRecord { friend: *id.as_bytes(), joined_at: now_secs(), synced: None, unread: 0 };
                self.shared.db.put_dm(&secret.0, &d)?;
                d
            }
        };
        self.shared.rooms.open_dm(secret, id, &dm, false, true).await;
        self.emit_update(&id);
        Ok(())
    }

    pub(crate) fn pending(&self) -> Result<Vec<FriendRedeemInfo>> {
        Ok(self
            .shared
            .db
            .list_friend_redeems()?
            .into_iter()
            .filter_map(|(creator, r)| {
                Some(FriendRedeemInfo {
                    creator: EndpointId::from_bytes(&creator).ok()?.to_string(),
                    added_at: r.added_at,
                    last_error: r.last_error,
                })
            })
            .collect())
    }

    pub(crate) fn pending_cancel(&self, creator: &EndpointId) -> Result<()> {
        self.shared.db.delete_friend_redeem(creator.as_bytes())?;
        self.emit_pending();
        Ok(())
    }

    /// Retries waiting codes; drops expired codes of ours.
    pub(crate) async fn tick(&self, n: u32) {
        if !n.is_multiple_of(REDEEM_RETRY_EVERY) {
            return;
        }
        let now = now_secs();
        for rec in self.shared.db.list_friend_codes().unwrap_or_default() {
            if rec.expires_at <= now {
                let _ = self.shared.db.delete_friend_code(&rec.token);
            }
        }
        use std::sync::atomic::Ordering;
        if self.shared.retrying.swap(true, Ordering::SeqCst) {
            return;
        }
        // In the background: an offline creator takes up to 20 s per code, and the
        // node tick (presence, acks, announces) must not wait for it.
        let this = self.handle();
        tokio::spawn(async move {
            this.retry_redeems(now).await;
            this.shared.retrying.store(false, Ordering::SeqCst);
        });
    }

    async fn retry_redeems(&self, now: u64) {
        let mut changed = false;
        for (creator, rec) in self.shared.db.list_friend_redeems().unwrap_or_default() {
            // A final answer (used, expired, revoked) stays for the user to see.
            if rec.last_error.as_deref().is_some_and(|e| e != OFFLINE) {
                continue;
            }
            let Ok(code) = FriendCodeV1::decode(&rec.code) else {
                let _ = self.shared.db.delete_friend_redeem(&creator);
                changed = true;
                continue;
            };
            if code.expires_at <= now {
                let _ = self.shared.db.delete_friend_redeem(&creator);
                changed = true;
                continue;
            }
            if let Some(resp) = self.try_redeem(&code).await {
                changed = true;
                match self.finish_redeem(code.creator.id, resp).await {
                    Ok(_) => {
                        let _ = self.shared.db.delete_friend_redeem(&creator);
                    }
                    Err(e) => {
                        tracing::info!("friend code: {e}");
                        let rec = FriendRedeem { last_error: Some(e.code().to_string()), ..rec };
                        let _ = self.shared.db.put_friend_redeem(&creator, &rec);
                    }
                }
            }
        }
        if changed {
            self.emit_pending();
        }
    }

    // ---- changing ---------------------------------------------------------------------

    pub(crate) fn rename(&self, id: &EndpointId, alias: Option<&str>) -> Result<FriendInfo> {
        let mut rec = self
            .shared
            .db
            .get_friend(id.as_bytes())?
            .ok_or_else(|| CoreError::NotFound("friend".into()))?;
        rec.alias = alias
            .map(|a| a.trim().chars().take(MAX_NAME_CHARS).collect::<String>())
            .filter(|a| !a.is_empty());
        self.shared.db.put_friend(&rec)?;
        self.emit_update(id);
        self.info(&rec)
    }

    /// Our codes this peer redeemed: no way back in with an old code after a removal.
    fn forget_codes_of(&self, id: &EndpointId) -> Result<()> {
        for rec in self.shared.db.list_friend_codes()? {
            if matches!(rec.state, CodeState::Redeemed { by, .. } if by == *id.as_bytes()) {
                self.shared.db.delete_friend_code(&rec.token)?;
            }
        }
        Ok(())
    }

    /// Removes a friend locally and tells them, best effort (research R7).
    pub(crate) async fn remove(&self, id: &EndpointId) -> Result<()> {
        if self.shared.db.get_friend(id.as_bytes())?.is_none() {
            return Err(CoreError::NotFound("friend".into()));
        }
        let secret = self.secret_of(id)?;
        self.shared.rooms.close_dm(&secret);
        self.shared.db.delete_dm(&secret.0)?;
        self.shared.db.delete_friend(id.as_bytes())?;
        self.forget_codes_of(id)?;
        self.shared.bus.emit(CoreEvent::FriendRemoved { endpoint_id: id.to_string() });
        let endpoint = self.shared.endpoint.clone();
        let id = *id;
        tokio::spawn(async move {
            proto::notify_removed(&endpoint, id).await;
        });
        Ok(())
    }

    fn on_removed_by(&self, id: EndpointId) {
        let Ok(Some(mut rec)) = self.shared.db.get_friend(id.as_bytes()) else { return };
        let _ = self.forget_codes_of(&id);
        rec.removed_by_peer = true;
        let _ = self.shared.db.put_friend(&rec);
        if let Ok(secret) = self.secret_of(&id) {
            self.shared.rooms.dm_set_removed(&secret);
        }
        self.emit_update(&id);
    }

    /// Test hook: the reply to the next redeem is dropped after the code is redeemed.
    pub(crate) fn debug_drop_redeem_reply(&self) {
        self.shared.drop_reply.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl FriendBackend for Friends {
    fn on_redeem(&self, client: EndpointId, token: [u8; 16], nickname: String) -> BoxFuture<FriendResp> {
        let this = self.handle();
        Box::pin(async move {
            let outcome = match this.shared.db.redeem_code(&token, *client.as_bytes(), now_secs()) {
                Ok(o) => o,
                Err(e) => {
                    tracing::warn!("redeem: {e}");
                    return FriendResp::Unknown;
                }
            };
            match outcome {
                RedeemOutcome::Accepted => {
                    if let Err(e) = this.become_friends(client, nickname).await {
                        tracing::warn!("become friends: {e}");
                        // The code is not spent by a failure on our side.
                        if let Ok(Some(mut rec)) = this.shared.db.get_friend_code(&token) {
                            rec.state = CodeState::Active;
                            let _ = this.shared.db.put_friend_code(&rec);
                        }
                        return FriendResp::Unknown;
                    }
                    if this.shared.drop_reply.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        // Simulates a lost reply: the client sees no answer.
                        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    }
                    FriendResp::Accepted { nickname: this.shared.rooms.shared.nickname() }
                }
                RedeemOutcome::Used => FriendResp::Used,
                RedeemOutcome::Expired => FriendResp::Expired,
                RedeemOutcome::Revoked => FriendResp::Revoked,
                RedeemOutcome::Unknown => FriendResp::Unknown,
            }
        })
    }

    fn on_removed(&self, client: EndpointId) {
        self.on_removed_by(client);
    }
}

impl crate::Node {
    fn friend_id(text: &str) -> Result<EndpointId> {
        text.trim().parse().map_err(|_| CoreError::NotFound("friend".into()))
    }

    pub fn friend_code_create(&self) -> Result<FriendCodeInfo> {
        self.inner.friends.code_create()
    }

    pub fn friend_code_list(&self) -> Result<Vec<FriendCodeInfo>> {
        self.inner.friends.code_list()
    }

    pub fn friend_code_revoke(&self, token: &str) -> Result<()> {
        self.inner.friends.code_revoke(token)
    }

    pub async fn friend_add(&self, code: &str) -> Result<FriendAdd> {
        self.inner.friends.add(code).await
    }

    pub fn friend_pending(&self) -> Result<Vec<FriendRedeemInfo>> {
        self.inner.friends.pending()
    }

    pub fn friend_pending_cancel(&self, creator: &str) -> Result<()> {
        self.inner.friends.pending_cancel(&Self::friend_id(creator)?)
    }

    pub fn friend_list(&self) -> Result<Vec<FriendInfo>> {
        self.inner.friends.list()
    }

    pub fn friend_get(&self, endpoint_id: &str) -> Result<FriendInfo> {
        self.inner.friends.get(&Self::friend_id(endpoint_id)?)
    }

    pub fn friend_rename(&self, endpoint_id: &str, alias: Option<&str>) -> Result<FriendInfo> {
        self.inner.friends.rename(&Self::friend_id(endpoint_id)?, alias)
    }

    pub async fn friend_remove(&self, endpoint_id: &str) -> Result<()> {
        self.inner.friends.remove(&Self::friend_id(endpoint_id)?).await
    }

    /// Test hook: the creator drops the reply to the next redeem (quickstart №3).
    #[doc(hidden)]
    pub fn debug_drop_redeem_reply(&self) {
        self.inner.friends.debug_drop_redeem_reply();
    }

    /// Test hook: the next `n` acks of the chat with `endpoint_id` are not sent (quickstart №8).
    #[doc(hidden)]
    pub fn debug_drop_acks(&self, endpoint_id: &str, n: u32) -> Result<()> {
        let id = Self::friend_id(endpoint_id)?;
        let secret = self.inner.rooms.dm_of(&id).ok_or(CoreError::RoomNotFound)?;
        self.inner.rooms.debug_drop_acks(&secret, n);
        Ok(())
    }
}
