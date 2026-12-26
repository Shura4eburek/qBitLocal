//! Fallback URLs of channel blobs (specs/003-channel-docs-blobs research R6): the body is
//! streamed into a part file with an incremental BLAKE3, capped at the announced size.

use std::path::Path;
use std::time::Duration;

use n0_future::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UrlErr {
    /// The source answered other bytes than the hash (or more/fewer than `size`).
    Mismatch,
    /// Network, HTTP status, unsupported scheme.
    Failed(String),
    Cancelled,
    Io(String),
}

fn client() -> Result<reqwest::Client, UrlErr> {
    crate::http_client_builder()
        .map_err(UrlErr::Failed)?
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(IDLE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(MAX_REDIRECTS))
        .build()
        .map_err(|e| UrlErr::Failed(e.to_string()))
}

/// Downloads `url` into `part`; `Ok` only if exactly `size` bytes with `hash` arrived.
/// `part` is removed on every error.
pub(crate) async fn fetch_url(
    url: &str,
    size: u64,
    hash: [u8; 32],
    part: &Path,
    token: &CancellationToken,
    on_progress: &(dyn Fn(u64) + Send + Sync),
) -> Result<(), UrlErr> {
    let result = fetch_inner(url, size, hash, part, token, on_progress).await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(part).await;
    }
    result
}

async fn fetch_inner(
    url: &str,
    size: u64,
    hash: [u8; 32],
    part: &Path,
    token: &CancellationToken,
    on_progress: &(dyn Fn(u64) + Send + Sync),
) -> Result<(), UrlErr> {
    let parsed = reqwest::Url::parse(url).map_err(|e| UrlErr::Failed(format!("bad url: {e}")))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(UrlErr::Failed(format!("unsupported scheme {}", parsed.scheme())));
    }
    let request = client()?.get(parsed).send();
    let response = tokio::select! {
        _ = token.cancelled() => return Err(UrlErr::Cancelled),
        r = request => r.map_err(|e| UrlErr::Failed(e.to_string()))?,
    };
    if !response.status().is_success() {
        return Err(UrlErr::Failed(format!("http {}", response.status())));
    }
    if response.content_length().is_some_and(|n| n != size) {
        return Err(UrlErr::Mismatch);
    }
    let mut file = tokio::fs::File::create(part).await.map_err(|e| UrlErr::Io(e.to_string()))?;
    let mut hasher = blake3::Hasher::new();
    let mut got = 0u64;
    let mut stream = response.bytes_stream();
    loop {
        let next = tokio::select! {
            _ = token.cancelled() => return Err(UrlErr::Cancelled),
            n = tokio::time::timeout(IDLE_TIMEOUT, stream.next()) => n,
        };
        let chunk = match next {
            Err(_) => return Err(UrlErr::Failed("idle timeout".into())),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(UrlErr::Failed(e.to_string())),
            Ok(Some(Ok(c))) => c,
        };
        got += chunk.len() as u64;
        if got > size {
            return Err(UrlErr::Mismatch);
        }
        hasher.update(&chunk);
        file.write_all(&chunk).await.map_err(|e| UrlErr::Io(e.to_string()))?;
        on_progress(got);
    }
    file.flush().await.map_err(|e| UrlErr::Io(e.to_string()))?;
    file.sync_all().await.map_err(|e| UrlErr::Io(e.to_string()))?;
    drop(file);
    if got != size || *hasher.finalize().as_bytes() != hash {
        return Err(UrlErr::Mismatch);
    }
    Ok(())
}
