//! Files by hash in a channel (specs/003-channel-docs-blobs research R4, R5, R7).
//!
//! `fetch_blob` tries the sources in tiers: mirrors that announce the hash, then the other
//! members that announce it (one source at a time, the next one resumes from what is
//! already there), then the fallback URLs. The result is placed at `dest` atomically after
//! a BLAKE3 check. `provide` / `provide_all` import the files of a directory by reference
//! and serve them to the online members of the channel.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

use iroh::EndpointId;
use iroh_blobs::api::Store as BlobStore;
use iroh_blobs::api::blobs::{AddPathOptions, ExportMode, ExportOptions};
use iroh_blobs::api::remote::GetProgressItem;
use iroh_blobs::get::GetError;
use iroh_blobs::get::fsm::DecodeError;
use iroh_blobs::api::proto::{AddProgressItem, ImportMode};
use iroh_blobs::protocol::GetRequest;
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::{BlobFormat, Hash, HashAndFormat};
use n0_future::StreamExt;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::http::{UrlErr, fetch_url};
use super::{Channel, ChannelError, ChannelResult};
use crate::store::BlobFileRecord;

/// Connect timeout for a single blob source.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A source that sends nothing for this long is left for the next one.
const SOURCE_IDLE: Duration = Duration::from_secs(30);
/// Pause before the one retry of a source that refused us (it may not see us online yet).
const RETRY_AFTER: Duration = Duration::from_secs(2);
/// Default interval of the re-scan of provided directories.
pub const RESCAN_EVERY: Duration = Duration::from_secs(60);
const PART_SUFFIX: &str = ".qbl-part";
const STORE_PREFIX: &str = ".qbl-blob-";
/// Announce at most this often while a directory is being hashed.
const ANNOUNCE_GAP: Duration = Duration::from_secs(5);

/// Progress of [`Channel::fetch_blob`].
#[derive(Debug, Clone)]
pub struct BlobProgress {
    pub hash: Hash,
    pub downloaded: u64,
    pub total: u64,
    pub bytes_per_sec: u64,
    pub source: BlobSource,
}

/// Where the bytes come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobSource {
    Local,
    Mirror(EndpointId),
    Peer(EndpointId),
    Url(String),
}

/// Result of [`Channel::provide`] / [`Channel::provide_all`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProvideReport {
    /// Files served.
    pub files: u32,
    pub bytes: u64,
    /// Files whose hash is not in the requested set.
    pub skipped: u32,
}

/// A provided directory.
pub(crate) struct DirState {
    /// `None` = every file (mirror).
    filter: Option<HashSet<Hash>>,
    /// path → (hash, size, mtime_ns).
    files: HashMap<PathBuf, (Hash, u64, u128)>,
    task: Option<JoinHandle<()>>,
}

pub(crate) enum FetchErr {
    NoSources,
    /// At least one source sent bytes that failed Bao hash verification.
    Mismatch,
    Cancelled,
}

fn is_hash_mismatch(err: &GetError) -> bool {
    matches!(
        err,
        GetError::Decode {
            source: DecodeError::ParentHashMismatch { .. } | DecodeError::LeafHashMismatch { .. },
            ..
        }
    )
}

/// Bytes per second over the whole transfer.
struct Meter {
    started: Instant,
    base: u64,
}

impl Meter {
    fn new(base: u64) -> Self {
        Self { started: Instant::now(), base }
    }
    fn rate(&self, done: u64) -> u64 {
        let secs = self.started.elapsed().as_secs_f64();
        if secs < 0.2 {
            return 0;
        }
        (done.saturating_sub(self.base) as f64 / secs) as u64
    }
}

fn part_path(dest: &Path) -> PathBuf {
    let mut p = dest.as_os_str().to_owned();
    p.push(PART_SUFFIX);
    PathBuf::from(p)
}

fn mtime_ns(md: &std::fs::Metadata) -> u128 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or_default()
}

fn file_hash(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut h = blake3::Hasher::new();
    h.update_reader(std::fs::File::open(path)?)?;
    Ok(*h.finalize().as_bytes())
}

/// `true` if `path` has exactly `size` bytes with `hash`.
async fn matches(path: &Path, size: u64, hash: Hash) -> bool {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == size)
            && file_hash(&path).is_ok_and(|h| h == *hash.as_bytes())
    })
    .await
    .unwrap_or(false)
}

fn io(e: impl std::fmt::Display) -> ChannelError {
    ChannelError::Io(std::io::Error::other(e.to_string()))
}

/// Files of `dir`, recursively; symbolic links, junctions escaping `dir`, cycles, and our
/// own temporary files are skipped.
fn walk(dir: &Path) -> std::io::Result<Vec<(PathBuf, u64, u128)>> {
    let root = std::fs::canonicalize(dir)?;
    let mut visited = HashSet::from([root.clone()]);
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), root.clone())];
    while let Some((d, cur_canon)) = stack.pop() {
        let rd = match std::fs::read_dir(&d) {
            Ok(rd) => rd,
            Err(e) if cur_canon == root => return Err(e),
            Err(e) => {
                tracing::warn!(dir = %d.display(), "blobs.walk skipped dir: {e}");
                continue;
            }
        };
        for entry in rd {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let Ok(md) = path.symlink_metadata() else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            if md.file_type().is_symlink() || name.ends_with(PART_SUFFIX) || name.starts_with(STORE_PREFIX) {
                continue;
            }
            let Ok(canon) = std::fs::canonicalize(&path) else { continue };
            if !canon.starts_with(&root) || canon != cur_canon.join(entry.file_name()) {
                continue;
            }
            if md.is_dir() {
                if visited.insert(canon.clone()) {
                    stack.push((path, canon));
                }
            } else if md.is_file() {
                out.push((path, md.len(), mtime_ns(&md)));
            }
        }
    }
    out.sort();
    Ok(out)
}

impl Channel {
    fn main_store(&self) -> BlobStore {
        self.shared.node.inner.blobs.as_ref().clone()
    }

    /// Members announcing `hash`: (mirrors, others), freshest announcement first.
    pub(crate) fn holders(&self, hash: &Hash) -> (Vec<EndpointId>, Vec<EndpointId>) {
        let mut list = self.shared.node.inner.rooms.channel_announces(&self.shared.room);
        list.retain(|(_, a, _)| a.have.contains(hash));
        list.sort_by_key(|(_, _, seen)| std::cmp::Reverse(*seen));
        let (m, p): (Vec<_>, Vec<_>) = list.into_iter().partition(|(_, a, _)| a.mirror);
        (m.into_iter().map(|x| x.0).collect(), p.into_iter().map(|x| x.0).collect())
    }

    /// Fetches the raw blob `hash` into `store` from `sources`, one at a time; the next
    /// source resumes from the verified part already stored. Returns the source that
    /// completed it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn fetch_raw(
        &self,
        store: &BlobStore,
        hash: Hash,
        max_size: u64,
        sources: &[EndpointId],
        source_kind: &'static str,
        token: &CancellationToken,
        on_progress: &(dyn Fn(u64, EndpointId) + Send + Sync),
    ) -> Result<EndpointId, FetchErr> {
        let endpoint = self.shared.node.inner.endpoint.clone();
        let request = GetRequest::blob(hash);
        // Allow small Bao framing overhead while capping malicious oversized responses.
        let limit = max_size.saturating_add(max_size / 32).saturating_add(64 * 1024);
        let mut mismatch = false;
        for &peer in sources {
            for attempt in 0..2 {
                if token.is_cancelled() {
                    return Err(FetchErr::Cancelled);
                }
                let Ok(local) = store.remote().local_for_request(request.clone()).await else {
                    break;
                };
                if local.is_complete() {
                    return Ok(peer);
                }
                let before = local.local_bytes();
                let missing = local.missing();
                let conn = tokio::select! {
                    _ = token.cancelled() => return Err(FetchErr::Cancelled),
                    res = tokio::time::timeout(CONNECT_TIMEOUT, endpoint.connect(peer, iroh_blobs::ALPN)) => match res {
                        Ok(Ok(c)) => c,
                        Ok(Err(e)) => {
                            tracing::debug!(%peer, "blob connect: {e}");
                            break;
                        }
                        Err(_) => {
                            tracing::debug!(%peer, "blob connect timeout");
                            break;
                        }
                    }
                };
                let mut bad_data = false;
                {
                    let stream = store.remote().execute_get(conn.clone(), missing).stream();
                    tokio::pin!(stream);
                    loop {
                        let item = tokio::select! {
                            _ = token.cancelled() => {
                                conn.close(0u32.into(), b"cancelled");
                                return Err(FetchErr::Cancelled);
                            }
                            item = tokio::time::timeout(SOURCE_IDLE, stream.next()) => item,
                        };
                        match item {
                            Err(_) => {
                                tracing::debug!(%peer, "blob source idle");
                                break;
                            }
                            Ok(None) | Ok(Some(GetProgressItem::Done(_))) => break,
                            Ok(Some(GetProgressItem::Progress(x))) => {
                                let total = before.saturating_add(x);
                                if total > limit {
                                    bad_data = true;
                                    mismatch = true;
                                    conn.close(0u32.into(), b"oversized");
                                    break;
                                }
                                on_progress(total, peer);
                            }
                            Ok(Some(GetProgressItem::Error(e))) => {
                                if is_hash_mismatch(&e) {
                                    bad_data = true;
                                    mismatch = true;
                                }
                                tracing::debug!(%peer, "blob source error: {e}");
                                break;
                            }
                        }
                    }
                }
                conn.close(0u32.into(), b"done");
                if is_complete(store, &request).await {
                    return Ok(peer);
                }
                if bad_data {
                    tracing::warn!(%hash, source = source_kind, %peer, "blob.mismatch");
                    break;
                }
                let progressed = local_bytes(store, &request).await > before;
                if attempt == 0 && !progressed {
                    // It may not see us online yet: tell it, then ask once more (R4).
                    self.shared.node.inner.rooms.announce_now(&self.shared.room).await;
                    tokio::select! {
                        _ = token.cancelled() => return Err(FetchErr::Cancelled),
                        _ = tokio::time::sleep(RETRY_AFTER) => {}
                    }
                } else {
                    break;
                }
            }
        }
        Err(if mismatch { FetchErr::Mismatch } else { FetchErr::NoSources })
    }

    /// Downloads the file `hash` of `size` bytes to `dest` (a file path): mirrors, then
    /// members, then `fallback_urls`. See contracts/embed-api.md.
    pub async fn fetch_blob(
        &self,
        hash: Hash,
        size: u64,
        dest: &Path,
        progress: impl Fn(BlobProgress) + Send + Sync + 'static,
        fallback_urls: &[String],
    ) -> ChannelResult<PathBuf> {
        let dest = std::path::absolute(dest)?;
        let local = |p: &dyn Fn(BlobProgress)| {
            p(BlobProgress { hash, downloaded: size, total: size, bytes_per_sec: 0, source: BlobSource::Local })
        };
        if matches(&dest, size, hash).await {
            local(&progress);
            return Ok(dest);
        }
        // Calls for the same hash run one after the other: the second one finds the file.
        let entry = {
            let mut map = self.shared.ext.inflight.lock().unwrap_or_else(PoisonError::into_inner);
            map.entry(hash)
                .or_insert_with(|| Arc::new((tokio::sync::Mutex::new(()), CancellationToken::new())))
                .clone()
        };
        let guard = entry.0.lock().await;
        let result = if entry.1.is_cancelled() {
            Err(ChannelError::Cancelled)
        } else if matches(&dest, size, hash).await {
            if entry.1.is_cancelled() {
                Err(ChannelError::Cancelled)
            } else {
                local(&progress);
                Ok(dest)
            }
        } else {
            self.fetch_blob_inner(hash, size, &dest, &progress, fallback_urls, &entry.1).await
        };
        drop(guard);
        {
            let mut map = self.shared.ext.inflight.lock().unwrap_or_else(PoisonError::into_inner);
            if map.get(&hash).is_some_and(|e| Arc::ptr_eq(e, &entry) && Arc::strong_count(e) == 2) {
                map.remove(&hash);
            }
        }
        if let Err(e) = &result {
            tracing::info!(%hash, error = %e, "blob.fetch.failed");
        }
        result
    }

    async fn fetch_blob_inner(
        &self,
        hash: Hash,
        size: u64,
        dest: &Path,
        progress: &(dyn Fn(BlobProgress) + Send + Sync),
        urls: &[String],
        token: &CancellationToken,
    ) -> ChannelResult<PathBuf> {
        let parent = dest.parent().ok_or_else(|| io("destination has no parent"))?.to_path_buf();
        tokio::fs::create_dir_all(&parent).await?;
        let needed = size.saturating_add(size / 10);
        let available = crate::download::free_space(&self.shared.node.inner, &parent).await?;
        if available < needed {
            return Err(ChannelError::DiskFull { needed, available });
        }
        let part = part_path(dest);
        if size == 0 && hash == Hash::new(b"") {
            tokio::fs::write(&part, b"").await?;
            rename_part(&part, dest).await?;
            progress(BlobProgress { hash, downloaded: 0, total: 0, bytes_per_sec: 0, source: BlobSource::Local });
            return Ok(dest.to_path_buf());
        }
        // Already in the node store (a document, a provided file). A stale TryReference
        // entry falls through to the network instead of failing the fetch.
        let main = self.main_store();
        if is_complete(&main, &GetRequest::blob(hash)).await {
            match export_from_main(&main, hash, size, &part, dest).await {
                Ok(()) => {
                    progress(BlobProgress { hash, downloaded: size, total: size, bytes_per_sec: 0, source: BlobSource::Local });
                    return Ok(dest.to_path_buf());
                }
                Err(ChannelError::HashMismatch) => return Err(ChannelError::HashMismatch),
                Err(e) => {
                    tracing::warn!(%hash, "stale local blob, trying network: {e}");
                }
            }
        }
        let mut bad = false;
        let (mirrors, peers) = self.holders(&hash);
        if !mirrors.is_empty() || !peers.is_empty() {
            let dir = parent.join(format!("{STORE_PREFIX}{}", &hash.to_hex()[..16]));
            let store = FsStore::load(&dir).await.map_err(io)?;
            let result = async {
                let meter = Meter::new(0);
                for (tier, list) in [(true, mirrors), (false, peers)] {
                    if list.is_empty() {
                        continue;
                    }
                    let report = |n: u64, peer: EndpointId| {
                        let source = if tier { BlobSource::Mirror(peer) } else { BlobSource::Peer(peer) };
                        let done = n.min(size);
                        progress(BlobProgress { hash, downloaded: done, total: size, bytes_per_sec: meter.rate(done), source });
                    };
                    let source_kind = if tier { "mirror" } else { "peer" };
                    match self.fetch_raw(store.as_ref(), hash, size, &list, source_kind, token, &report).await {
                        Ok(peer) => {
                            // A mismatch here means a wrong `size` (the blob itself is
                            // verified by construction); the URLs may still have the file.
                            match export_checked(store.as_ref(), hash, size, &part, dest).await {
                                Ok(()) => {
                                    tracing::info!(%hash, source = source_kind, %peer, "blob.fetch");
                                    return Ok(Some(()));
                                }
                                Err(ChannelError::HashMismatch) => {
                                    tracing::warn!(%hash, source = source_kind, %peer, "blob.mismatch");
                                    return Err(ChannelError::HashMismatch);
                                }
                                Err(e) => return Err(e),
                            }
                        }
                        Err(FetchErr::Cancelled) => return Err(ChannelError::Cancelled),
                        Err(FetchErr::Mismatch) => bad = true,
                        Err(FetchErr::NoSources) => {}
                    }
                }
                Ok(None)
            }
            .await;
            let _ = store.shutdown().await;
            drop(store);
            if tokio::fs::remove_dir_all(&dir).await.is_err() {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let _ = tokio::fs::remove_dir_all(&dir).await;
            }
            match result {
                Ok(Some(())) => return Ok(dest.to_path_buf()),
                Ok(None) => {}
                Err(ChannelError::HashMismatch) => bad = true,
                Err(e) => return Err(e),
            }
        }
        for url in urls {
            let meter = Meter::new(0);
            let report = |n: u64| {
                progress(BlobProgress {
                    hash,
                    downloaded: n,
                    total: size,
                    bytes_per_sec: meter.rate(n),
                    source: BlobSource::Url(url.clone()),
                });
            };
            match fetch_url(url, size, *hash.as_bytes(), &part, token, &report).await {
                Ok(()) => {
                    rename_part(&part, dest).await?;
                    tracing::info!(%hash, source = "url", "blob.fetch");
                    return Ok(dest.to_path_buf());
                }
                Err(UrlErr::Mismatch) => {
                    tracing::warn!(%hash, source = "url", url, "blob.mismatch");
                    bad = true;
                }
                Err(UrlErr::Cancelled) => return Err(ChannelError::Cancelled),
                Err(UrlErr::Io(e)) => return Err(ChannelError::Io(e)),
                Err(UrlErr::Failed(e)) => tracing::info!(url, "blob url failed: {e}"),
            }
        }
        Err(if bad { ChannelError::HashMismatch } else { ChannelError::NoSources })
    }

    /// Stops a running [`Self::fetch_blob`] of `hash`: it returns `Err(Cancelled)` and
    /// leaves no temporary files.
    pub fn cancel_blob(&self, hash: Hash) {
        if let Some(entry) = self.shared.ext.inflight.lock().unwrap_or_else(PoisonError::into_inner).get(&hash) {
            entry.1.cancel();
        }
    }

    pub(crate) fn cancel_all_blobs(&self) {
        for entry in self.shared.ext.inflight.lock().unwrap_or_else(PoisonError::into_inner).values() {
            entry.1.cancel();
        }
    }

    /// Serves the files of `dir` (recursively) whose BLAKE3 is in `hashes`; replaces the
    /// earlier set of this directory.
    pub async fn provide(&self, hashes: &[Hash], dir: &Path) -> ChannelResult<ProvideReport> {
        self.provide_dir(dir, Some(hashes.iter().copied().collect())).await
    }

    /// Serves every file of `dir` (mirror of a seed node).
    pub async fn provide_all(&self, dir: &Path) -> ChannelResult<ProvideReport> {
        self.provide_dir(dir, None).await
    }

    /// Stops serving `dir`.
    pub async fn unprovide(&self, dir: &Path) {
        let Ok(dir) = std::path::absolute(dir) else { return };
        let old = self.shared.ext.dirs.lock().unwrap_or_else(PoisonError::into_inner).remove(&dir);
        if let Some(mut old) = old {
            if let Some(t) = old.task.take() {
                t.abort();
                let _ = t.await;
            }
            let _guard = self.shared.ext.dir_ops.lock().await;
            let room = self.shared.room.0;
            for (path, (hash, _, _)) in &old.files {
                let key = path.to_string_lossy().into_owned();
                let db = self.shared.node.inner.db.clone();
                let _ = tokio::task::spawn_blocking(move || db.delete_blob_file(&room, &key)).await;
                self.release_hash(hash).await;
            }
        }
        self.push_announce(true).await;
    }

    async fn provide_dir(&self, dir: &Path, filter: Option<HashSet<Hash>>) -> ChannelResult<ProvideReport> {
        let dir = std::path::absolute(dir)?;
        if !tokio::fs::metadata(&dir).await.map(|m| m.is_dir()).unwrap_or(false) {
            return Err(ChannelError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("not a directory: {}", dir.display()),
            )));
        }
        let old_task = self
            .shared
            .ext
            .dirs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&dir)
            .and_then(|d| d.task.take());
        if let Some(t) = old_task {
            t.abort();
            let _ = t.await;
        }
        let report = {
            let _guard = self.shared.ext.dir_ops.lock().await;
            let old = self.shared.ext.dirs.lock().unwrap_or_else(PoisonError::into_inner).insert(
                dir.clone(),
                DirState { filter: filter.clone(), files: HashMap::new(), task: None },
            );
            if let Some(old) = old {
                // Keep the hashes of the earlier scan: `scan_locked` drops what is no longer served.
                if let Some(d) = self.shared.ext.dirs.lock().unwrap_or_else(PoisonError::into_inner).get_mut(&dir) {
                    d.files = old.files;
                }
            }
            self.scan_locked(&dir).await?
        };
        let this = self.clone();
        let every = self.shared.opts.rescan_every;
        let scan_dir = dir.clone();
        let task = tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            tick.tick().await;
            loop {
                tick.tick().await;
                if let Err(e) = this.scan(&scan_dir).await {
                    tracing::warn!(dir = %scan_dir.display(), "blobs.scan failed: {e}");
                }
            }
        });
        match self.shared.ext.dirs.lock().unwrap_or_else(PoisonError::into_inner).get_mut(&dir) {
            Some(d) => d.task = Some(task),
            None => task.abort(),
        }
        Ok(report)
    }

    /// One pass over a provided directory: hashes new/changed files (cache by size and
    /// mtime), imports matching ones by reference, drops removed ones, announces.
    pub(crate) async fn scan(&self, dir: &Path) -> ChannelResult<ProvideReport> {
        let _guard = self.shared.ext.dir_ops.lock().await;
        self.scan_locked(dir).await
    }

    async fn scan_locked(&self, dir: &Path) -> ChannelResult<ProvideReport> {
        let Some(filter) = self
            .shared
            .ext
            .dirs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(dir)
            .map(|d| d.filter.clone())
        else {
            return Ok(ProvideReport::default());
        };
        let d = dir.to_path_buf();
        let found = tokio::task::spawn_blocking(move || walk(&d)).await.map_err(io)??;
        let known: HashMap<PathBuf, (Hash, u64, u128)> = self
            .shared
            .ext
            .dirs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(dir)
            .map(|d| d.files.clone())
            .unwrap_or_default();
        let room = self.shared.room.0;
        let (mut added, mut removed) = (0u32, 0u32);
        let mut report = ProvideReport::default();
        let mut files = HashMap::new();
        let mut found_paths = HashSet::new();
        let mut last_announce = Instant::now();
        let store = self.main_store();
        let mut stale = Vec::new();
        for (path, size, mtime) in found {
            found_paths.insert(path.clone());
            let unchanged = known.get(&path).filter(|(_, s, m)| *s == size && *m == mtime).map(|(h, _, _)| *h);
            let hash = if let Some(h) = unchanged {
                h
            } else if let Some(f) = &filter {
                let h = match self.hash_file_cached(&path, size, mtime).await {
                    Ok(h) => h,
                    Err(e) => {
                        tracing::warn!(path = %path.display(), "blobs.scan: {e}");
                        continue;
                    }
                };
                if !f.contains(&h) {
                    report.skipped += 1;
                    continue;
                }
                match self.import_file(&store, &path, size, mtime).await {
                    Ok(imported) => {
                        if let Some((old, _, _)) = known.get(&path)
                            && *old != imported
                        {
                            stale.push(*old);
                            removed += 1;
                        }
                        added += 1;
                        imported
                    }
                    Err(e) => {
                        tracing::warn!(path = %path.display(), "blobs.scan: {e}");
                        continue;
                    }
                }
            } else {
                match self.import_file(&store, &path, size, mtime).await {
                    Ok(h) => {
                        if let Some((old, _, _)) = known.get(&path)
                            && *old != h
                        {
                            stale.push(*old);
                            removed += 1;
                        }
                        added += 1;
                        h
                    }
                    Err(e) => {
                        tracing::warn!(path = %path.display(), "blobs.scan: {e}");
                        continue;
                    }
                }
            };
            if filter.as_ref().is_some_and(|f| !f.contains(&hash)) {
                report.skipped += 1;
                continue;
            }
            self.shared.node.inner.provider.provide_blob(hash, room, Some((path.clone(), size, mtime)));
            report.files += 1;
            report.bytes += size;
            files.insert(path, (hash, size, mtime));
            if unchanged.is_none() && last_announce.elapsed() >= ANNOUNCE_GAP {
                last_announce = Instant::now();
                self.set_dir_files(dir, files.clone(), &known);
                self.push_announce(true).await;
            }
        }
        for (path, (hash, _, _)) in &known {
            if !found_paths.contains(path) {
                let key = path.to_string_lossy().into_owned();
                let db = self.shared.node.inner.db.clone();
                let _ = tokio::task::spawn_blocking(move || db.delete_blob_file(&room, &key)).await;
            }
            if !files.contains_key(path) && files.values().all(|(h, _, _)| h != hash) {
                stale.push(*hash);
                removed += 1;
            }
        }
        let changed = added > 0 || removed > 0 || known.len() != files.len();
        self.set_dir_files(dir, files, &HashMap::new());
        // Only after the directory map no longer lists them.
        for hash in &stale {
            self.release_hash(hash).await;
        }
        if changed || known.is_empty() {
            tracing::info!(
                dir = %dir.display(),
                files = report.files,
                bytes = report.bytes,
                added,
                removed,
                "blobs.scan"
            );
        }
        self.push_announce(changed).await;
        Ok(report)
    }

    fn set_dir_files(&self, dir: &Path, mut files: HashMap<PathBuf, (Hash, u64, u128)>, keep: &HashMap<PathBuf, (Hash, u64, u128)>) {
        // While hashing, the files of the earlier scan stay announced.
        for (p, v) in keep {
            files.entry(p.clone()).or_insert(*v);
        }
        if let Some(d) = self.shared.ext.dirs.lock().unwrap_or_else(PoisonError::into_inner).get_mut(dir) {
            d.files = files;
        }
    }

    /// Stops serving `hash` as a file unless another provided directory still has it.
    async fn release_hash(&self, hash: &Hash) {
        let still = self
            .shared
            .ext
            .dirs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .any(|d| d.files.values().any(|(h, _, _)| h == hash));
        if !still {
            self.shared
                .node
                .inner
                .provider
                .unprovide_file_blob(hash, &self.shared.room.0);
            if !self.shared.node.inner.provider.has_provided_blob(hash) {
                let store = self.main_store();
                let _ = store.tags().delete(format!("qbl/chblob/{}", hash.to_hex())).await;
            }
        }
    }

    /// Computes or reads cached BLAKE3 without importing the file into `FsStore`.
    async fn hash_file_cached(&self, path: &Path, size: u64, mtime: u128) -> ChannelResult<Hash> {
        let key = path.to_string_lossy().into_owned();
        let id = self.shared.room.0;
        let db = self.shared.node.inner.db.clone();
        let k = key.clone();
        let cached = tokio::task::spawn_blocking(move || db.get_blob_file(&id, &k))
            .await
            .map_err(io)?
            .ok()
            .flatten()
            .filter(|r| r.size == size && u128::from(r.mtime) == mtime)
            .map(|r| Hash::from_bytes(r.hash));
        if let Some(h) = cached {
            return Ok(h);
        }
        let p = path.to_path_buf();
        let h = tokio::task::spawn_blocking(move || file_hash(&p)).await.map_err(io)??;
        let hash = Hash::from_bytes(h);
        let rec = BlobFileRecord {
            path: key,
            size,
            mtime: u64::try_from(mtime).unwrap_or(u64::MAX),
            hash: h,
        };
        let db = self.shared.node.inner.db.clone();
        let _ = tokio::task::spawn_blocking(move || db.put_blob_file(&id, &rec)).await;
        Ok(hash)
    }

    /// Imports a file by reference and remembers its hash.
    async fn import_file(&self, store: &BlobStore, path: &Path, size: u64, mtime: u128) -> ChannelResult<Hash> {
        let key = path.to_string_lossy().into_owned();
        let id = self.shared.room.0;
        let db = self.shared.node.inner.db.clone();
        let k = key.clone();
        let cached = tokio::task::spawn_blocking(move || db.get_blob_file(&id, &k))
            .await
            .map_err(io)?
            .ok()
            .flatten()
            .filter(|r| r.size == size && u128::from(r.mtime) == mtime)
            .map(|r| Hash::from_bytes(r.hash));
        if let Some(h) = cached
            && is_complete(store, &GetRequest::blob(h)).await
        {
            return Ok(h);
        }
        let mut stream = store
            .blobs()
            .add_path_with_opts(AddPathOptions {
                path: path.to_path_buf(),
                format: BlobFormat::Raw,
                mode: ImportMode::TryReference,
            })
            .stream()
            .await;
        let mut done = None;
        while let Some(update) = stream.next().await {
            match update {
                AddProgressItem::Done(tt) => done = Some(tt),
                AddProgressItem::Error(e) => return Err(ChannelError::Io(e)),
                _ => {}
            }
        }
        let tt = done.ok_or_else(|| io("import ended without result"))?;
        let hash = tt.hash();
        self.shared.ext.imports.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _ = store
            .tags()
            .set(format!("qbl/chblob/{}", hash.to_hex()), HashAndFormat::raw(hash))
            .await;
        let rec = BlobFileRecord {
            path: key,
            size,
            mtime: u64::try_from(mtime).unwrap_or(u64::MAX),
            hash: *hash.as_bytes(),
        };
        let db = self.shared.node.inner.db.clone();
        let _ = tokio::task::spawn_blocking(move || db.put_blob_file(&id, &rec)).await;
        Ok(hash)
    }

    /// Every hash of the provided directories.
    pub(crate) fn provided_hashes(&self) -> Vec<Hash> {
        let dirs = self.shared.ext.dirs.lock().unwrap_or_else(PoisonError::into_inner);
        let mut set: HashSet<Hash> = HashSet::new();
        for d in dirs.values() {
            set.extend(d.files.values().map(|(h, _, _)| *h));
        }
        set.into_iter().collect()
    }

    pub(crate) async fn stop_dirs(&self) {
        let tasks: Vec<JoinHandle<()>> = {
            let mut dirs = self.shared.ext.dirs.lock().unwrap_or_else(PoisonError::into_inner);
            dirs.values_mut().filter_map(|d| d.task.take()).collect()
        };
        for t in &tasks {
            t.abort();
        }
        for t in tasks {
            let _ = t.await;
        }
        let _guard = self.shared.ext.dir_ops.lock().await;
        let hashes: Vec<Hash> = {
            let mut dirs = self.shared.ext.dirs.lock().unwrap_or_else(PoisonError::into_inner);
            let h = dirs.values().flat_map(|d| d.files.values().map(|(h, _, _)| *h)).collect();
            dirs.clear();
            h
        };
        // Keep `qbl/chblob/` tags and `channel_blobs` records for restart caching.
        for h in hashes {
            self.shared
                .node
                .inner
                .provider
                .unprovide_file_blob(&h, &self.shared.room.0);
        }
    }
}

async fn local_bytes(store: &BlobStore, request: &GetRequest) -> u64 {
    store
        .remote()
        .local_for_request(request.clone())
        .await
        .map(|l| l.local_bytes())
        .unwrap_or(0)
}

async fn is_complete(store: &BlobStore, request: &GetRequest) -> bool {
    store
        .remote()
        .local_for_request(request.clone())
        .await
        .is_ok_and(|l| l.is_complete())
}

async fn rename_part(part: &Path, dest: &Path) -> ChannelResult<()> {
    if let Err(e) = tokio::fs::rename(part, dest).await {
        let _ = tokio::fs::remove_file(part).await;
        return Err(ChannelError::Io(e));
    }
    Ok(())
}

/// Exports a blob from the node's main store: `Ok` if size and BLAKE3 match; `HashMismatch`
/// if the hash matches but `size` differs; `Io` if the local copy is missing or corrupted
/// (a modified `TryReference` file), so the caller can fall back to the network.
async fn export_from_main(store: &BlobStore, hash: Hash, size: u64, part: &Path, dest: &Path) -> ChannelResult<()> {
    let _ = tokio::fs::remove_file(part).await;
    let exported = store
        .blobs()
        .export_with_opts(ExportOptions { hash, mode: ExportMode::Copy, target: part.to_path_buf() })
        .finish()
        .await;
    if let Err(e) = exported {
        let _ = tokio::fs::remove_file(part).await;
        return Err(io(format!("export: {e}")));
    }
    let check_path = part.to_path_buf();
    let check = tokio::task::spawn_blocking(move || {
        let len = std::fs::metadata(&check_path)?.len();
        let actual = file_hash(&check_path)?;
        Ok::<_, std::io::Error>((len, actual))
    })
    .await
    .map_err(io)?
    .map_err(ChannelError::Io)?;
    if check.1 != *hash.as_bytes() {
        let _ = tokio::fs::remove_file(part).await;
        return Err(io("local blob failed blake3 check"));
    }
    if check.0 != size {
        let _ = tokio::fs::remove_file(part).await;
        return Err(ChannelError::HashMismatch);
    }
    rename_part(part, dest).await
}

/// Exports a complete blob to `part`, checks size and BLAKE3, renames it over `dest`.
async fn export_checked(store: &BlobStore, hash: Hash, size: u64, part: &Path, dest: &Path) -> ChannelResult<()> {
    let _ = tokio::fs::remove_file(part).await;
    let exported = store
        .blobs()
        .export_with_opts(ExportOptions { hash, mode: ExportMode::Copy, target: part.to_path_buf() })
        .finish()
        .await;
    if let Err(e) = exported {
        let _ = tokio::fs::remove_file(part).await;
        return Err(io(format!("export: {e}")));
    }
    if !matches(part, size, hash).await {
        let _ = tokio::fs::remove_file(part).await;
        return Err(ChannelError::HashMismatch);
    }
    rename_part(part, dest).await
}

type InflightBlob = Arc<(tokio::sync::Mutex<()>, CancellationToken)>;

/// Shared state for the parts of a channel added by 003.
#[derive(Default)]
pub(crate) struct Ext {
    pub(crate) inflight: std::sync::Mutex<HashMap<Hash, InflightBlob>>,
    pub(crate) dir_ops: tokio::sync::Mutex<()>,
    pub(crate) dirs: std::sync::Mutex<HashMap<PathBuf, DirState>>,
    pub(crate) docs: std::sync::Mutex<HashMap<String, super::docs::DocRuntime>>,
    pub(crate) mirror: std::sync::atomic::AtomicBool,
    /// Files imported (hashed) by `provide` (tests: the cache avoids re-hashing).
    pub(crate) imports: std::sync::atomic::AtomicU64,
}

impl Channel {
    /// Test hook: files hashed by `provide` / `provide_all` since open.
    #[doc(hidden)]
    pub fn debug_imports(&self) -> u64 {
        self.shared.ext.imports.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Test hook: fetches `hash` from `peer` only, into a throwaway store; `true` = served.
    #[doc(hidden)]
    pub async fn debug_fetch_from(&self, hash: Hash, peer: EndpointId) -> bool {
        let store = iroh_blobs::store::mem::MemStore::new();
        let token = CancellationToken::new();
        self.fetch_raw(store.as_ref(), hash, u64::MAX, &[peer], "debug", &token, &|_, _| {}).await.is_ok()
    }

    /// Test hook: bytes sent by this node's provider for `hash`.
    #[doc(hidden)]
    pub fn debug_sent_bytes(&self, hash: Hash) -> u64 {
        self.shared.node.inner.provider.sent_bytes_of(hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_skips_symlinks_and_junctions() {
        let root_tmp = tempfile::tempdir().unwrap();
        let outside = root_tmp.path().join("outside");
        let dir = root_tmp.path().join("mirror");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(outside.join("secret.txt"), b"nope").unwrap();
        let ok_file = dir.join("ok.txt");
        std::fs::write(&ok_file, b"yes").unwrap();

        #[cfg(windows)]
        {
            let j_out = dir.join("esc");
            let j_loop = dir.join("loop");
            let s1 = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&j_out)
                .arg(&outside)
                .status()
                .unwrap();
            let s2 = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&j_loop)
                .arg(&dir)
                .status()
                .unwrap();
            assert!(s1.success() && s2.success(), "mklink /J failed: {s1:?} {s2:?}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, dir.join("esc")).unwrap();
            std::os::unix::fs::symlink(&dir, dir.join("loop")).unwrap();
        }

        let files = walk(&dir).unwrap();
        let paths: Vec<_> = files.into_iter().map(|(p, _, _)| p).collect();
        assert_eq!(paths, vec![ok_file]);
    }
}
