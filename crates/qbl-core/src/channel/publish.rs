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
