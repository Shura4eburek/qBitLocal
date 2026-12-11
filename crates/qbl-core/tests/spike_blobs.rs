//! T009 spike: iroh-blobs 0.105 on two localhost endpoints (no relay, no n0 discovery).
//! Checks: TryReference import (no copy), collection (HashSeq) download,
//! TryReference export, resume after interrupt, provider event hooks.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::chunks_exact_to_as_chunks)]

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use futures_lite_shim::StreamExt;
use iroh::{
    Endpoint, RelayMode,
    address_lookup::MemoryLookup,
    endpoint::presets,
    protocol::Router,
};
use iroh_blobs::{
    BlobFormat, BlobsProtocol, HashAndFormat,
    api::{
        blobs::{AddPathOptions, ExportMode, ExportOptions},
        downloader::{DownloadProgressItem, Shuffled},
    },
    format::collection::Collection,
    provider::events::{ConnectMode, EventMask, EventSender, ProviderMessage, ThrottleMode, AbortReason},
    store::fs::FsStore,
    api::proto::ImportMode,
};

// tiny alias so the test does not need an extra dependency for stream iteration
mod futures_lite_shim {
    pub use n0_future::StreamExt;
}

const MIB: u64 = 1024 * 1024;

/// Shared knobs of the provider-side event handler.
#[derive(Default)]
struct Hooks {
    /// total payload bytes seen by the throttle hook
    sent: AtomicU64,
    /// when sent >= stall_after the throttle reply is withheld (simulates a stuck/slow peer)
    stall_after: AtomicU64,
    /// connection counter (for the max-connections demo)
    connected: AtomicU64,
    /// reject every new connection with RateLimited
    reject_connections: AtomicBool,
}

fn provider_events(hooks: Arc<Hooks>) -> EventSender {
    let mask = EventMask {
        connected: ConnectMode::Intercept,
        throttle: ThrottleMode::Intercept,
        ..EventMask::DEFAULT
    };
    let (tx, mut rx) = EventSender::channel(64, mask);
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Some(msg) = rx.recv().await {
            match msg {
                ProviderMessage::ClientConnected(m) => {
                    let res = if hooks.reject_connections.load(Ordering::SeqCst) {
                        Err(AbortReason::RateLimited)
                    } else {
                        hooks.connected.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    };
                    m.tx.send(res).await.ok();
                }
                ProviderMessage::Throttle(m) => {
                    let total = hooks.sent.fetch_add(m.size, Ordering::SeqCst) + m.size;
                    let stall = hooks.stall_after.load(Ordering::SeqCst);
                    if stall > 0 && total >= stall {
                        held.push(m); // never answered -> transfer stalls
                    } else {
                        m.tx.send(Ok(())).await.ok();
                    }
                }
                ProviderMessage::ConnectionClosed(_) => {
                    held.clear();
                }
                _ => {}
            }
        }
    });
    tx
}

struct Node {
    router: Router,
    store: FsStore,
}

impl Node {
    fn endpoint(&self) -> &Endpoint {
        self.router.endpoint()
    }
    async fn shutdown(self) -> Result<()> {
        // BlobsProtocol::shutdown also shuts the store down (flushes redb/partial files).
        self.router.shutdown().await?;
        Ok(())
    }
}

async fn spawn_node(store_dir: &Path, lookup: &MemoryLookup, events: Option<EventSender>) -> Result<Node> {
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")?
        .address_lookup(lookup.clone())
        .bind()
        .await?;
    let store = FsStore::load(store_dir).await?;
    let blobs = BlobsProtocol::new(&store, events);
    let router = Router::builder(endpoint)
        .accept(iroh_blobs::ALPN, blobs)
        .spawn();
    Ok(Node { router, store })
}

fn dir_size(p: &Path) -> u64 {
    let mut total = 0;
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            let md = e.metadata().unwrap();
            if md.is_dir() {
                total += dir_size(&e.path());
            } else {
                total += md.len();
            }
        }
    }
    total
}

fn write_pseudo_random(path: &Path, size: u64, seed: u64) -> Result<()> {
    use std::io::Write;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut x = seed | 1;
    let mut buf = vec![0u8; MIB as usize];
    let mut left = size;
    while left > 0 {
        for w in buf.chunks_exact_mut(8) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            w.copy_from_slice(&x.to_le_bytes());
        }
        let n = left.min(MIB) as usize;
        f.write_all(&buf[..n])?;
        left -= n as u64;
    }
    f.flush()?;
    Ok(())
}

fn file_blake3(path: &Path) -> Result<blake3::Hash> {
    let mut h = blake3::Hasher::new();
    let mut f = std::fs::File::open(path)?;
    std::io::copy(&mut f, &mut h)?;
    Ok(h.finalize())
}

/// Imports a folder as a collection (TryReference), returns the root hash.
async fn import_folder(store: &FsStore, dir: &Path) -> Result<iroh_blobs::Hash> {
    let batch = store.blobs().batch().await?;
    let mut items = Vec::new();
    let mut tags = Vec::new();
    let mut names: Vec<_> = std::fs::read_dir(dir)?.flatten().collect();
    names.sort_by_key(|e| e.file_name());
    for e in names {
        let tt = batch
            .add_path_with_opts(AddPathOptions {
                path: e.path(),
                format: BlobFormat::Raw,
                mode: ImportMode::TryReference,
            })
            .temp_tag()
            .await?;
        items.push((e.file_name().to_string_lossy().to_string(), tt.hash()));
        tags.push(tt);
    }
    let coll = Collection::from_iter(items);
    let tt = coll.store(store).await?;
    store.tags().create(tt.hash_and_format()).await?;
    Ok(tt.hash())
}

async fn run_spike(big: u64) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let src = root.join("src");
    std::fs::create_dir_all(&src)?;
    write_pseudo_random(&src.join("a_big.bin"), big, 0x1234_5678_9abc_def1)?;
    write_pseudo_random(&src.join("b.bin"), 3 * MIB + 17, 42)?;
    write_pseudo_random(&src.join("c.bin"), 12345, 7)?;
    let total: u64 = big + 3 * MIB + 17 + 12345;

    let lookup = MemoryLookup::new();
    let hooks = Arc::new(Hooks::default());

    // ---- A: import with TryReference ----
    let a = spawn_node(&root.join("a-store"), &lookup, Some(provider_events(hooks.clone()))).await?;
    let coll_hash = import_folder(&a.store, &src).await?;
    let a_store_size = dir_size(&root.join("a-store"));
    println!("A: source {total} B, store dir {a_store_size} B");
    ensure!(
        a_store_size < total / 20,
        "TryReference copied data: store {a_store_size} vs {total}"
    );
    let a_addr = a.endpoint().addr();
    ensure!(a_addr.ip_addrs().next().is_some(), "A has no direct addr");
    lookup.add_endpoint_info(a_addr.clone());

    // ---- B: first attempt, interrupted mid-way ----
    let b_dir = root.join("b-store");
    let req = HashAndFormat::hash_seq(coll_hash);
    hooks.stall_after.store(big * 35 / 100, Ordering::SeqCst);
    let b = spawn_node(&b_dir, &lookup, None).await?;
    let dl = b
        .store
        .downloader(b.endpoint())
        .download(req, Shuffled::new(vec![a.endpoint().id()]));
    let mut stream = dl.stream().await?;
    let mut last = 0u64;
    let target = big * 20 / 100;
    let res = tokio::time::timeout(Duration::from_secs(120), async {
        while let Some(item) = stream.next().await {
            if let DownloadProgressItem::Progress(p) = item {
                last = p;
                if p >= target {
                    return true;
                }
            }
        }
        false
    })
    .await?;
    ensure!(res, "download finished/failed before interrupt point (last={last})");
    println!("B: interrupting at {last} B ({}%)", last * 100 / big);
    drop(stream);
    b.shutdown().await?; // simulates app exit mid-download

    // ---- B restarts on the same store: resume ----
    hooks.stall_after.store(0, Ordering::SeqCst);
    hooks.sent.store(0, Ordering::SeqCst);
    let b = spawn_node(&b_dir, &lookup, None).await?;
    let local = b.store.remote().local(req).await?;
    let local_bytes = local.local_bytes();
    println!("B after restart: local_bytes = {local_bytes}, complete = {}", local.is_complete());
    ensure!(local_bytes >= target / 2, "partial data lost on restart: {local_bytes}");
    ensure!(!local.is_complete());
    b.store
        .downloader(b.endpoint())
        .download(req, Shuffled::new(vec![a.endpoint().id()]))
        .await
        .context("resume download")?;
    let sent_on_resume = hooks.sent.load(Ordering::SeqCst);
    println!("A sent on resume: {sent_on_resume} B of total {total} B");
    ensure!(
        sent_on_resume + local_bytes / 2 < total,
        "resume re-sent data already stored: sent {sent_on_resume}, had {local_bytes}"
    );
    ensure!(b.store.remote().local(req).await?.is_complete());

    // ---- B: export with TryReference ----
    let before = dir_size(&b_dir);
    let coll = Collection::load(coll_hash, b.store.as_ref()).await?;
    ensure!(coll.len() == 3);
    let out = root.join("out");
    std::fs::create_dir_all(&out)?;
    for (name, hash) in coll.iter() {
        b.store
            .blobs()
            .export_with_opts(ExportOptions {
                hash: *hash,
                mode: ExportMode::TryReference,
                target: out.join(name),
            })
            .finish()
            .await?;
        let got = file_blake3(&out.join(name))?;
        ensure!(got.as_bytes() == hash.as_bytes(), "content mismatch for {name}");
        ensure!(got == file_blake3(&src.join(name))?, "differs from source: {name}");
    }
    let after = dir_size(&b_dir);
    println!("B store before export {before} B, after TryReference export {after} B");
    ensure!(after + big / 2 < before, "export TryReference did not move data out of store");

    // ---- connection reject hook ----
    hooks.reject_connections.store(true, Ordering::SeqCst);
    let c_dir = root.join("c-store");
    let c = spawn_node(&c_dir, &lookup, None).await?;
    let r = tokio::time::timeout(
        Duration::from_secs(20),
        c.store
            .downloader(c.endpoint())
            .download(req, Shuffled::new(vec![a.endpoint().id()])),
    )
    .await?;
    println!("rejected download result: {:?}", r.as_ref().map(|_| ()).map_err(|e| e.to_string()));
    ensure!(r.is_err(), "download should fail when provider rejects connections");

    c.shutdown().await?;
    b.shutdown().await?;
    a.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn spike_256mib() -> Result<()> {
    run_spike(256 * MIB).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "heavy: 1 GiB"]
async fn spike_1gib() -> Result<()> {
    run_spike(1024 * MIB).await
}

#[allow(dead_code)]
fn _unused(_: PathBuf) {}
