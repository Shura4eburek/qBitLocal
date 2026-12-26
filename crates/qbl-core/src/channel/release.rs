//! Releases in the cache of a channel: download through the existing share download,
//! atomic copy to the destination, pruning (research R3, R5).

use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use iroh::{EndpointAddr, EndpointId};
use tokio_util::sync::CancellationToken;

use super::{Channel, ChannelError, ChannelResult, Manifest, ReleaseState};
use crate::invite::{InviteV1, MAX_PROVIDERS};
use crate::store::DownloadState;
use crate::{blocking, id_to_hex};

const POLL: Duration = Duration::from_millis(500);
const META_TIMEOUT: Duration = Duration::from_secs(20);
const PART_SUFFIX: &str = ".qbl-part";

/// Progress of [`Channel::download`], at most twice a second.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgress {
    pub version: semver::Version,
    pub downloaded: u64,
    pub total: u64,
    pub bytes_per_sec: u64,
    pub sources: u32,
}

impl Channel {
    fn cache_dir(&self, m: &Manifest) -> PathBuf {
        self.shared
            .node
            .inner
            .data_dir
            .join("channels")
            .join(self.shared.id.hex())
            .join("releases")
            .join(m.version.to_string())
    }

    /// Downloads the archive into the cache, then places a checked copy at `dest` (a file
    /// path). A second call resumes. See contracts/embed-api.md.
    pub async fn download(
        &self,
        manifest: &Manifest,
        dest: &Path,
        progress: impl Fn(DownloadProgress) + Send + Sync + 'static,
    ) -> ChannelResult<PathBuf> {
        if !self.state().known.contains_key(&manifest.id) {
            return Err(ChannelError::BadSignature("unknown manifest"));
        }
        let dest = std::path::absolute(dest)?;
        let token = CancellationToken::new();
        self.shared
            .cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(manifest.collection_root, token.clone());
        let result = async {
            let cached = self.fetch(manifest, Some(&dest), &progress, &token).await?;
            place_copy(&cached, &dest, manifest.blake3).await
        }
        .await;
        self.shared
            .cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&manifest.collection_root);
        result
    }

    /// Stops a running [`Self::download`]; it returns `Err(Cancelled)`, partial data stays.
    pub fn cancel(&self, manifest: &Manifest) {
        if let Some(t) = self
            .shared
            .cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&manifest.collection_root)
        {
            t.cancel();
        }
    }

    /// Seed nodes: downloads a new version into the cache, then prunes old ones.
    pub(crate) async fn auto_download(&self, m: Manifest) {
        let token = self.shared.node.inner.cancel.child_token();
        match self.fetch(&m, None, &|_| {}, &token).await {
            Ok(_) => {}
            Err(ChannelError::DiskFull { needed, available }) => {
                tracing::warn!(needed, available, version = %m.version, "disk.low");
                self.emit_state(&m.version, ReleaseState::Failed("disk full".into()));
            }
            Err(e) => {
                tracing::warn!(version = %m.version, "release download failed: {e}");
                self.emit_state(&m.version, ReleaseState::Failed(e.to_string()));
            }
        }
    }

    /// Re-registers cached releases at open: roots, seeding, interrupted downloads.
    pub(crate) async fn resume_cached(&self) {
        let versions = self.versions();
        for m in versions {
            let root = m.collection_root;
            let rec = self
                .shared
                .node
                .inner
                .db(move |db| db.get_download(&root))
                .await
                .ok()
                .flatten();
            match rec.map(|r| (r.state.clone(), r)) {
                None => {}
                Some((DownloadState::Completed, r)) => self.apply_seed_option(r).await,
                Some(_) if self.shared.opts.auto_download => {
                    let this = self.clone();
                    self.spawn(async move { this.auto_download(m).await });
                }
                Some(_) => {}
            }
        }
        if self.shared.opts.auto_download
            && let Some(latest) = self.latest()
        {
            let root = latest.collection_root;
            let has = self
                .shared
                .node
                .inner
                .db(move |db| db.get_download(&root))
                .await
                .ok()
                .flatten()
                .is_some();
            if !has {
                let this = self.clone();
                self.spawn(async move { this.auto_download(latest).await });
            }
        }
    }

    /// Online members of the channel go into the swarm of every release we hold, so a
    /// resumed download finds seeds that appeared later (research R3).
    pub(crate) async fn feed_swarm(&self, online: &[EndpointId]) {
        if online.is_empty() {
            return;
        }
        let roots: Vec<[u8; 32]> = self.state().known.values().map(|(m, _)| m.collection_root).collect();
        let inner = &self.shared.node.inner;
        for root in roots {
            let active = inner.downloads().contains_key(&root) || inner.swarm.is_seeding(&root);
            if active {
                inner.swarm.add_peers(&root, online.to_vec()).await;
            }
        }
    }

    /// Stops serving the releases of this channel (close of a channel on a shared node
    /// with `seed = false` semantics is handled by the caller).
    pub(crate) async fn stop_serving(&self) {
        if self.shared.own_node {
            return;
        }
        let roots: Vec<[u8; 32]> = self.state().known.values().map(|(m, _)| m.collection_root).collect();
        let inner = &self.shared.node.inner;
        for root in roots {
            if inner.swarm.is_seeding(&root) {
                inner.swarm.leave(&root).await;
            }
        }
    }

    fn invite(&self, m: &Manifest) -> InviteV1 {
        let providers: Vec<EndpointAddr> = self
            .online()
            .into_iter()
            .take(MAX_PROVIDERS)
            .map(EndpointAddr::from)
            .collect();
        InviteV1::new(m.collection_root, m.file_name.clone(), m.size, 1, providers, m.published_at)
    }

    /// Waits until somebody is online, or `Err(NoSources)` after the source timeout.
    async fn wait_sources(
        &self,
        m: &Manifest,
        progress: &(impl Fn(DownloadProgress) + Send + Sync),
        token: &CancellationToken,
        downloaded: u64,
    ) -> ChannelResult<()> {
        let deadline = Instant::now() + self.shared.opts.source_timeout;
        loop {
            if !self.online().is_empty() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(ChannelError::NoSources);
            }
            progress(DownloadProgress {
                version: m.version.clone(),
                downloaded,
                total: m.size,
                bytes_per_sec: 0,
                sources: 0,
            });
            tokio::select! {
                _ = token.cancelled() => return Err(ChannelError::Cancelled),
                _ = tokio::time::sleep(POLL * 2) => {}
            }
        }
    }

    /// The archive in the cache (downloaded and checked by verified streaming).
    async fn fetch(
        &self,
        m: &Manifest,
        dest: Option<&Path>,
        progress: &(impl Fn(DownloadProgress) + Send + Sync),
        token: &CancellationToken,
    ) -> ChannelResult<PathBuf> {
        let node = &self.shared.node;
        let inner = &node.inner;
        let root = m.collection_root;
        let hex = id_to_hex(&root);
        inner.add_channel_root(root);
        let mut rec = inner.db(move |db| db.get_download(&root)).await?;
        if rec.as_ref().is_some_and(|r| r.state == DownloadState::Completed) {
            if let Some(path) = self.cached_file(m).await {
                return Ok(path);
            }
            // The file was deleted from the cache: download it again.
            tracing::warn!(version = %m.version, "cached release is missing, downloading again");
            node.remove_download(&hex, true).await?;
            rec = None;
        }
        let already = rec.as_ref().map_or(0, |r| r.downloaded_bytes);
        if rec.is_none() {
            // The collection must be exactly the archive of the manifest (formats.md, step 6).
            let deadline = Instant::now() + self.shared.opts.source_timeout;
            loop {
                self.wait_sources(m, progress, token, 0).await?;
                let invite = self.invite(m);
                if let Some(files) = node.fetch_files(&invite, META_TIMEOUT).await {
                    let ok = files.len() == 1
                        && *files[0].hash.as_bytes() == m.blake3
                        && files[0].size == m.size;
                    if !ok {
                        tracing::warn!(version = %m.version, "release.rejected reason=collection");
                        return Err(ChannelError::HashMismatch);
                    }
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(ChannelError::NoSources);
                }
                if token.is_cancelled() {
                    return Err(ChannelError::Cancelled);
                }
            }
            self.check_space(m, dest, already).await?;
            let dir = self.cache_dir(m);
            let invite = self.invite(m);
            node.start_download(&invite.encode(), Some(dir), None).await?;
        } else {
            self.check_space(m, dest, already).await?;
            node.resume_download(&hex).await?;
        }
        self.emit_state(&m.version, ReleaseState::Downloading);
        let mut last = (Instant::now(), already);
        let mut idle_since = Instant::now();
        loop {
            tokio::select! {
                _ = token.cancelled() => {
                    let _ = node.pause_download(&hex).await;
                    return Err(ChannelError::Cancelled);
                }
                _ = tokio::time::sleep(POLL) => {}
            }
            let Some(rec) = inner.db(move |db| db.get_download(&root)).await? else {
                return Err(ChannelError::Network("download was removed".into()));
            };
            let live = inner
                .downloads()
                .get(&root)
                .map(|rt| rt.done.load(Ordering::Relaxed))
                .unwrap_or(rec.downloaded_bytes);
            let online = self.online();
            inner.swarm.add_peers(&root, online.clone()).await;
            let elapsed = last.0.elapsed().as_secs_f64().max(0.001);
            let rate = (live.saturating_sub(last.1) as f64 / elapsed) as u64;
            last = (Instant::now(), live);
            if rate > 0 || !online.is_empty() {
                idle_since = Instant::now();
            }
            progress(DownloadProgress {
                version: m.version.clone(),
                downloaded: live.min(m.size),
                total: m.size,
                bytes_per_sec: rate,
                sources: u32::try_from(online.len()).unwrap_or(u32::MAX),
            });
            match rec.state {
                DownloadState::Completed => break,
                DownloadState::Error { reason } => {
                    self.emit_state(&m.version, ReleaseState::Failed(reason.clone()));
                    return Err(ChannelError::Network(reason));
                }
                DownloadState::Paused => {
                    node.resume_download(&hex).await?;
                }
                _ => {}
            }
            if online.is_empty() && idle_since.elapsed() >= self.shared.opts.source_timeout {
                let _ = node.pause_download(&hex).await;
                return Err(ChannelError::NoSources);
            }
        }
        let path = self
            .cached_file(m)
            .await
            .ok_or_else(|| ChannelError::Network("downloaded file is missing".into()))?;
        tracing::info!(version = %m.version, "release.verified");
        self.emit_state(&m.version, ReleaseState::Verified);
        if !self.shared.opts.seed {
            self.stop_seed(&root).await;
        }
        self.prune(Some(root)).await;
        Ok(path)
    }

    async fn cached_file(&self, m: &Manifest) -> Option<PathBuf> {
        let files = self.shared.node.exported_files(&m.collection_root).await;
        files.into_iter().next().filter(|p| p.is_file())
    }

    async fn check_space(&self, m: &Manifest, dest: Option<&Path>, already: u64) -> ChannelResult<()> {
        let inner = &self.shared.node.inner;
        let cache = self.cache_dir(m);
        let mut needed_cache = m.size.saturating_sub(already);
        if let Some(dest) = dest {
            let dest_dir = dest.parent().unwrap_or(dest).to_path_buf();
            if same_volume(&cache, &dest_dir) {
                needed_cache = needed_cache.saturating_add(m.size);
            } else {
                let available = crate::download::free_space(inner, &dest_dir).await?;
                if available < m.size {
                    return Err(ChannelError::DiskFull {
                        needed: m.size,
                        available,
                    });
                }
            }
        }
        let available = crate::download::free_space(inner, &cache).await?;
        if available < needed_cache {
            return Err(ChannelError::DiskFull {
                needed: needed_cache,
                available,
            });
        }
        Ok(())
    }

    /// Makes a cached version follow `ChannelOptions::seed` of this open.
    async fn apply_seed_option(&self, mut rec: crate::store::DownloadRecord) {
        let inner = &self.shared.node.inner;
        if !self.shared.opts.seed {
            if rec.seeding {
                self.stop_seed(&rec.id).await;
            }
            return;
        }
        if rec.seeding || rec.selected.is_some() {
            return;
        }
        rec.seeding = true;
        let saved = rec.clone();
        if inner.db(move |db| db.put_download(&saved)).await.is_ok() {
            self.shared.node.restore_seed(&rec).await;
        }
    }

    /// `seed = false`: stop serving a finished version, also after a restart.
    async fn stop_seed(&self, root: &[u8; 32]) {
        let inner = &self.shared.node.inner;
        inner.provider.remove(root);
        inner.provider.unserve_partial(root);
        let id = *root;
        let _ = inner
            .db(move |db| {
                if let Some(mut r) = db.get_download(&id)? {
                    r.seeding = false;
                    db.put_download(&r)?;
                }
                Ok(())
            })
            .await;
        inner.swarm.leave(root).await;
    }

    /// Keeps the `keep` newest completed versions, removes the rest. `protect` (the
    /// version just fetched, which the caller is about to copy) is never removed.
    pub(crate) async fn prune(&self, protect: Option<[u8; 32]>) {
        let keep = usize::from(self.shared.opts.keep.max(1));
        let node = &self.shared.node;
        let mut cached = Vec::new();
        for m in self.versions() {
            let root = m.collection_root;
            let rec = node.inner.db(move |db| db.get_download(&root)).await.ok().flatten();
            // Unfinished downloads of other versions are not "cached" yet.
            if rec.is_some_and(|r| r.state == DownloadState::Completed) {
                cached.push(m);
            }
        }
        // Two versions may share one archive (same collection root): never remove a root
        // that a kept version still uses.
        let mut kept: Vec<[u8; 32]> = cached.iter().take(keep).map(|m| m.collection_root).collect();
        kept.extend(protect);
        let mut removed = Vec::new();
        for m in cached.into_iter().skip(keep) {
            if kept.contains(&m.collection_root) || removed.contains(&m.collection_root) {
                continue;
            }
            removed.push(m.collection_root);
            let hex = id_to_hex(&m.collection_root);
            if let Err(e) = node.remove_download(&hex, true).await {
                tracing::warn!(version = %m.version, "prune failed: {e}");
                continue;
            }
            let dir = self.cache_dir(&m);
            let _ = blocking(move || {
                let _ = std::fs::remove_dir_all(&dir);
                Ok(())
            })
            .await;
            tracing::info!(version = %m.version, "release.pruned");
            self.emit_state(&m.version, ReleaseState::Pruned);
        }
    }
}

/// Copies `src` to `dest` through `dest.qbl-part`, checks BLAKE3, renames over `dest`.
async fn place_copy(src: &Path, dest: &Path, expected: [u8; 32]) -> ChannelResult<PathBuf> {
    let (src, dest) = (src.to_path_buf(), dest.to_path_buf());
    tokio::task::spawn_blocking(move || {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut part = dest.clone().into_os_string();
        part.push(PART_SUFFIX);
        let part = PathBuf::from(part);
        std::fs::copy(&src, &part)?;
        let hash = {
            let mut h = blake3::Hasher::new();
            h.update_reader(std::fs::File::open(&part)?)?;
            *h.finalize().as_bytes()
        };
        if hash != expected {
            let _ = std::fs::remove_file(&part);
            return Err(ChannelError::HashMismatch);
        }
        std::fs::rename(&part, &dest)?;
        Ok(dest)
    })
    .await
    .map_err(|e| ChannelError::Network(format!("blocking task: {e}")))?
}

/// Whether two paths are on the same volume (existing ancestors are compared).
fn same_volume(a: &Path, b: &Path) -> bool {
    let ancestor = |p: &Path| -> PathBuf {
        let mut p = p.to_path_buf();
        while !p.exists() {
            if !p.pop() {
                break;
            }
        }
        p
    };
    let (a, b) = (ancestor(a), ancestor(b));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(&a), std::fs::metadata(&b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev(),
            _ => true,
        }
    }
    #[cfg(not(unix))]
    {
        let root = |p: &Path| p.components().next().map(|c| c.as_os_str().to_ascii_lowercase());
        root(&a) == root(&b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn copy_is_checked_before_rename() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.bin");
        std::fs::write(&src, b"hello").unwrap();
        let dest = dir.path().join("out").join("app.zip");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, b"old").unwrap();
        let bad = place_copy(&src, &dest, [0; 32]).await;
        assert!(matches!(bad, Err(ChannelError::HashMismatch)));
        assert_eq!(std::fs::read(&dest).unwrap(), b"old", "dest untouched");
        assert!(!dest.with_file_name("app.zip.qbl-part").exists());
        let good = *blake3::hash(b"hello").as_bytes();
        place_copy(&src, &dest, good).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
    }

    #[test]
    fn same_volume_of_one_dir() {
        let dir = tempfile::tempdir().unwrap();
        assert!(same_volume(&dir.path().join("a/b"), &dir.path().join("c")));
    }
}
