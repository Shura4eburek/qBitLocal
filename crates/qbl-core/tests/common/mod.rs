#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]
//! Helpers shared by the integration tests: nodes on localhost without relay or n0 discovery.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use iroh::address_lookup::MemoryLookup;
use qbl_core::store::{DownloadRecord, DownloadState};
use qbl_core::{Node, NodeConfig, RelayChoice, id_to_hex};

pub const MIB: u64 = 1024 * 1024;

pub struct Dirs {
    pub data: PathBuf,
    pub config: PathBuf,
}

pub fn dirs(root: &Path, name: &str) -> Dirs {
    Dirs {
        data: root.join(name).join("data"),
        config: root.join(name).join("config"),
    }
}

pub async fn start(d: &Dirs, lookup: &MemoryLookup, bind: Option<SocketAddr>) -> Node {
    let mut cfg = NodeConfig::new(&d.data, &d.config);
    cfg.relay = Some(RelayChoice::Disabled);
    cfg.bind_addrs = vec![bind.unwrap_or_else(|| "127.0.0.1:0".parse().unwrap())];
    cfg.memory_lookup = Some(lookup.clone());
    let node = Node::start(cfg).await.expect("start node");
    lookup.add_endpoint_info(node.endpoint_addr());
    node
}

pub fn ip_addr(node: &Node) -> SocketAddr {
    node.endpoint_addr()
        .ip_addrs()
        .next()
        .copied()
        .expect("node has a direct address")
}

pub fn write_pseudo_random(path: &Path, size: u64, seed: u64) {
    use std::io::Write;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut x = seed | 1;
    let mut buf = vec![0u8; MIB as usize];
    let mut left = size;
    while left > 0 {
        for w in buf.as_chunks_mut::<8>().0 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            w.copy_from_slice(&x.to_le_bytes());
        }
        let n = left.min(MIB) as usize;
        f.write_all(&buf[..n]).unwrap();
        left -= n as u64;
    }
    f.flush().unwrap();
}

pub fn same_content(a: &Path, b: &Path) -> bool {
    let (ma, mb) = (std::fs::metadata(a).unwrap(), std::fs::metadata(b).unwrap());
    if ma.len() != mb.len() {
        return false;
    }
    let hash = |p: &Path| {
        let mut h = blake3::Hasher::new();
        std::io::copy(&mut std::fs::File::open(p).unwrap(), &mut h).unwrap();
        h.finalize()
    };
    hash(a) == hash(b)
}

/// Polls the download until `pred` holds.
pub async fn wait_download(
    node: &Node,
    id: &[u8; 32],
    what: &str,
    timeout: Duration,
    pred: impl Fn(&DownloadRecord) -> bool,
) -> DownloadRecord {
    let started = Instant::now();
    let mut last = None;
    while started.elapsed() < timeout {
        let list = node.list_downloads().await.unwrap();
        if let Some(rec) = list.into_iter().find(|r| &r.id == id) {
            if pred(&rec) {
                return rec;
            }
            last = Some((rec.state.clone(), rec.downloaded_bytes, rec.total_bytes));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "timeout waiting for {what} on {}: last = {last:?}",
        id_to_hex(id)
    );
}

pub async fn wait_completed(node: &Node, id: &[u8; 32], timeout: Duration) -> DownloadRecord {
    let rec = wait_download(node, id, "Completed", timeout, |r| {
        matches!(r.state, DownloadState::Completed | DownloadState::Error { .. })
    })
    .await;
    assert_eq!(rec.state, DownloadState::Completed, "{rec:?}");
    rec
}

/// Polls an async condition until it holds.
pub async fn wait_until<F, Fut>(timeout: Duration, cond: F)
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let started = Instant::now();
    while started.elapsed() < timeout {
        if cond().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("condition not reached in {timeout:?}");
}

/// Starts a node with an idle-disconnect override.
pub async fn start_with_idle(d: &Dirs, lookup: &MemoryLookup, idle: Duration) -> Node {
    let mut cfg = NodeConfig::new(&d.data, &d.config);
    cfg.relay = Some(RelayChoice::Disabled);
    cfg.bind_addrs = vec!["127.0.0.1:0".parse().unwrap()];
    cfg.memory_lookup = Some(lookup.clone());
    cfg.idle_disconnect = Some(idle);
    let node = Node::start(cfg).await.expect("start node");
    lookup.add_endpoint_info(node.endpoint_addr());
    node
}

/// Starts a node that publishes/looks up share rendezvous records in `rv` (no pkarr).
pub async fn start_rv(d: &Dirs, lookup: &MemoryLookup, rv: &qbl_core::MemoryRendezvous) -> Node {
    let mut cfg = NodeConfig::new(&d.data, &d.config);
    cfg.relay = Some(RelayChoice::Disabled);
    cfg.bind_addrs = vec!["127.0.0.1:0".parse().unwrap()];
    cfg.memory_lookup = Some(lookup.clone());
    cfg.memory_rendezvous = Some(rv.clone());
    let node = Node::start(cfg).await.expect("start node");
    lookup.add_endpoint_info(node.endpoint_addr());
    node
}

/// Starts a node with extra config changes (test knobs of `NodeConfig`).
pub async fn start_with(d: &Dirs, lookup: &MemoryLookup, tweak: impl FnOnce(&mut NodeConfig)) -> Node {
    let mut cfg = NodeConfig::new(&d.data, &d.config);
    cfg.relay = Some(RelayChoice::Disabled);
    cfg.bind_addrs = vec!["127.0.0.1:0".parse().unwrap()];
    cfg.memory_lookup = Some(lookup.clone());
    tweak(&mut cfg);
    let node = Node::start(cfg).await.expect("start node");
    lookup.add_endpoint_info(node.endpoint_addr());
    node
}
