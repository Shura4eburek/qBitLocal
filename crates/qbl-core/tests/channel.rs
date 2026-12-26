#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Update channels (specs/002-update-channel, T020/T021/T034/T042): publisher → client,
//! forgeries and rollback, `Stopped`, disk space, `NoSources`, cancel/resume, seeds,
//! client → client.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::channel::manifest::{ManifestV1, PublisherSecret, SignedManifest};
use qbl_core::channel::{
    Channel, ChannelError, ChannelEvent, ChannelOptions, ChannelRole, Manifest, PublishRequest,
};
use qbl_core::room::id::RoomSecret;
use qbl_core::{MemoryRendezvous, Node, id_to_hex};

const TIMEOUT: Duration = Duration::from_secs(60);

struct World {
    tmp: tempfile::TempDir,
    lookup: MemoryLookup,
    rv: MemoryRendezvous,
    key: PublisherSecret,
    id: String,
}

impl World {
    fn new() -> Self {
        Self {
            tmp: tempfile::tempdir().unwrap(),
            lookup: MemoryLookup::new(),
            rv: MemoryRendezvous::default(),
            key: PublisherSecret::generate(),
            id: RoomSecret::random().display(),
        }
    }

    fn pubkey(&self) -> String {
        self.key.public().display()
    }

    async fn node(&self, name: &str) -> Node {
        start_rv(&dirs(self.tmp.path(), name), &self.lookup, &self.rv).await
    }

    async fn open(&self, node: &Node, role: ChannelRole, bootstrap: &[&Node]) -> Channel {
        self.open_with(node, role, bootstrap, |_| {}).await
    }

    async fn open_with(
        &self,
        node: &Node,
        role: ChannelRole,
        bootstrap: &[&Node],
        tweak: impl FnOnce(&mut ChannelOptions),
    ) -> Channel {
        let mut opts = match role {
            ChannelRole::Seed => ChannelOptions::seed(self.tmp.path()),
            _ => ChannelOptions::new(self.tmp.path()),
        };
        opts.role = role;
        opts.source_timeout = Duration::from_secs(20);
        opts.bootstrap = bootstrap.iter().map(|n| n.endpoint_id()).collect();
        tweak(&mut opts);
        Channel::open_on(node, &self.id, &self.pubkey(), opts).await.unwrap()
    }

    fn archive(&self, name: &str, size: u64, seed: u64) -> PathBuf {
        let path = self.tmp.path().join("archives").join(seed.to_string()).join(name);
        write_pseudo_random(&path, size, seed);
        path
    }

    fn dest(&self, name: &str) -> PathBuf {
        self.tmp.path().join("dest").join(name).join("app.zip")
    }
}

fn request(archive: &Path, version: &str) -> PublishRequest {
    PublishRequest {
        archive: archive.to_path_buf(),
        version: version.into(),
        notes: format!("notes {version}"),
        build_id: format!("build-{version}"),
    }
}

async fn wait_latest(ch: &Channel, version: &str) -> Manifest {
    let want = semver::Version::parse(version).unwrap();
    wait_until(TIMEOUT, || async { ch.latest().is_some_and(|m| m.version == want) }).await;
    ch.latest().unwrap()
}

fn file_hash(path: &Path) -> [u8; 32] {
    *blake3::hash(&std::fs::read(path).unwrap()).as_bytes()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn publish_download_forgeries_and_rollback() {
    let w = World::new();
    let p = w.node("publisher").await;
    let c = w.node("client").await;
    let f = w.node("forger").await;
    let pub_ch = w.open(&p, ChannelRole::Publisher, &[]).await;
    let client = w.open(&c, ChannelRole::Client, &[&p]).await;
    let mut events = client.subscribe();
    let forger = w.open(&f, ChannelRole::Client, &[&p, &c]).await;

    // 1. Publish → NewVersion → download into dest, hash equal.
    let a1 = w.archive("app.zip", 2 * MIB, 1);
    let out = pub_ch.publish(&w.key, request(&a1, "1.0.0")).await.unwrap();
    let m1 = out.manifest().clone();
    assert_eq!(m1.blake3, file_hash(&a1));
    let got = tokio::time::timeout(TIMEOUT, async {
        loop {
            if let Ok(ChannelEvent::NewVersion(m)) = events.recv().await {
                return m;
            }
        }
    })
    .await
    .expect("NewVersion");
    assert_eq!(got, m1);
    let dest = w.dest("client");
    let path = client.download(&m1, &dest, |_| {}).await.unwrap();
    assert_eq!(path, std::path::absolute(&dest).unwrap());
    assert_eq!(file_hash(&dest), m1.blake3);

    // The publisher refuses a version that is not greater.
    let again = pub_ch.publish(&w.key, request(&w.archive("app.zip", MIB, 2), "1.0.0")).await;
    assert!(matches!(again, Err(ChannelError::VersionConflict(_))), "{again:?}");
    let lower = pub_ch.publish(&w.key, request(&w.archive("app.zip", MIB, 3), "0.9.0")).await;
    assert!(matches!(lower, Err(ChannelError::VersionNotGreater { .. })), "{lower:?}");

    let m11 = pub_ch
        .publish(&w.key, request(&w.archive("app.zip", MIB, 4), "1.1.0"))
        .await
        .unwrap()
        .manifest()
        .clone();
    wait_latest(&client, "1.1.0").await;

    // 2. Forgeries: no signature, another key, another channel; 3. the old 1.0.0 again
    // with a huge Lamport time.
    let template = ManifestV1 {
        channel: forger.topic(),
        version: "9.0.0".into(),
        build_id: String::new(),
        file_name: "evil.zip".into(),
        size: 1,
        blake3: [1; 32],
        collection_root: [2; 32],
        notes: String::new(),
        published_at: 0,
    };
    let other_key = SignedManifest::sign(&PublisherSecret::generate(), &template);
    let unsigned = SignedManifest {
        payload: other_key.payload.clone(),
        signature: Vec::new(),
    };
    let other_channel = SignedManifest::sign(
        &w.key,
        &ManifestV1 {
            channel: [9; 32],
            ..template.clone()
        },
    );
    for forged in [unsigned, other_key, other_channel] {
        forger.debug_broadcast(forged, 1).await;
    }
    forger
        .debug_broadcast(client.signed(&m1.id).unwrap(), u64::MAX / 2)
        .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(client.latest().unwrap(), m11);
    assert!(client.versions().iter().all(|m| m.version.major < 9));

    // After the poisoned relay, new releases still arrive (live and through catch-up).
    let m111 = pub_ch
        .publish(&w.key, request(&w.archive("app.zip", MIB, 5), "1.1.1"))
        .await
        .unwrap()
        .manifest()
        .clone();
    assert_eq!(wait_latest(&client, "1.1.1").await, m111);
    let late = w.node("late").await;
    let late_ch = w.open(&late, ChannelRole::Client, &[&c]).await;
    late_ch.refresh(Duration::from_secs(10)).await.unwrap();
    assert_eq!(wait_latest(&late_ch, "1.1.1").await, m111);

    for ch in [late_ch, forger, client, pub_ch] {
        ch.close().await;
    }
    for n in [late, f, c, p] {
        n.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopped_is_ignored_and_refresh_reports_no_sources() {
    let w = World::new();
    let p = w.node("publisher").await;
    let c = w.node("client").await;
    let pub_ch = w.open(&p, ChannelRole::Publisher, &[]).await;
    let client = w.open(&c, ChannelRole::Client, &[&p]).await;
    let m = pub_ch
        .publish(&w.key, request(&w.archive("app.zip", MIB, 1), "1.0.0"))
        .await
        .unwrap()
        .manifest()
        .clone();
    let m = { wait_latest(&client, "1.0.0").await; m };
    client.download(&m, &w.dest("c"), |_| {}).await.unwrap();
    let root = id_to_hex(&m.collection_root);
    wait_until(TIMEOUT, || async {
        c.list_downloads().await.unwrap().iter().any(|r| r.id == m.collection_root && r.seeding)
    })
    .await;
    // The publisher replicated to the client.
    let replica = pub_ch.wait_replicated(&m, Some(TIMEOUT)).await.unwrap();
    assert_eq!(replica, c.endpoint_id());

    // A valid `Stopped` of the origin must not stop a channel release.
    p.debug_broadcast_stopped(&root).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let rec = c
        .list_downloads()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.id == m.collection_root)
        .unwrap();
    assert!(rec.seeding, "channel release must keep seeding after Stopped");

    // Nobody answers: NoSources, although a version is known locally.
    pub_ch.close().await;
    p.shutdown().await;
    let r = client.refresh(Duration::from_secs(2)).await;
    assert!(matches!(r, Err(ChannelError::NoSources)), "{r:?}");
    assert_eq!(client.latest().unwrap(), m);
    client.close().await;
    c.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disk_full_and_cancel_then_resume() {
    let w = World::new();
    let p = w.node("publisher").await;
    let space = Arc::new(AtomicU64::new(1024));
    let c = start_with(&dirs(w.tmp.path(), "client"), &w.lookup, |cfg| {
        cfg.memory_rendezvous = Some(w.rv.clone());
        cfg.free_space = Some(space.clone());
    })
    .await;
    let pub_ch = w.open(&p, ChannelRole::Publisher, &[]).await;
    let client = w.open(&c, ChannelRole::Client, &[&p]).await;
    let m = pub_ch
        .publish(&w.key, request(&w.archive("app.zip", 8 * MIB, 1), "1.0.0"))
        .await
        .unwrap()
        .manifest()
        .clone();
    wait_latest(&client, "1.0.0").await;
    let dest = w.dest("c");
    let full = client.download(&m, &dest, |_| {}).await;
    assert!(matches!(full, Err(ChannelError::DiskFull { .. })), "{full:?}");
    assert!(!dest.exists());

    // Slow download, cancelled after the first progress, then resumed.
    space.store(u64::MAX / 4, std::sync::atomic::Ordering::Relaxed);
    let mut s = c.settings();
    s.download_limit_kbps = 1024;
    c.set_settings(s.clone()).await.unwrap();
    let ch = client.clone();
    let m2 = m.clone();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        ch.cancel(&m2);
    });
    let cancelled = client.download(&m, &dest, |_| {}).await;
    canceller.await.unwrap();
    assert!(matches!(cancelled, Err(ChannelError::Cancelled)), "{cancelled:?}");
    assert!(!dest.exists());
    s.download_limit_kbps = 0;
    c.set_settings(s).await.unwrap();
    let seen = Arc::new(AtomicU64::new(0));
    let seen2 = seen.clone();
    client
        .download(&m, &dest, move |pr| {
            seen2.fetch_max(pr.downloaded, std::sync::atomic::Ordering::Relaxed);
        })
        .await
        .unwrap();
    assert_eq!(file_hash(&dest), m.blake3);
    assert!(seen.load(std::sync::atomic::Ordering::Relaxed) > 0);

    client.close().await;
    pub_ch.close().await;
    c.shutdown().await;
    p.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seed_serves_when_the_publisher_is_offline_and_prunes() {
    let w = World::new();
    let p = w.node("publisher").await;
    let sd = dirs(w.tmp.path(), "seed");
    let s = start_rv(&sd, &w.lookup, &w.rv).await;
    let pub_ch = w.open(&p, ChannelRole::Publisher, &[]).await;
    let seed = w.open(&s, ChannelRole::Seed, &[&p]).await;

    let mut versions = Vec::new();
    for (i, v) in ["1.0.0", "1.1.0", "1.2.0", "1.3.0"].iter().enumerate() {
        let m = pub_ch
            .publish(&w.key, request(&w.archive("app.zip", MIB, 10 + 2 * i as u64), v))
            .await
            .unwrap()
            .manifest()
            .clone();
        pub_ch.wait_replicated(&m, Some(TIMEOUT)).await.unwrap();
        versions.push(m);
    }
    // keep = 3: 1.0.0 is pruned.
    let pruned = async {
        for _ in 0..600 {
            let list = s.list_downloads().await.unwrap();
            if list.len() == 3 && !list.iter().any(|r| r.id == versions[0].collection_root) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    }
    .await;
    assert!(pruned, "the seed keeps the 3 newest versions");

    // The publisher goes away; a client gets the latest from the seed.
    pub_ch.close().await;
    p.shutdown().await;
    let c = w.node("client").await;
    let client = w.open(&c, ChannelRole::Client, &[&s]).await;
    client.refresh(Duration::from_secs(10)).await.unwrap();
    let m = wait_latest(&client, "1.3.0").await;
    client.download(&m, &w.dest("c"), |_| {}).await.unwrap();
    assert_eq!(file_hash(&w.dest("c")), m.blake3);

    // A restarted seed serves its versions without downloading again.
    seed.close().await;
    s.shutdown().await;
    drop(s);
    let s = start_rv(&sd, &w.lookup, &w.rv).await;
    let before: Vec<u64> = s.list_downloads().await.unwrap().iter().map(|r| r.downloaded_bytes).collect();
    let seed = w.open(&s, ChannelRole::Seed, &[&c]).await;
    assert_eq!(seed.latest().unwrap().version, m.version);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after: Vec<u64> = s.list_downloads().await.unwrap().iter().map(|r| r.downloaded_bytes).collect();
    assert_eq!(before, after);

    client.close().await;
    seed.close().await;
    c.shutdown().await;
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn client_serves_another_client() {
    let w = World::new();
    let p = w.node("publisher").await;
    let b = w.node("b").await;
    let pub_ch = w.open(&p, ChannelRole::Publisher, &[]).await;
    let cb = w.open(&b, ChannelRole::Client, &[&p]).await;
    let m = pub_ch
        .publish(&w.key, request(&w.archive("app.zip", MIB, 1), "1.0.0"))
        .await
        .unwrap()
        .manifest()
        .clone();
    wait_latest(&cb, "1.0.0").await;
    cb.download(&m, &w.dest("b"), |_| {}).await.unwrap();
    pub_ch.close().await;
    p.shutdown().await;

    let c = w.node("c").await;
    let cc = w.open(&c, ChannelRole::Client, &[&b]).await;
    cc.refresh(Duration::from_secs(10)).await.unwrap();
    wait_latest(&cc, "1.0.0").await;
    cc.download(&m, &w.dest("c"), |_| {}).await.unwrap();
    assert_eq!(file_hash(&w.dest("c")), m.blake3);

    cc.close().await;
    cb.close().await;
    c.shutdown().await;
    b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_without_seed_does_not_serve() {
    let w = World::new();
    let p = w.node("publisher").await;
    let b = w.node("b").await;
    let pub_ch = w.open(&p, ChannelRole::Publisher, &[]).await;
    let cb = w
        .open_with(&b, ChannelRole::Client, &[&p], |o| o.seed = false)
        .await;
    let m = pub_ch
        .publish(&w.key, request(&w.archive("app.zip", MIB, 2), "1.0.0"))
        .await
        .unwrap()
        .manifest()
        .clone();
    wait_latest(&cb, "1.0.0").await;
    cb.download(&m, &w.dest("b"), |_| {}).await.unwrap();
    pub_ch.close().await;
    p.shutdown().await;

    // B still answers in the channel, but does not serve the archive.
    let c = w.node("c").await;
    let cc = w
        .open_with(&c, ChannelRole::Client, &[&b], |o| o.source_timeout = Duration::from_secs(5))
        .await;
    cc.refresh(Duration::from_secs(10)).await.unwrap();
    wait_latest(&cc, "1.0.0").await;
    let r = cc.download(&m, &w.dest("c"), |_| {}).await;
    assert!(matches!(r, Err(ChannelError::NoSources)), "{r:?}");

    cc.close().await;
    cb.close().await;
    c.shutdown().await;
    b.shutdown().await;
}

/// Files under `dir` whose path contains `releases/<version>`.
fn cached_files(dir: &Path, version: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.components().any(|c| c.as_os_str() == "releases")
                && p.components().any(|c| c.as_os_str() == version)
            {
                out.push(p);
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn older_version_with_keep_1_and_a_deleted_cache_file() {
    let w = World::new();
    let p = w.node("publisher").await;
    let b = w.node("b").await;
    let pub_ch = w.open(&p, ChannelRole::Publisher, &[]).await;
    let cb = w.open(&b, ChannelRole::Client, &[&p]).await;
    let mut ms = Vec::new();
    for (i, v) in ["1.0.0", "2.0.0"].iter().enumerate() {
        let m = pub_ch
            .publish(&w.key, request(&w.archive("app.zip", MIB, 30 + i as u64), v))
            .await
            .unwrap()
            .manifest()
            .clone();
        ms.push(m);
    }
    wait_latest(&cb, "2.0.0").await;
    cb.download(&ms[1], &w.dest("v2"), |_| {}).await.unwrap();
    // keep = 1 and 2.0.0 is cached: the older version still lands in dest.
    cb.download(&ms[0], &w.dest("v1"), |_| {}).await.unwrap();
    assert_eq!(file_hash(&w.dest("v1")), ms[0].blake3);

    // A file deleted from the cache is downloaded again.
    let gone = cached_files(&dirs(w.tmp.path(), "b").data, "2.0.0");
    assert!(!gone.is_empty(), "the cache of 2.0.0 is under the node data");
    for f in &gone {
        std::fs::remove_file(f).unwrap();
    }
    cb.download(&ms[1], &w.dest("v2-again"), |_| {}).await.unwrap();
    assert_eq!(file_hash(&w.dest("v2-again")), ms[1].blake3);

    cb.close().await;
    pub_ch.close().await;
    b.shutdown().await;
    p.shutdown().await;
}

/// Regression: the shared rendezvous record of a channel must keep earlier members. A
/// member that publishes it before it sees the others online must not drop them, or a
/// newcomer without bootstrap finds only the publisher, who is gone by then.
#[tokio::test(flavor = "multi_thread")]
async fn newcomer_without_bootstrap_finds_a_client_seed_after_the_publisher_left() {
    let w = World::new();
    let p = w.node("publisher").await;
    let a = w.node("a").await;
    // A is in the record first; the publisher then joins and publishes the record before
    // A's presence reaches it.
    let ca = w.open(&a, ChannelRole::Client, &[&p]).await;
    let pub_ch = w.open(&p, ChannelRole::Publisher, &[]).await;
    let m = pub_ch
        .publish(&w.key, request(&w.archive("app.zip", MIB, 40), "1.0.0"))
        .await
        .unwrap()
        .manifest()
        .clone();
    wait_latest(&ca, "1.0.0").await;
    ca.download(&m, &w.dest("a"), |_| {}).await.unwrap();
    pub_ch.close().await;
    p.shutdown().await;

    let c = w.node("c").await;
    let cc = w
        .open_with(&c, ChannelRole::Client, &[], |o| o.source_timeout = Duration::from_secs(20))
        .await;
    cc.refresh(Duration::from_secs(20)).await.expect("the newcomer finds A through the rendezvous record");
    let got = wait_latest(&cc, "1.0.0").await;
    cc.download(&got, &w.dest("c"), |_| {}).await.unwrap();
    assert_eq!(file_hash(&w.dest("c")), m.blake3);

    cc.close().await;
    ca.close().await;
    c.shutdown().await;
    a.shutdown().await;
}
