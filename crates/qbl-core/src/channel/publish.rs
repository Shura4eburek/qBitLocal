//! Publisher side (research R6): sign and publish a release, wait for the first full copy
//! on another node. `stop_share` is never called for a release.

use std::path::PathBuf;
use std::time::{Duration, Instant};
use crate::room::event::MAX_MANIFEST_BYTES;

/// Room in a manifest for everything but the notes and the build ID.
const NOTES_RESERVE: usize = 1024;

use iroh::EndpointId;
use iroh_blobs::Hash;
use iroh_blobs::format::collection::Collection;

use super::manifest::{ManifestV1, PublisherSecret, SignedManifest};
use super::{Channel, ChannelError, ChannelResult, Manifest};
use crate::now_secs;

const CATCH_UP: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(500);

/// What to publish.
#[derive(Debug, Clone)]
pub struct PublishRequest {
    pub archive: PathBuf,
    pub version: String,
    pub notes: String,
    pub build_id: String,
}

#[derive(Debug, Clone)]
pub enum PublishOutcome {
    /// A new manifest is in the channel.
    Published(Manifest),
    /// The same version with the same archive was already published: serving it again.
    Resumed(Manifest),
}

impl PublishOutcome {
    pub fn manifest(&self) -> &Manifest {
        match self {
            Self::Published(m) | Self::Resumed(m) => m,
        }
    }
}

impl Channel {
    /// Publishes `req` signed with `key` (it must be the key of the channel).
    pub async fn publish(&self, key: &PublisherSecret, req: PublishRequest) -> ChannelResult<PublishOutcome> {
        if key.public() != self.shared.publisher {
            return Err(ChannelError::InvalidPublisherKey);
        }
        let version = semver::Version::parse(req.version.trim())
            .map_err(|e| ChannelError::InvalidManifest(format!("version: {e}")))?;
        // The whole encoded manifest must fit an event (16 KiB): notes take most of it, and
        // a non-ASCII character is 2–4 bytes.
        if req.notes.len() + req.build_id.len() + NOTES_RESERVE > MAX_MANIFEST_BYTES {
            return Err(ChannelError::InvalidManifest(format!(
                "notes: {} bytes, the manifest is limited to {MAX_MANIFEST_BYTES} bytes",
                req.notes.len()
            )));
        }
        // Catch up first: the check of the version must see what the channel already has.
        let _ = self.refresh(CATCH_UP).await;

        let node = &self.shared.node;
        let share = node.create_share(&req.archive).await?;
        if share.file_count != 1 {
            return Err(ChannelError::InvalidManifest("the archive must be one file".into()));
        }
        let collection = Collection::load(Hash::from_bytes(share.id), node.inner.blobs.as_ref())
            .await
            .map_err(|e| ChannelError::InvalidManifest(format!("collection: {e}")))?;
        let (file_name, file_hash) = collection
            .iter()
            .next()
            .map(|(name, hash)| (name.clone(), *hash))
            .ok_or_else(|| ChannelError::InvalidManifest("empty share".into()))?;
        let blake3 = *file_hash.as_bytes();
        node.inner.add_channel_root(share.id);

        if let Some(same) = self.versions().into_iter().find(|m| m.version == version) {
            return if same.blake3 == blake3 && same.collection_root == share.id {
                Ok(PublishOutcome::Resumed(same))
            } else {
                Err(ChannelError::VersionConflict(version.to_string()))
            };
        }
        let id = self.shared.id;
        let last_published = node
            .inner
            .db(move |db| Ok(db.get_channel(&id.0)?.and_then(|r| r.last_published)))
            .await?
            .and_then(|v| semver::Version::parse(&v).ok());
        let latest = self.latest().map(|m| m.version);
        for bound in [latest, last_published].into_iter().flatten() {
            if version <= bound {
                return Err(ChannelError::VersionNotGreater {
                    version: version.to_string(),
                    latest: bound.to_string(),
                });
            }
        }

        let m = ManifestV1 {
            channel: self.shared.topic,
            version: version.to_string(),
            build_id: req.build_id,
            file_name,
            size: share.total_size,
            blake3,
            collection_root: share.id,
            notes: req.notes,
            published_at: now_secs(),
        };
        if !m.validate() {
            return Err(ChannelError::InvalidManifest("field limits (data-model.md)".into()));
        }
        let signed = SignedManifest::sign(key, &m);
        if signed.payload.len() > MAX_MANIFEST_BYTES {
            return Err(ChannelError::InvalidManifest(format!(
                "the manifest takes {} bytes, the limit is {MAX_MANIFEST_BYTES}",
                signed.payload.len()
            )));
        }
        let mid = signed.id();
        node.inner
            .rooms
            .publish_release(&self.shared.room, signed.clone())
            .await?;
        self.on_manifest(signed, true);
        let text = version.to_string();
        node.inner
            .db(move |db| {
                if let Some(mut r) = db.get_channel(&id.0)? {
                    r.last_published = Some(text);
                    db.put_channel(&r)?;
                }
                Ok(())
            })
            .await?;
        let published = self
            .versions()
            .into_iter()
            .find(|v| v.id == mid)
            .ok_or_else(|| ChannelError::InvalidManifest("published manifest was rejected".into()))?;
        tracing::info!(version = %published.version, "release.published");
        Ok(PublishOutcome::Published(published))
    }

    /// Waits until another node announces the complete archive; `None` = no limit.
    pub async fn wait_replicated(&self, m: &Manifest, timeout: Option<Duration>) -> ChannelResult<EndpointId> {
        let started = Instant::now();
        let swarm = &self.shared.node.inner.swarm;
        let me = self.shared.node.endpoint_id();
        loop {
            let mut peers = swarm.providers(&m.collection_root);
            peers.extend(self.online());
            for p in peers {
                if p != me && swarm.have_of(&m.collection_root, &p).is_some_and(|h| h >= m.size) {
                    return Ok(p);
                }
            }
            if timeout.is_some_and(|t| started.elapsed() >= t) {
                return Err(ChannelError::NoSources);
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// How much of the archive of `m` each other member announced (bytes), for upload
    /// progress while [`Self::wait_replicated`] runs.
    pub fn replication(&self, m: &Manifest) -> Vec<(EndpointId, u64)> {
        let swarm = &self.shared.node.inner.swarm;
        let me = self.shared.node.endpoint_id();
        let mut peers = swarm.providers(&m.collection_root);
        peers.extend(self.online());
        peers.sort();
        peers.dedup();
        peers
            .into_iter()
            .filter(|p| *p != me)
            .filter_map(|p| swarm.have_of(&m.collection_root, &p).map(|h| (p, h.min(m.size))))
            .collect()
    }

    /// Endpoints that hold the complete archive of `m` (for `qbl-publish status`).
    pub fn replicas(&self, m: &Manifest) -> Vec<EndpointId> {
        let swarm = &self.shared.node.inner.swarm;
        swarm
            .providers(&m.collection_root)
            .into_iter()
            .filter(|p| swarm.have_of(&m.collection_root, p).is_some_and(|h| h >= m.size))
            .collect()
    }
}

/// Result of [`Channel::publish_doc`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocOutcome {
    pub kind: String,
    pub seq: u64,
    pub size: u64,
    pub blake3: Hash,
    /// `false` = the same content under the same seq was already published (served again).
    pub published: bool,
}

impl Channel {
    /// Publishes `content` as the document `kind` (specs/003-channel-docs-blobs research R9).
    /// `seq = None` = one above the highest known (channel and this PC); an explicit `seq`
    /// below it, or equal with other content, is `SeqNotGreater`.
    pub async fn publish_doc(
        &self,
        key: &PublisherSecret,
        kind: &str,
        content: Vec<u8>,
        seq: Option<u64>,
    ) -> ChannelResult<DocOutcome> {
        use super::doc::{DocV1, MAX_DOC_BYTES, SignedDoc, valid_kind};
        if key.public() != self.shared.publisher {
            return Err(ChannelError::InvalidPublisherKey);
        }
        if !valid_kind(kind) {
            return Err(ChannelError::InvalidKind);
        }
        let size = content.len() as u64;
        if size > MAX_DOC_BYTES {
            return Err(ChannelError::DocTooLarge { size });
        }
        let blake3 = *blake3::hash(&content).as_bytes();
        let id = self.shared.room.0;
        let k = kind.to_owned();
        let db = self.shared.node.inner.db.clone();
        let local_seq = tokio::task::spawn_blocking(move || db.get_pub_doc_seq(&id, &k))
            .await
            .map_err(|e| ChannelError::Network(e.to_string()))?
            .map_err(ChannelError::from)?;
        let known = self.known_doc_seq(kind);
        let latest = known.map(|(s, _, _)| s).max(local_seq);
        let seq = match (seq, latest) {
            (None, None) => 1,
            (None, Some(l)) => l.checked_add(1).ok_or_else(|| ChannelError::InvalidManifest("seq overflow".into()))?,
            (Some(s), Some(l)) if s < l => {
                return Err(ChannelError::SeqNotGreater { kind: kind.into(), seq: s, latest: l });
            }
            (Some(s), _) => s,
        };
        let header = DocV1 { channel: self.shared.topic, kind: kind.into(), seq, size, blake3 };
        let signed = SignedDoc::sign(key, &header);
        let store = self.shared.node.inner.blobs.as_ref().clone();
        if let Some((s, body, _)) = known
            && s == seq
        {
            if body == signed.body() {
                if !self.has_current_doc(kind, seq, body) {
                    let temp = store
                        .add_bytes(content.clone())
                        .await
                        .map_err(|e| ChannelError::Network(format!("store: {e}")))?;
                    self.make_current(kind, signed, header, std::sync::Arc::from(content));
                    self.set_doc_tag(kind).await;
                    drop(temp);
                    let k = kind.to_owned();
                    let db = self.shared.node.inner.db.clone();
                    let _ = tokio::task::spawn_blocking(move || db.put_pub_doc_seq(&id, &k, seq)).await;
                }
                self.push_announce(true).await;
                return Ok(DocOutcome { kind: kind.into(), seq, size, blake3: Hash::from_bytes(blake3), published: false });
            }
            return Err(ChannelError::SeqNotGreater { kind: kind.into(), seq, latest: s });
        }
        if latest == Some(seq) && known.is_none() {
            // Published from this PC before, but the channel does not know it: same seq
            // is only allowed with the same content, which we cannot check offline.
            return Err(ChannelError::SeqNotGreater { kind: kind.into(), seq, latest: seq });
        }
        let temp = store
            .add_bytes(content.clone())
            .await
            .map_err(|e| ChannelError::Network(format!("store: {e}")))?;
        let hash = Hash::from_bytes(blake3);
        let had_doc = self.is_current_doc_hash(&hash);
        // Make the bytes servable before the header goes out; roll back if publishing fails.
        self.shared
            .node
            .inner
            .provider
            .provide_blob(hash, self.shared.room.0, None);
        if let Err(e) = self
            .shared
            .node
            .inner
            .rooms
            .publish_doc(&self.shared.room, kind.to_owned(), signed.clone())
            .await
        {
            if !had_doc {
                self.shared
                    .node
                    .inner
                    .provider
                    .unprovide_doc_blob(&hash, &self.shared.room.0);
            }
            return Err(e.into());
        }
        self.make_current(kind, signed, header, std::sync::Arc::from(content));
        self.set_doc_tag(kind).await;
        drop(temp);
        let k = kind.to_owned();
        let db = self.shared.node.inner.db.clone();
        let _ = tokio::task::spawn_blocking(move || db.put_pub_doc_seq(&id, &k, seq)).await;
        self.push_announce(true).await;
        tracing::info!(kind, seq, size, "doc.published");
        Ok(DocOutcome { kind: kind.into(), seq, size, blake3: hash, published: true })
    }

    /// Waits until another member announces the current document `kind` at `seq` (it has
    /// the content, checked). `timeout = None` waits forever.
    pub async fn wait_doc_replicated(&self, kind: &str, seq: u64, timeout: Option<Duration>) -> ChannelResult<EndpointId> {
        let started = Instant::now();
        let body = self.known_doc_seq(kind).filter(|(s, _, _)| *s == seq).map(|(_, b, _)| b);
        loop {
            for (id, a, _) in self.shared.node.inner.rooms.channel_announces(&self.shared.room) {
                if a.docs.iter().any(|d| d.kind == kind && d.seq == seq && body.is_none_or(|b| b == d.body)) {
                    return Ok(id);
                }
            }
            if timeout.is_some_and(|t| started.elapsed() >= t) {
                return Err(ChannelError::NoSources);
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Whether this PC has published the kind before (local record).
    pub async fn published_doc_seq(&self, kind: &str) -> bool {
        let id = self.shared.room.0;
        let k = kind.to_owned();
        let db = self.shared.node.inner.db.clone();
        tokio::task::spawn_blocking(move || db.get_pub_doc_seq(&id, &k))
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
            .is_some()
    }

    /// Online members that announce the current document `kind` at `seq`.
    pub fn doc_holders(&self, kind: &str, seq: u64) -> Vec<EndpointId> {
        let body = self.known_doc_seq(kind).filter(|(s, _, _)| *s == seq).map(|(_, b, _)| b);
        self.shared
            .node
            .inner
            .rooms
            .channel_announces(&self.shared.room)
            .into_iter()
            .filter(|(_, a, _)| a.docs.iter().any(|d| d.kind == kind && d.seq == seq && body.is_none_or(|b| b == d.body)))
            .map(|(id, _, _)| id)
            .collect()
    }
}

impl Channel {
    /// Test hook: signs and broadcasts a document with any `seq` (no checks), after putting
    /// its content in the store and serving it.
    #[doc(hidden)]
    pub async fn debug_publish_doc(&self, key: &PublisherSecret, kind: &str, content: Vec<u8>, seq: u64, lamport: u64) {
        use super::doc::{DocV1, SignedDoc};
        let blake3 = *blake3::hash(&content).as_bytes();
        let header = DocV1 { channel: self.shared.topic, kind: kind.into(), seq, size: content.len() as u64, blake3 };
        self.debug_serve_content(content).await;
        self.debug_broadcast_doc(kind, SignedDoc::sign(key, &header), lamport).await;
    }

    /// Test hook: puts bytes in the store and serves them to the channel.
    #[doc(hidden)]
    pub async fn debug_serve_content(&self, content: Vec<u8>) {
        let hash = Hash::new(&content);
        let store = self.shared.node.inner.blobs.as_ref().clone();
        let _ = store
            .add_bytes(content)
            .with_named_tag(format!("qbl/debug/{}", hash.to_hex()))
            .await;
        self.shared.node.inner.provider.provide_blob(hash, self.shared.room.0, None);
    }

    /// Test hook: broadcasts any document header, unchecked.
    #[doc(hidden)]
    pub async fn debug_broadcast_doc(&self, kind: &str, doc: super::doc::SignedDoc, lamport: u64) {
        self.shared
            .node
            .inner
            .rooms
            .debug_broadcast_doc(&self.shared.room, kind.into(), doc, lamport)
            .await;
    }

    /// Test hook: `Document` events in the channel log.
    #[doc(hidden)]
    pub fn debug_doc_events(&self) -> usize {
        self.shared.node.inner.rooms.debug_doc_events(&self.shared.room)
    }

    /// Test hook: stop sending `Announce` (behave like a 002 member).
    #[doc(hidden)]
    pub fn debug_mute_announce(&self) {
        self.shared.node.inner.rooms.debug_mute_announce(&self.shared.room);
    }

    /// Test hook: unexpired announcements of the others (endpoint, mirror, hash count known).
    #[doc(hidden)]
    pub fn debug_announcers(&self) -> Vec<(EndpointId, bool)> {
        self.shared
            .node
            .inner
            .rooms
            .channel_announces(&self.shared.room)
            .into_iter()
            .map(|(id, a, _)| (id, a.mirror))
            .collect()
    }

    /// Test hook: sets the expiry time of presence and announcements for this channel.
    #[doc(hidden)]
    pub fn debug_set_presence_ttl(&self, ttl: Duration) {
        self.shared.node.inner.rooms.debug_set_presence_ttl(&self.shared.room, ttl);
    }

    /// Test hook: whether a member announces `hash` (exactly or by the Bloom filter).
    #[doc(hidden)]
    pub fn debug_announced(&self, hash: &Hash) -> Vec<EndpointId> {
        let (mut m, p) = self.holders(hash);
        m.extend(p);
        m
    }
}
