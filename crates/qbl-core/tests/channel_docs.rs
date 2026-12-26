#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Channel documents (specs/003-channel-docs-blobs, T019): publisher → client, forgeries,
//! seq and tie-break, duplicates, offline publisher, size limit, restart.

mod common;

use std::time::Duration;

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::channel::doc::{DocV1, SignedDoc};
use qbl_core::channel::manifest::PublisherSecret;
use qbl_core::channel::{Channel, ChannelError, ChannelEvent, ChannelOptions, ChannelRole};
use qbl_core::room::id::RoomSecret;
use qbl_core::{MemoryRendezvous, Node};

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

    async fn open(&self, node: &Node, role: ChannelRole, bootstrap: &[&Node]) -> Channel {
        let mut opts = match role {
            ChannelRole::Seed => ChannelOptions::seed(self.tmp.path()),
            _ => ChannelOptions::new(self.tmp.path()),
        };
        opts.role = role;
        opts.bootstrap = bootstrap.iter().map(|n| n.endpoint_id()).collect();
        Channel::open_on(node, &self.id, &self.key.public().display(), opts).await.unwrap()
    }
}

async fn wait_doc(ch: &Channel, kind: &str, content: &[u8]) {
    wait_until(TIMEOUT, || async { ch.document(kind).as_deref() == Some(content) }).await;
}

async fn next_doc_event(rx: &mut tokio::sync::broadcast::Receiver<ChannelEvent>, wait: Duration) -> Option<String> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Err(_) => return None,
            Ok(Ok(ChannelEvent::Document { kind })) => return Some(kind),
            Ok(Ok(_)) => {}
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
            Ok(Err(_)) => return None,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn publish_receive_forgeries_and_seq() {
    let w = World::new();
    let p = w.node("publisher").await;
    let c = w.node("client").await;
    let f = w.node("forger").await;
    let pub_ch = w.open(&p, ChannelRole::Publisher, &[]).await;
    let client = w.open(&c, ChannelRole::Client, &[&p]).await;
    let forger = w.open(&f, ChannelRole::Client, &[&p]).await;
    let mut events = client.subscribe();
    assert_eq!(client.document("catalog"), None);
    wait_until(TIMEOUT, || async { client.sources() >= 2 && pub_ch.sources() >= 2 }).await;

    let out = pub_ch.publish_doc(&w.key, "catalog", b"v1".to_vec(), None).await.unwrap();
    assert_eq!((out.seq, out.published), (1, true));
    wait_doc(&client, "catalog", b"v1").await;
    assert_eq!(next_doc_event(&mut events, TIMEOUT).await.as_deref(), Some("catalog"));
    assert_eq!(client.document_seq("catalog"), Some(1));

    let out = pub_ch.publish_doc(&w.key, "catalog", b"v2".to_vec(), None).await.unwrap();
    assert_eq!(out.seq, 2);
    wait_doc(&client, "catalog", b"v2").await;
    assert_eq!(next_doc_event(&mut events, TIMEOUT).await.as_deref(), Some("catalog"));

    // Explicit lower seq, equal seq with other content: refused; equal with same: resumed.
    assert!(matches!(
        pub_ch.publish_doc(&w.key, "catalog", b"x".to_vec(), Some(1)).await,
        Err(ChannelError::SeqNotGreater { .. })
    ));
    assert!(matches!(
        pub_ch.publish_doc(&w.key, "catalog", b"x".to_vec(), Some(2)).await,
        Err(ChannelError::SeqNotGreater { .. })
    ));
    let same = pub_ch.publish_doc(&w.key, "catalog", b"v2".to_vec(), Some(2)).await.unwrap();
    assert!(!same.published);
    assert!(matches!(
        pub_ch.publish_doc(&w.key, "Bad Kind", b"x".to_vec(), None).await,
        Err(ChannelError::InvalidKind)
    ));
    let big = vec![0u8; 4 * 1024 * 1024 + 1];
    assert!(matches!(
        pub_ch.publish_doc(&w.key, "big", big, None).await,
        Err(ChannelError::DocTooLarge { .. })
    ));

    // Forgeries: old seq replayed with a new content, another key, another channel, the
    // signature of a manifest instead of a document.
    forger.debug_publish_doc(&w.key, "catalog", b"old".to_vec(), 1, 10_000).await;
    let other = PublisherSecret::generate();
    forger.debug_publish_doc(&other, "catalog", b"evil".to_vec(), 9, 10_001).await;
    let foreign = DocV1 {
        channel: [7; 32],
        kind: "catalog".into(),
        seq: 9,
        size: 4,
        blake3: *blake3::hash(b"evil").as_bytes(),
    };
    forger.debug_broadcast_doc("catalog", SignedDoc::sign(&w.key, &foreign), 10_002).await;
    let mine = DocV1 {
        channel: client.topic(),
        kind: "catalog".into(),
        seq: 9,
        size: 4,
        blake3: *blake3::hash(b"evil").as_bytes(),
    };
    let honest = SignedDoc::sign(&w.key, &mine);
    let unsigned = SignedDoc { payload: honest.payload.clone(), signature: Vec::new() };
    forger.debug_broadcast_doc("catalog", unsigned, 10_003).await;
    let real_manifest = qbl_core::channel::manifest::SignedManifest::sign(
        &w.key,
        &qbl_core::channel::manifest::ManifestV1 {
            channel: client.topic(),
            version: "1.0.0".into(),
            build_id: String::new(),
            file_name: "a.zip".into(),
            size: 4,
            blake3: [0; 32],
            collection_root: [0; 32],
            notes: String::new(),
            published_at: 1,
        },
    );
    let manifest_body_and_sig = SignedDoc {
        payload: real_manifest.payload,
        signature: real_manifest.signature.clone(),
    };
    let manifest_sig_on_doc = SignedDoc {
        payload: honest.payload.clone(),
        signature: real_manifest.signature,
    };
    forger.debug_broadcast_doc("catalog", manifest_body_and_sig, 10_004).await;
    forger.debug_broadcast_doc("catalog", manifest_sig_on_doc, 10_005).await;
    // The outer kind must equal the signed one.
    forger.debug_broadcast_doc("marks", honest, 10_006).await;
    assert_eq!(next_doc_event(&mut events, Duration::from_secs(5)).await, None);
    assert_eq!(client.document("catalog").as_deref(), Some(&b"v2"[..]));
    assert_eq!(client.document("marks"), None);
    assert_eq!(client.debug_doc_events(), 1, "one header per kind in the log");

    for n in [&f, &c, &p] {
        n.shutdown().await;
    }
}

/// Two documents with the same seq: every node ends with the one of the larger
/// `blake3(payload)`, whatever the order; an exact duplicate makes no event.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn equal_seq_tie_break_and_duplicate() {
    let w = World::new();
    let p = w.node("publisher").await;
    let a = w.node("a").await;
    let pub_ch = w.open(&p, ChannelRole::Publisher, &[]).await;
    let ca = w.open(&a, ChannelRole::Client, &[&p]).await;
    wait_until(TIMEOUT, || async { ca.sources() >= 1 && pub_ch.sources() >= 1 }).await;

    let body = |content: &[u8]| {
        let d = DocV1 {
            channel: ca.topic(),
            kind: "marks".into(),
            seq: 5,
            size: content.len() as u64,
            blake3: *blake3::hash(content).as_bytes(),
        };
        SignedDoc::sign(&w.key, &d).body()
    };
    let (x, y) = (b"x-content".to_vec(), b"y-content".to_vec());
    let (winner, loser) = if body(&x) > body(&y) { (x, y) } else { (y, x) };

    // a: loser first, then winner.
    pub_ch.debug_publish_doc(&w.key, "marks", loser.clone(), 5, 1).await;
    wait_doc(&ca, "marks", &loser).await;
    pub_ch.debug_publish_doc(&w.key, "marks", winner.clone(), 5, 2).await;
    wait_doc(&ca, "marks", &winner).await;

    // b joins later and gets the winner first, then the loser is relayed: no change.
    let b = w.node("b").await;
    let cb = w.open(&b, ChannelRole::Client, &[&p, &a]).await;
    let mut events = cb.subscribe();
    wait_doc(&cb, "marks", &winner).await;
    assert_eq!(next_doc_event(&mut events, TIMEOUT).await.as_deref(), Some("marks"));
    pub_ch.debug_publish_doc(&w.key, "marks", loser.clone(), 5, 3).await;
    pub_ch.debug_publish_doc(&w.key, "marks", winner.clone(), 5, 4).await;
    assert_eq!(next_doc_event(&mut events, Duration::from_secs(5)).await, None, "duplicate and loser: no event");
    assert_eq!(cb.document("marks").as_deref(), Some(&winner[..]));
    assert_eq!(ca.document("marks").as_deref(), Some(&winner[..]));

    for n in [&b, &a, &p] {
        n.shutdown().await;
    }
}

/// The publisher goes offline: a new client gets the document from a seed; after a
/// restart the client still has it without the network.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_publisher_seed_serves_and_restart_keeps() {
    let w = World::new();
    let p = w.node("publisher").await;
    let s = w.node("seed").await;
    let pub_ch = w.open(&p, ChannelRole::Publisher, &[]).await;
    let seed = w.open(&s, ChannelRole::Seed, &[&p]).await;
    wait_until(TIMEOUT, || async { seed.sources() >= 1 && pub_ch.sources() >= 1 }).await;
    let content = vec![42u8; qbl_core::channel::doc::MAX_DOC_BYTES as usize];
    let out = pub_ch.publish_doc(&w.key, "catalog", content.clone(), None).await.unwrap();
    let holder = pub_ch.wait_doc_replicated("catalog", out.seq, Some(TIMEOUT)).await.unwrap();
    assert_eq!(holder, s.endpoint_id());
    pub_ch.close().await;
    p.shutdown().await;

    let c = w.node("client").await;
    let client = w.open(&c, ChannelRole::Client, &[&s]).await;
    wait_doc(&client, "catalog", &content).await;
    client.close().await;
    c.shutdown().await;
    drop(c);

    let c = w.node("client").await;
    let mut opts = ChannelOptions::new(w.tmp.path());
    opts.bootstrap = Vec::new();
    let again = Channel::open_on(&c, &w.id, &w.key.public().display(), opts).await.unwrap();
    assert_eq!(again.document("catalog").as_deref(), Some(&content[..]), "kept across a restart");
    again.close().await;
    c.shutdown().await;
    s.shutdown().await;
}
