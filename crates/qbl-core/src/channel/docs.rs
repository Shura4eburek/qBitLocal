//! Documents of a channel (specs/003-channel-docs-blobs data-model DocState): a header is
//! `pending` until its content is fetched from the members announcing it and checked,
//! then it becomes `current` and `ChannelEvent::Document` is sent.

use std::collections::HashSet;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use iroh::EndpointId;
use iroh_blobs::protocol::GetRequest;
use iroh_blobs::{Hash, HashAndFormat};
use tokio_util::sync::CancellationToken;

use super::announce::{DocRef, LocalAnnounce};
use super::doc::{DocV1, SignedDoc, better};
use super::{Channel, ChannelEvent};
use crate::store::DocState;

/// A pending document without sources is tried again this often.
const RETRY_EVERY: Duration = Duration::from_secs(60);

pub(crate) struct Current {
    pub signed: SignedDoc,
    pub header: DocV1,
    pub content: Arc<[u8]>,
}

pub(crate) struct Pending {
    pub signed: SignedDoc,
    pub header: DocV1,
    /// Who relayed the header (may hold the content).
    pub from: Vec<EndpointId>,
    pub fetching: bool,
    pub last_try: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct DocRuntime {
    pub current: Option<Current>,
    pub pending: Option<Pending>,
}

impl DocRuntime {
    fn best(&self) -> Option<(u64, [u8; 32])> {
        let c = self.current.as_ref().map(|c| (c.header.seq, c.signed.body()));
        let p = self.pending.as_ref().map(|p| (p.header.seq, p.signed.body()));
        c.max(p)
    }
}

pub(crate) fn doc_tag(channel: &[u8; 16], kind: &str) -> String {
    format!("qbl/doc/{}/{kind}", data_encoding::HEXLOWER.encode(channel))
}

impl Channel {
    /// Current content of the document `kind` (downloaded and checked), if any.
    pub fn document(&self, kind: &str) -> Option<Vec<u8>> {
        let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
        docs.get(kind)?.current.as_ref().map(|c| c.content.to_vec())
    }

    /// Seq of the current document `kind`.
    pub fn document_seq(&self, kind: &str) -> Option<u64> {
        let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
        docs.get(kind)?.current.as_ref().map(|c| c.header.seq)
    }

    /// Kinds with a current document.
    pub fn document_kinds(&self) -> Vec<String> {
        let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
        let mut kinds: Vec<String> = docs.iter().filter(|(_, d)| d.current.is_some()).map(|(k, _)| k.clone()).collect();
        kinds.sort();
        kinds
    }

    /// Highest seq known for `kind` (current or pending).
    pub(crate) fn known_doc_seq(&self, kind: &str) -> Option<(u64, [u8; 32], [u8; 32])> {
        let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
        let d = docs.get(kind)?;
        let c = d.current.as_ref().map(|c| (c.header.seq, c.signed.body(), c.header.blake3));
        let p = d.pending.as_ref().map(|p| (p.header.seq, p.signed.body(), p.header.blake3));
        c.max(p)
    }

    /// Whether the current document for `kind` matches `(seq, body)`.
    pub(crate) fn has_current_doc(&self, kind: &str, seq: u64, body: [u8; 32]) -> bool {
        let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
        docs.get(kind)
            .and_then(|d| d.current.as_ref())
            .is_some_and(|c| c.header.seq == seq && c.signed.body() == body)
    }

    /// Current document content hash for `kind`, if any.
    pub(crate) fn current_doc_hash(&self, kind: &str) -> Option<[u8; 32]> {
        let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
        docs.get(kind)?.current.as_ref().map(|c| c.header.blake3)
    }

    /// Updates the named `FsStore` tag of `kind` to point at its current document hash.
    pub(crate) async fn set_doc_tag(&self, kind: &str) {
        if let Some(h) = self.current_doc_hash(kind) {
            let store = self.main_store_ref();
            let _ = store
                .tags()
                .set(doc_tag(&self.shared.room.0, kind), HashAndFormat::raw(Hash::from_bytes(h)))
                .await;
        }
    }

    /// At open: stored states, then headers of the log that are better.
    pub(crate) async fn load_docs(&self) {
        let id = self.shared.room.0;
        let db = self.shared.node.inner.db.clone();
        let states = tokio::task::spawn_blocking(move || db.list_doc_states(&id))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        let store = self.main_store_ref();
        for st in states {
            let mut rt = DocRuntime::default();
            if let Some(signed) = st.current
                && let Some(header) = self.checked(&signed, &st.kind)
                && let Ok(bytes) = store.blobs().get_bytes(Hash::from_bytes(header.blake3)).await
                && bytes.len() as u64 == header.size
                && *blake3::hash(&bytes).as_bytes() == header.blake3
            {
                self.shared
                    .node
                    .inner
                    .provider
                    .provide_blob(Hash::from_bytes(header.blake3), self.shared.room.0, None);
                rt.current = Some(Current { signed, header, content: Arc::from(bytes.to_vec()) });
            }
            if let Some(signed) = st.pending
                && let Some(header) = self.checked(&signed, &st.kind)
            {
                rt.pending = Some(Pending { signed, header, from: Vec::new(), fetching: false, last_try: None });
            }
            self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner).insert(st.kind, rt);
        }
        for signed in self.shared.node.inner.rooms.channel_docs(&self.shared.room) {
            self.on_doc(signed, None);
        }
    }

    fn checked(&self, signed: &SignedDoc, kind: &str) -> Option<DocV1> {
        signed.verify(&self.shared.topic, &self.shared.publisher, kind).ok()
    }

    /// A header accepted by the room (or read from the log).
    pub(crate) fn on_doc(&self, signed: SignedDoc, from: Option<EndpointId>) {
        let Some(kind) = signed.decode().map(|d| d.kind) else { return };
        let Some(header) = self.checked(&signed, &kind) else { return };
        let rank = (header.seq, signed.body());
        {
            let mut docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
            let rt = docs.entry(kind.clone()).or_default();
            if let Some(p) = rt.pending.as_mut()
                && p.signed == signed
            {
                if let Some(f) = from
                    && !p.from.contains(&f)
                {
                    p.from.push(f);
                }
                return;
            }
            if rt.best().is_some_and(|b| !better(rank, b)) {
                return;
            }
            rt.pending = Some(Pending {
                signed,
                header,
                from: from.into_iter().collect(),
                fetching: false,
                last_try: None,
            });
        }
        tracing::info!(kind, seq = rank.0, "doc.header");
        self.persist_doc(&kind);
        self.start_doc_fetch(&kind);
    }

    fn persist_doc(&self, kind: &str) {
        let state = {
            let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(rt) = docs.get(kind) else { return };
            DocState {
                kind: kind.to_owned(),
                current: rt.current.as_ref().map(|c| c.signed.clone()),
                pending: rt.pending.as_ref().map(|p| p.signed.clone()),
            }
        };
        let id = self.shared.room.0;
        let db = self.shared.node.inner.db.clone();
        self.spawn(async move {
            let _ = tokio::task::spawn_blocking(move || db.put_doc_state(&id, &state)).await;
        });
    }

    /// Pending documents with a source announcing them, or not tried for a while.
    pub(crate) fn retry_docs(&self) {
        let announced: HashSet<(String, u64, [u8; 32])> = self
            .shared
            .node
            .inner
            .rooms
            .channel_announces(&self.shared.room)
            .into_iter()
            .flat_map(|(_, a, _)| a.docs.into_iter().map(|d| (d.kind, d.seq, d.body)))
            .collect();
        let due: Vec<String> = {
            let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
            docs.iter()
                .filter_map(|(kind, rt)| {
                    let p = rt.pending.as_ref()?;
                    if p.fetching {
                        return None;
                    }
                    let offered = announced.contains(&(kind.clone(), p.header.seq, p.signed.body()));
                    let stale = p.last_try.is_none_or(|t| t.elapsed() >= RETRY_EVERY);
                    let fresh_offer = offered && p.last_try.is_none_or(|t| t.elapsed() >= Duration::from_secs(5));
                    (stale || fresh_offer).then(|| kind.clone())
                })
                .collect()
        };
        for kind in due {
            self.start_doc_fetch(&kind);
        }
    }

    fn start_doc_fetch(&self, kind: &str) {
        {
            let mut docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(p) = docs.get_mut(kind).and_then(|rt| rt.pending.as_mut()) else { return };
            if p.fetching {
                return;
            }
            p.fetching = true;
            p.last_try = Some(Instant::now());
        }
        let this = self.clone();
        let kind = kind.to_owned();
        self.spawn(async move { this.fetch_doc(&kind).await });
    }

    async fn fetch_doc(&self, kind: &str) {
        let Some((signed, header, from)) = ({
            let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
            docs.get(kind)
                .and_then(|rt| rt.pending.as_ref())
                .map(|p| (p.signed.clone(), p.header.clone(), p.from.clone()))
        }) else {
            return;
        };
        let body = signed.body();
        let content = Hash::from_bytes(header.blake3);
        let store = self.main_store_ref();

        // Empty document: no network needed.
        if header.size == 0 && header.blake3 == *blake3::hash(b"").as_bytes() {
            let Ok(temp) = store.add_bytes(Vec::new()).await else {
                let mut docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(p) = docs.get_mut(kind).and_then(|rt| rt.pending.as_mut())
                    && p.signed == signed
                {
                    p.fetching = false;
                }
                return;
            };
            if self.make_current(kind, signed, header, Arc::from([])) {
                self.set_doc_tag(kind).await;
                self.push_announce(true).await;
            }
            drop(temp);
            return;
        }

        // Members announcing exactly this document first, then the relays of the header.
        let mut sources: Vec<EndpointId> = self
            .shared
            .node
            .inner
            .rooms
            .channel_announces(&self.shared.room)
            .into_iter()
            .filter(|(_, a, _)| a.docs.iter().any(|d| d.kind == kind && d.seq == header.seq && d.body == body))
            .map(|(id, _, _)| id)
            .collect();
        for f in from {
            if !sources.contains(&f) && f != self.shared.node.inner.rooms.me() {
                sources.push(f);
            }
        }
        let valid_bytes = |b: &bytes::Bytes| {
            b.len() as u64 == header.size && *blake3::hash(b).as_bytes() == header.blake3
        };
        let mut local_bytes = None;
        if store
            .remote()
            .local_for_request(GetRequest::blob(content))
            .await
            .is_ok_and(|l| l.is_complete())
            && let Ok(b) = store.blobs().get_bytes(content).await
            && valid_bytes(&b)
        {
            local_bytes = Some(b);
        }
        let (bytes, from_net) = match local_bytes {
            Some(b) => (Some(b), false),
            None => {
                let mem = iroh_blobs::store::mem::MemStore::new();
                let token = CancellationToken::new();
                let (ok, raw_mismatch) = match self
                    .fetch_raw(mem.as_ref(), content, header.size, &sources, "doc", &token, &|_, _| {})
                    .await
                {
                    Ok(_) => (true, false),
                    Err(super::blob::FetchErr::Mismatch) => (false, true),
                    Err(_) => (false, false),
                };
                let fetched = if ok {
                    mem.blobs().get_bytes(content).await.ok().filter(valid_bytes)
                } else {
                    None
                };
                if fetched.is_none() {
                    let reason = if ok || raw_mismatch { "content" } else { "no_sources" };
                    tracing::info!(kind, seq = header.seq, reason, sources = sources.len(), "doc.fetch.failed");
                }
                (fetched, true)
            }
        };
        let Some(bytes) = bytes else {
            let mut docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(p) = docs.get_mut(kind).and_then(|rt| rt.pending.as_mut())
                && p.signed == signed
            {
                p.fetching = false;
            }
            return;
        };
        let temp = if from_net {
            match store.add_bytes(bytes.clone()).await {
                Ok(t) => Some(t),
                Err(_) => {
                    let mut docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(p) = docs.get_mut(kind).and_then(|rt| rt.pending.as_mut())
                        && p.signed == signed
                    {
                        p.fetching = false;
                    }
                    return;
                }
            }
        } else {
            None
        };
        if self.make_current(kind, signed, header, Arc::from(bytes.to_vec())) {
            self.set_doc_tag(kind).await;
            self.push_announce(true).await;
        }
        drop(temp);
    }

    /// Installs a checked document as current (if still the best) and notifies.
    pub(crate) fn make_current(&self, kind: &str, signed: SignedDoc, header: DocV1, content: Arc<[u8]>) -> bool {
        let rank = (header.seq, signed.body());
        let (old_content, old_still_doc) = {
            let mut docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
            let rt = docs.entry(kind.to_owned()).or_default();
            if let Some(c) = &rt.current
                && !better(rank, (c.header.seq, c.signed.body()))
            {
                return false;
            }
            if rt.pending.as_ref().is_some_and(|p| p.signed == signed || !better((p.header.seq, p.signed.body()), rank)) {
                rt.pending = None;
            }
            let old = rt.current.take().map(|c| c.header.blake3);
            rt.current = Some(Current { signed, header: header.clone(), content });
            let still = old.is_some_and(|h| {
                docs.values()
                    .any(|r| r.current.as_ref().is_some_and(|c| c.header.blake3 == h))
            });
            (old, still)
        };
        let provider = &self.shared.node.inner.provider;
        provider.provide_blob(Hash::from_bytes(header.blake3), self.shared.room.0, None);
        if let Some(old) = old_content
            && !old_still_doc
        {
            provider.unprovide_doc_blob(&Hash::from_bytes(old), &self.shared.room.0);
        }
        self.persist_doc(kind);
        tracing::info!(kind, seq = header.seq, "doc.new");
        let _ = self.shared.events.send(ChannelEvent::Document { kind: kind.to_owned() });
        true
    }

    /// Whether `hash` is the content of any current document in this channel.
    pub(crate) fn is_current_doc_hash(&self, hash: &Hash) -> bool {
        let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
        docs.values().any(|rt| rt.current.as_ref().is_some_and(|c| c.header.blake3 == *hash.as_bytes()))
    }

    /// Stops serving the document contents (close).
    pub(crate) fn stop_docs(&self) {
        let hashes: Vec<[u8; 32]> = {
            let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
            docs.values().filter_map(|d| d.current.as_ref().map(|c| c.header.blake3)).collect()
        };
        for h in hashes {
            self.shared
                .node
                .inner
                .provider
                .unprovide_doc_blob(&Hash::from_bytes(h), &self.shared.room.0);
        }
    }

    fn main_store_ref(&self) -> iroh_blobs::api::Store {
        self.shared.node.inner.blobs.as_ref().clone()
    }

    /// Sends our `Announce` part to the room (mirror flag, current documents, hashes).
    pub(crate) async fn push_announce(&self, now: bool) {
        let docs: Vec<DocRef> = {
            let docs = self.shared.ext.docs.lock().unwrap_or_else(PoisonError::into_inner);
            let mut list: Vec<DocRef> = docs
                .iter()
                .filter_map(|(kind, rt)| {
                    rt.current.as_ref().map(|c| DocRef {
                        kind: kind.clone(),
                        seq: c.header.seq,
                        body: c.signed.body(),
                        content: c.header.blake3,
                    })
                })
                .collect();
            list.sort_by(|a, b| a.kind.cmp(&b.kind));
            list
        };
        let local = LocalAnnounce {
            mirror: self.shared.ext.mirror.load(std::sync::atomic::Ordering::Relaxed),
            docs,
            hashes: self.provided_hashes(),
        };
        self.shared.node.inner.rooms.set_channel_announce(&self.shared.room, local, now).await;
    }
}
