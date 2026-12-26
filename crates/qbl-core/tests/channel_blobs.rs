#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Files by hash in a channel (specs/003-channel-docs-blobs T024, T029, T031, T032):
//! mirror → peer → URL, mismatch, cancel, members only, mirror directories, Bloom.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::channel::announce::HaveSet;
use qbl_core::channel::manifest::PublisherSecret;
use qbl_core::channel::{BlobSource, Channel, ChannelError, ChannelOptions, ChannelRole, Hash};
use qbl_core::room::id::RoomSecret;
use qbl_core::{MemoryRendezvous, Node};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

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

    async fn node(&self, name: &str) -> Node {
        start_rv(&dirs(self.tmp.path(), name), &self.lookup, &self.rv).await
    }

    async fn open(&self, node: &Node, bootstrap: &[&Node], tweak: impl FnOnce(&mut ChannelOptions)) -> Channel {
        let mut opts = ChannelOptions::new(self.tmp.path());
        opts.role = ChannelRole::Client;
        opts.bootstrap = bootstrap.iter().map(|n| n.endpoint_id()).collect();
        tweak(&mut opts);
        Channel::open_on(node, &self.id, &self.key.public().display(), opts).await.unwrap()
    }

    fn dir(&self, name: &str) -> PathBuf {
        let d = self.tmp.path().join("files").join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn dest(&self, name: &str) -> PathBuf {
        self.tmp.path().join("dest").join(name)
    }
}

fn put(dir: &Path, name: &str, size: u64, seed: u64) -> (Hash, u64) {
    let path = dir.join(name);
    write_pseudo_random(&path, size, seed);
    (Hash::new(std::fs::read(&path).unwrap()), size)
}

/// A one-route HTTP server: every request gets `body` (with an honest Content-Length unless
/// `lie_len`), optionally slowly. Counts requests.
struct Http {
    url: String,
    hits: Arc<AtomicUsize>,
}

async fn http(body: Vec<u8>, slow: bool) -> Http {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let body = Arc::new(body);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            h.fetch_add(1, Ordering::SeqCst);
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = sock.write_all(head.as_bytes()).await;
                if slow {
                    for chunk in body.chunks(16 * 1024) {
                        if sock.write_all(chunk).await.is_err() {
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                } else {
                    let _ = sock.write_all(&body).await;
                }
                let _ = sock.shutdown().await;
            });
        }
    });
    Http { url, hits }
}

async fn wait_holders(ch: &Channel, hash: &Hash, n: usize) {
    wait_until(TIMEOUT, || async { ch.debug_announced(hash).len() >= n }).await;
}

fn sources() -> (Arc<Mutex<Vec<BlobSource>>>, impl Fn(qbl_core::channel::BlobProgress) + Send + Sync + 'static) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    (seen, move |p: qbl_core::channel::BlobProgress| {
        let mut v = s.lock().unwrap();
        if v.last() != Some(&p.source) {
            v.push(p.source);
        }
    })
}

fn no_temp_files(dir: &Path) -> bool {
    std::fs::read_dir(dir).map_or(true, |rd| {
        rd.flatten().all(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            !n.ends_with(".qbl-part") && !n.starts_with(".qbl-blob-")
        })
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tiers_mismatch_cancel_and_members_only() {
    let w = World::new();
    let m = w.node("mirror").await;
    let p = w.node("peer").await;
    let c = w.node("client").await;
    let mirror = w.open(&m, &[], |o| o.mirror = true).await;
    let peer = w.open(&p, &[&m], |_| {}).await;
    let client = w.open(&c, &[&m, &p], |_| {}).await;

    let md = w.dir("mirror");
    let pd = w.dir("peer");
    let f1 = put(&md, "a.bin", 300_000, 1);
    put(&pd, "a.bin", 300_000, 1);
    let f2 = put(&pd, "only-peer.bin", 200_000, 2);
    put(&pd, "other.bin", 1000, 3);
    let r = mirror.provide_all(&md).await.unwrap();
    assert_eq!((r.files, r.skipped), (1, 0));
    let r = peer.provide(&[f1.0, f2.0], &pd).await.unwrap();
    assert_eq!((r.files, r.skipped), (2, 1), "other.bin is not in the set");
    wait_holders(&client, &f1.0, 2).await;
    wait_holders(&client, &f2.0, 1).await;

    // (а) mirror and peer online → the mirror, the URL is not asked.
    let srv = http(vec![9; 10], false).await;
    let (seen, cb) = sources();
    let out = client.fetch_blob(f1.0, f1.1, &w.dest("a.bin"), cb, std::slice::from_ref(&srv.url)).await.unwrap();
    assert_eq!(Hash::new(std::fs::read(&out).unwrap()), f1.0);
    assert!(matches!(seen.lock().unwrap().last(), Some(BlobSource::Mirror(id)) if *id == m.endpoint_id()));
    assert_eq!(srv.hits.load(Ordering::SeqCst), 0);
    // (и) already there → no network.
    let (seen, cb) = sources();
    client.fetch_blob(f1.0, f1.1, &w.dest("a.bin"), cb, &[]).await.unwrap();
    assert_eq!(seen.lock().unwrap().as_slice(), &[BlobSource::Local]);

    // (б) only the peer has it.
    let (seen, cb) = sources();
    client.fetch_blob(f2.0, f2.1, &w.dest("b.bin"), cb, &[]).await.unwrap();
    assert!(matches!(seen.lock().unwrap().last(), Some(BlobSource::Peer(id)) if *id == p.endpoint_id()));

    // (в) nobody → the URL.
    let body: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
    let h3 = Hash::new(&body);
    let srv = http(body.clone(), false).await;
    let (seen, cb) = sources();
    let out = client.fetch_blob(h3, body.len() as u64, &w.dest("c.bin"), cb, std::slice::from_ref(&srv.url)).await.unwrap();
    assert_eq!(std::fs::read(out).unwrap(), body);
    assert!(matches!(seen.lock().unwrap().last(), Some(BlobSource::Url(_))));

    // (г) the URL answers other bytes; (д) more bytes than the size.
    let wrong = http(vec![1; 50_000], false).await;
    let longer = http([body.clone(), vec![0; 10]].concat(), false).await;
    for srv in [&wrong, &longer] {
        let dest = w.dest("d.bin");
        let err = client.fetch_blob(h3, body.len() as u64, &dest, |_| {}, std::slice::from_ref(&srv.url)).await.unwrap_err();
        assert!(matches!(err, ChannelError::HashMismatch), "{err:?}");
        assert!(!dest.exists());
        assert!(no_temp_files(dest.parent().unwrap()));
    }
    // (е) no source and no URL.
    let err = client.fetch_blob(Hash::new(b"nobody"), 6, &w.dest("e.bin"), |_| {}, &[]).await.unwrap_err();
    assert!(matches!(err, ChannelError::NoSources), "{err:?}");
    // (к) empty file.
    let out = client.fetch_blob(Hash::new(b""), 0, &w.dest("empty.bin"), |_| {}, &[]).await.unwrap();
    assert_eq!(std::fs::metadata(out).unwrap().len(), 0);

    // (з) cancel during a slow URL download: Cancelled, no temporary files.
    let slow_body = vec![7u8; 2 * 1024 * 1024];
    let hs = Hash::new(&slow_body);
    let slow = http(slow_body.clone(), true).await;
    let dest = w.dest("slow.bin");
    let fetch = {
        let client = client.clone();
        let (dest, url) = (dest.clone(), slow.url.clone());
        tokio::spawn(async move { client.fetch_blob(hs, slow_body.len() as u64, &dest, |_| {}, &[url]).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    client.cancel_blob(hs);
    let err = fetch.await.unwrap().unwrap_err();
    assert!(matches!(err, ChannelError::Cancelled), "{err:?}");
    assert!(!dest.exists());
    assert!(no_temp_files(dest.parent().unwrap()));

    // (л) a node of another channel is not served.
    let o = w.node("outsider").await;
    let mut opts = ChannelOptions::new(w.tmp.path());
    opts.bootstrap = vec![m.endpoint_id()];
    let outsider = Channel::open_on(&o, &RoomSecret::random().display(), &w.key.public().display(), opts)
        .await
        .unwrap();
    assert!(!outsider.debug_fetch_from(f1.0, m.endpoint_id()).await, "not a member");
    assert!(client.debug_fetch_from(f1.0, m.endpoint_id()).await, "a member is served");

    for n in [&o, &c, &p, &m] {
        n.shutdown().await;
    }
}

/// A mirror disappears mid-transfer: the peer resumes from what was already verified.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dead_mirror_falls_over_to_the_peer() {
    let w = World::new();
    let m = w.node("mirror").await;
    let p = w.node("peer").await;
    let c = w.node("client").await;
    let mut ms = m.settings();
    ms.upload_limit_kbps = 1024;
    m.set_settings(ms).await.unwrap();
    let mirror = w.open(&m, &[], |o| o.mirror = true).await;
    let peer = w.open(&p, &[&m], |_| {}).await;
    let client = w.open(&c, &[&m, &p], |_| {}).await;
    let md = w.dir("m");
    let pd = w.dir("p");
    let f = put(&md, "x.bin", 4 * MIB, 5);
    put(&pd, "x.bin", 4 * MIB, 5);
    mirror.provide_all(&md).await.unwrap();
    peer.provide_all(&pd).await.unwrap();
    wait_holders(&client, &f.0, 2).await;

    let m_id = m.endpoint_id();
    let p_id = p.endpoint_id();
    let cut = Arc::new(tokio::sync::Notify::new());
    let fired = Arc::new(AtomicBool::new(false));
    let (cut_tx, fired_tx) = (cut.clone(), fired.clone());
    let killer = tokio::spawn(async move {
        cut.notified().await;
        mirror.close().await;
        m.shutdown().await;
    });
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    let cb = move |pr: qbl_core::channel::BlobProgress| {
        if matches!(pr.source, BlobSource::Mirror(_))
            && pr.downloaded >= 512 * 1024
            && pr.downloaded < 4 * MIB
            && !fired_tx.swap(true, Ordering::SeqCst)
        {
            cut_tx.notify_one();
        }
        let mut v = s.lock().unwrap();
        if v.last() != Some(&pr.source) {
            v.push(pr.source);
        }
    };
    let out = client.fetch_blob(f.0, f.1, &w.dest("x.bin"), cb, &[]).await.unwrap();
    killer.await.unwrap();
    assert!(fired.load(Ordering::SeqCst), "mirror was cut mid-transfer");
    assert_eq!(Hash::new(std::fs::read(&out).unwrap()), f.0);
    {
        let v = seen.lock().unwrap();
        assert!(v.contains(&BlobSource::Mirror(m_id)), "mirror tried first: {v:?}");
        assert!(matches!(v.last(), Some(BlobSource::Peer(id)) if *id == p_id), "finished by peer: {v:?}");
    }
    let peer_sent = peer.debug_sent_bytes(f.0);
    assert!(peer_sent > 0 && peer_sent < f.1, "peer resumed: sent {peer_sent} of {}", f.1);
    for n in [&c, &p] {
        n.shutdown().await;
    }
}

/// DiskFull before network, Io errors without temp files, concurrent deduplication,
/// size mismatch against a P2P source, and a file modified on disk before re-scan.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disk_full_io_dedup_and_modified_source() {
    let w = World::new();
    let space = Arc::new(AtomicU64::new(1024));
    let c = start_with(&dirs(w.tmp.path(), "client"), &w.lookup, |cfg| {
        cfg.memory_rendezvous = Some(w.rv.clone());
        cfg.free_space = Some(space.clone());
    })
    .await;
    let client = w.open(&c, &[], |_| {}).await;
    let body: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
    let h = Hash::new(&body);
    let srv = http(body.clone(), false).await;
    let dest = w.dest("full.bin");
    let err = client.fetch_blob(h, body.len() as u64, &dest, |_| {}, std::slice::from_ref(&srv.url)).await.unwrap_err();
    assert!(matches!(err, ChannelError::DiskFull { .. }), "{err:?}");
    assert_eq!(srv.hits.load(Ordering::SeqCst), 0, "checked before network");
    assert!(!dest.exists());

    // Io errors.
    space.store(u64::MAX / 4, Ordering::Relaxed);
    let err = client.provide(&[], &w.tmp.path().join("no-such-dir")).await.unwrap_err();
    assert!(matches!(err, ChannelError::Io(_)), "{err:?}");
    let dir_dest = w.dest("is-a-dir");
    std::fs::create_dir_all(&dir_dest).unwrap();
    let err = client.fetch_blob(h, body.len() as u64, &dir_dest, |_| {}, std::slice::from_ref(&srv.url)).await.unwrap_err();
    assert!(matches!(err, ChannelError::Io(_)), "{err:?}");
    assert!(no_temp_files(dir_dest.parent().unwrap()));

    // Concurrent calls for the same hash are coalesced: one HTTP request.
    let dedup_body = vec![3u8; 64 * 1024];
    let hd = Hash::new(&dedup_body);
    let slow = http(dedup_body.clone(), true).await;
    let dest_d = w.dest("dedup.bin");
    let (c1, c2) = (client.clone(), client.clone());
    let (d1, d2) = (dest_d.clone(), dest_d.clone());
    let urls = std::slice::from_ref(&slow.url);
    let (r1, r2) = tokio::join!(
        c1.fetch_blob(hd, dedup_body.len() as u64, &d1, |_| {}, urls),
        c2.fetch_blob(hd, dedup_body.len() as u64, &d2, |_| {}, urls),
    );
    assert!(r1.is_ok() && r2.is_ok(), "{r1:?} {r2:?}");
    assert_eq!(slow.hits.load(Ordering::SeqCst), 1);

    // P2P size mismatch and modified TryReference file before re-scan.
    let m = w.node("mirror").await;
    let mirror = w.open(&m, &[&c], |o| o.mirror = true).await;
    let md = w.dir("mod");
    let f = put(&md, "mod.bin", 64 * 1024, 22);
    let orig = std::fs::read(md.join("mod.bin")).unwrap();
    mirror.provide_all(&md).await.unwrap();
    wait_holders(&client, &f.0, 1).await;

    let wrong_size = w.dest("wrong-size.bin");
    let err = client.fetch_blob(f.0, f.1 + 1, &wrong_size, |_| {}, &[]).await.unwrap_err();
    assert!(matches!(err, ChannelError::HashMismatch), "{err:?}");
    assert!(!wrong_size.exists());
    assert!(no_temp_files(wrong_size.parent().unwrap()));

    // Overwrite the file on disk (same size) before the 60 s re-scan; mirror aborts and
    // the client falls over to the fallback URL.
    std::fs::write(md.join("mod.bin"), vec![0xaa; 64 * 1024]).unwrap();
    let good_srv = http(orig.clone(), false).await;
    let (seen, cb) = sources();
    let out = client.fetch_blob(f.0, f.1, &w.dest("mod.bin"), cb, std::slice::from_ref(&good_srv.url)).await.unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), orig);
    assert!(matches!(seen.lock().unwrap().last(), Some(BlobSource::Url(_))));

    for n in [&m, &c] {
        n.shutdown().await;
    }
}

/// Mirror directory: subfolders, re-scan of new/changed files, the hash cache.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mirror_directory_rescan_and_cache() {
    let w = World::new();
    let m = w.node("mirror").await;
    let c = w.node("client").await;
    let md = w.dir("mods");
    std::fs::create_dir_all(md.join("sub")).unwrap();
    let f1 = put(&md, "one.bin", 10_000, 11);
    let f2 = put(&md, "two.bin", 20_000, 12);
    let f3 = put(&md.join("sub"), "three.bin", 30_000, 13);
    let tweak = |o: &mut ChannelOptions| {
        o.mirror = true;
        o.rescan_every = Duration::from_secs(1);
    };
    let mirror = w.open(&m, &[], tweak).await;
    let client = w.open(&c, &[&m], |_| {}).await;
    let r = mirror.provide_all(&md).await.unwrap();
    assert_eq!(r.files, 3);
    assert_eq!(mirror.debug_imports(), 3);
    for (i, f) in [f1, f2, f3].iter().enumerate() {
        wait_holders(&client, &f.0, 1).await;
        let (seen, cb) = sources();
        client.fetch_blob(f.0, f.1, &w.dest(&format!("{i}.bin")), cb, &[]).await.unwrap();
        assert!(matches!(seen.lock().unwrap().last(), Some(BlobSource::Mirror(_))));
    }
    // A new file is picked up by the re-scan.
    let f4 = put(&md, "four.bin", 40_000, 14);
    wait_holders(&client, &f4.0, 1).await;
    client.fetch_blob(f4.0, f4.1, &w.dest("4.bin"), |_| {}, &[]).await.unwrap();
    // A changed file: the old hash is no longer served.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let f1b = put(&md, "one.bin", 10_000, 99);
    wait_holders(&client, &f1b.0, 1).await;
    wait_until(TIMEOUT, || async { client.debug_announced(&f1.0).is_empty() }).await;
    assert!(!client.debug_fetch_from(f1.0, m.endpoint_id()).await);
    // A deleted file is removed from the announcement and no longer served.
    std::fs::remove_file(md.join("two.bin")).unwrap();
    wait_until(TIMEOUT, || async { client.debug_announced(&f2.0).is_empty() }).await;
    assert!(!client.debug_fetch_from(f2.0, m.endpoint_id()).await);

    // Restart: unchanged files are not hashed again.
    mirror.close().await;
    m.shutdown().await;
    drop(m);
    let m = w.node("mirror").await;
    let mirror = w.open(&m, &[], tweak).await;
    mirror.provide_all(&md).await.unwrap();
    assert_eq!(mirror.debug_imports(), 0, "hash cache by size and mtime");
    // Unprovide stops announcing and serving.
    wait_holders(&client, &f3.0, 1).await;
    mirror.unprovide(&md).await;
    wait_until(TIMEOUT, || async { client.debug_announced(&f3.0).is_empty() }).await;
    assert!(!client.debug_fetch_from(f3.0, m.endpoint_id()).await);
    for n in [&c, &m] {
        n.shutdown().await;
    }
}

/// A client serves its own files; more than 256 hashes travel as a Bloom filter; a false
/// positive only costs a refused try; a member without `Announce` (002) is no source.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn client_provides_bloom_and_002_member() {
    let w = World::new();
    let b = w.node("b").await;
    let c = w.node("c").await;
    let old = w.node("old").await;
    let cb_ch = w.open(&b, &[], |_| {}).await;
    let cc = w.open(&c, &[&b], |_| {}).await;
    let legacy = w.open(&old, &[&b], |_| {}).await;
    legacy.debug_mute_announce();
    let bd = w.dir("b");
    let mut hashes = Vec::new();
    for i in 0..1000u64 {
        hashes.push(put(&bd, &format!("{i}.bin"), 64, 1000 + i).0);
    }
    let r = cb_ch.provide(&hashes, &bd).await.unwrap();
    assert_eq!(r.files, 1000);
    wait_holders(&cc, &hashes[7], 1).await;
    let (seen, cbk) = sources();
    cc.fetch_blob(hashes[7], 64, &w.dest("7.bin"), cbk, &[]).await.unwrap();
    assert!(matches!(seen.lock().unwrap().last(), Some(BlobSource::Peer(id)) if *id == b.endpoint_id()));

    // A false positive of the filter: B refuses, the URL serves.
    let set = HaveSet::build(&hashes);
    assert!(matches!(set, HaveSet::Bloom { .. }));
    let mut n = 0u64;
    let (content, h) = loop {
        n += 1;
        let content = n.to_le_bytes().repeat(8);
        let h = Hash::new(&content);
        if set.contains(&h) && !hashes.contains(&h) {
            break (content, h);
        }
        assert!(n < 1_000_000, "no false positive found");
    };
    let srv = http(content.clone(), false).await;
    let (seen, cbk) = sources();
    cc.fetch_blob(h, content.len() as u64, &w.dest("fp.bin"), cbk, std::slice::from_ref(&srv.url)).await.unwrap();
    assert!(matches!(seen.lock().unwrap().last(), Some(BlobSource::Url(_))));

    // The muted member is online but announces nothing.
    wait_until(TIMEOUT, || async { cc.online().contains(&old.endpoint_id()) }).await;
    assert!(!cc.debug_announcers().iter().any(|(id, _)| *id == old.endpoint_id()));
    assert!(cc.debug_announcers().iter().any(|(id, mirror)| *id == b.endpoint_id() && !mirror));
    // After B leaves, its announcement expires after PRESENCE_TTL.
    cc.debug_set_presence_ttl(Duration::from_secs(2));
    cb_ch.close().await;
    b.shutdown().await;
    wait_until(TIMEOUT, || async { cc.debug_announcers().is_empty() && cc.debug_announced(&hashes[7]).is_empty() }).await;
    let err = cc.fetch_blob(hashes[7], 64, &w.dest("expired.bin"), |_| {}, &[]).await.unwrap_err();
    assert!(matches!(err, ChannelError::NoSources), "{err:?}");
    for n in [&old, &c] {
        n.shutdown().await;
    }
}

/// UrlErr::Io bubbles up as ChannelError::Io, u64::MAX size returns DiskFull without
/// overflowing, cancelling concurrent fetches cancels both, a stale local TryReference
/// falls back to URL, filtered `provide` does not import skipped files, and two channels
/// sharing a hash isolate file stamp invalidation from document serving.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn url_io_overflow_cancel_race_stale_local_filter_and_multi_channel() {
    let w = World::new();
    let c = w.node("client").await;
    let client = w.open(&c, &[], |_| {}).await;

    // size = u64::MAX returns DiskFull without overflow panic.
    let err = client
        .fetch_blob(Hash::new(b"huge"), u64::MAX, &w.dest("huge.bin"), |_| {}, &[])
        .await
        .unwrap_err();
    assert!(matches!(err, ChannelError::DiskFull { .. }), "{err:?}");

    // UrlErr::Io surfaces as ChannelError::Io (part path is a directory).
    let body = vec![0x42u8; 8 * 1024];
    let hb = Hash::new(&body);
    let srv = http(body.clone(), false).await;
    let io_dest = w.dest("url-io.bin");
    let io_part = w.dest("url-io.bin.qbl-part");
    std::fs::create_dir_all(&io_part).unwrap();
    let err = client
        .fetch_blob(hb, body.len() as u64, &io_dest, |_| {}, std::slice::from_ref(&srv.url))
        .await
        .unwrap_err();
    assert!(matches!(err, ChannelError::Io(_)), "{err:?}");
    assert!(!io_dest.exists());
    std::fs::remove_dir_all(&io_part).unwrap();

    // Cancelling while two fetch_blob calls wait on the same hash cancels both.
    let slow_body = vec![7u8; 2 * 1024 * 1024];
    let slow_len = slow_body.len() as u64;
    let hs = Hash::new(&slow_body);
    let slow = http(slow_body, true).await;
    let dest = w.dest("cancel-both.bin");
    let (c1, c2) = (client.clone(), client.clone());
    let (d1, d2) = (dest.clone(), dest.clone());
    let (u1, u2) = (slow.url.clone(), slow.url.clone());
    let t1 = tokio::spawn(async move { c1.fetch_blob(hs, slow_len, &d1, |_| {}, &[u1]).await });
    let t2 = tokio::spawn(async move { c2.fetch_blob(hs, slow_len, &d2, |_| {}, &[u2]).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    client.cancel_blob(hs);
    let (r1, r2) = (t1.await.unwrap(), t2.await.unwrap());
    assert!(matches!(r1, Err(ChannelError::Cancelled)), "{r1:?}");
    assert!(matches!(r2, Err(ChannelError::Cancelled)), "{r2:?}");
    assert_eq!(slow.hits.load(Ordering::SeqCst), 1);
    assert!(!dest.exists());
    assert!(no_temp_files(dest.parent().unwrap()));

    // Stale local TryReference falls back to URL instead of failing the fetch.
    let stale_dir = w.dir("stale");
    let stale = put(&stale_dir, "stale.bin", 64 * 1024, 31);
    let orig = std::fs::read(stale_dir.join("stale.bin")).unwrap();
    client.provide_all(&stale_dir).await.unwrap();
    std::fs::write(stale_dir.join("stale.bin"), vec![0xaa; 64 * 1024]).unwrap();
    let good_srv = http(orig.clone(), false).await;
    let (seen, cb) = sources();
    let out = client
        .fetch_blob(stale.0, stale.1, &w.dest("stale-out.bin"), cb, std::slice::from_ref(&good_srv.url))
        .await
        .unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), orig);
    assert!(matches!(seen.lock().unwrap().last(), Some(BlobSource::Url(_))));

    // Filtered provide does not import skipped files or re-import on repeat scan.
    let fdir = w.dir("filtered");
    let keep = put(&fdir, "keep.bin", 4096, 41);
    let skip = put(&fdir, "skip.bin", 4096, 42);
    let pnode = w.node("filter-peer").await;
    let pch = w.open(&pnode, &[&c], |_| {}).await;
    let r1 = pch.provide(&[keep.0], &fdir).await.unwrap();
    assert_eq!((r1.files, r1.skipped, pch.debug_imports()), (1, 1, 1));
    let r2 = pch.provide(&[keep.0], &fdir).await.unwrap();
    assert_eq!((r2.files, r2.skipped, pch.debug_imports()), (1, 1, 1));
    wait_holders(&client, &keep.0, 1).await;
    assert!(!client.debug_fetch_from(skip.0, pnode.endpoint_id()).await);
    assert!(client.debug_fetch_from(keep.0, pnode.endpoint_id()).await);

    // Two channels on the same Node sharing one hash: channel 1 serves it as a document,
    // channel 2 serves it as a file. Modifying the file drops only channel 2.
    let id2 = RoomSecret::random().display();
    let key2 = PublisherSecret::generate();
    let opts2 = ChannelOptions::new(w.tmp.path());
    let ch1 = pch;
    let ch2 = Channel::open_on(&pnode, &id2, &key2.public().display(), opts2).await.unwrap();
    let c2_node = w.node("c2").await;
    let mut c2_opts = ChannelOptions::new(w.tmp.path());
    c2_opts.bootstrap = vec![pnode.endpoint_id()];
    let c2 = Channel::open_on(&c2_node, &id2, &key2.public().display(), c2_opts).await.unwrap();
    wait_until(TIMEOUT, || async {
        ch1.online().contains(&c.endpoint_id()) && ch2.online().contains(&c2_node.endpoint_id())
    })
    .await;

    let shared_dir = w.dir("shared-multi");
    let shared = put(&shared_dir, "shared.bin", 8 * 1024, 55);
    let shared_bytes = std::fs::read(shared_dir.join("shared.bin")).unwrap();
    ch2.provide_all(&shared_dir).await.unwrap();
    ch1.publish_doc(&w.key, "shared", shared_bytes, None).await.unwrap();
    wait_holders(&c2, &shared.0, 1).await;
    assert!(c2.debug_fetch_from(shared.0, pnode.endpoint_id()).await);
    assert!(client.debug_fetch_from(shared.0, pnode.endpoint_id()).await);

    // Overwrite file (same size) and wait past RECHECK_EVERY (10 s).
    std::fs::write(shared_dir.join("shared.bin"), vec![0xbb; 8 * 1024]).unwrap();
    tokio::time::sleep(Duration::from_millis(10_500)).await;
    assert!(!c2.debug_fetch_from(shared.0, pnode.endpoint_id()).await, "channel 2 file invalidated");
    assert!(client.debug_fetch_from(shared.0, pnode.endpoint_id()).await, "channel 1 doc stays served");

    for n in [&c2_node, &pnode, &c] {
        n.shutdown().await;
    }
}
