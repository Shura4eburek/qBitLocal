//! T035: `max_peers_per_share = 1` → the second receiver is queued and gets the slot
//! later; idle connections are closed after the (test) timeout.

mod common;

use std::time::Duration;

use common::*;
use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::presets;
use iroh::{Endpoint, RelayMode};
use qbl_core::id_to_hex;
use qbl_core::store::DownloadState;

const TIMEOUT: Duration = Duration::from_secs(180);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn second_receiver_waits_in_queue() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    // B does not serve its partial copy (T066): only A's slot matters here.
    let b = start_with(&dirs(tmp.path(), "b"), &lookup, |c| c.serve_partial = false).await;
    let c = start(&dirs(tmp.path(), "c"), &lookup, None).await;
    // Only the sender may serve: receivers do not seed in this test.
    for n in [&b, &c] {
        let mut s = n.settings();
        s.keep_seeding_after_complete = false;
        n.set_settings(s).await.unwrap();
    }
    let mut s = a.settings();
    s.max_peers_per_share = 1;
    a.set_settings(s).await.unwrap();

    let src = tmp.path().join("src").join("big.bin");
    write_pseudo_random(&src, 128 * MIB, 3);
    let share = a.create_share(&src).await.unwrap();
    let sid = id_to_hex(&share.id);
    let invite = a.share_invite_text(&sid).await.unwrap();

    let rec_b = b
        .start_download(&invite, Some(tmp.path().join("dl_b")), None)
        .await
        .unwrap();
    wait_download(&b, &rec_b.id, "B started", TIMEOUT, |r| {
        r.downloaded_bytes > 0 || r.state == DownloadState::Completed
    })
    .await;

    let rec_c = c
        .start_download(&invite, Some(tmp.path().join("dl_c")), None)
        .await
        .unwrap();
    // B holds the only slot (while downloading and until its idle connection closes).
    // (`Queued` is also the initial state, so wait for the queue position itself.)
    wait_until(TIMEOUT, || async { c.download_queue_pos(&rec_c.id) == Some(1) }).await;
    let state = c
        .list_downloads()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.id == rec_c.id)
        .unwrap()
        .state;
    assert_eq!(state, DownloadState::Queued);
    let peers = a.peers_of(&sid).await.unwrap();
    assert!(
        peers.iter().any(|p| p.endpoint_id == c.endpoint_id().to_string()
            && p.state == qbl_core::events::PeerState::Queued),
        "A should show C as queued: {peers:?}"
    );

    wait_completed(&b, &rec_b.id, TIMEOUT).await;
    wait_completed(&c, &rec_c.id, TIMEOUT).await;
    assert!(same_content(&src, &tmp.path().join("dl_c").join("big.bin")));

    for n in [c, b, a] {
        n.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_connection_is_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start_with_idle(&dirs(tmp.path(), "a"), &lookup, Duration::from_secs(1)).await;

    // A bare client that connects and then does nothing.
    let client = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let conn = client
        .connect(a.endpoint_addr(), iroh_blobs::ALPN)
        .await
        .unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(6), conn.closed()).await;
    assert!(closed.is_ok(), "the provider should close an idle connection");

    client.close().await;
    a.shutdown().await;
}
