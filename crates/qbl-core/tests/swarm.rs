//! T034: B downloaded, A paused → C gets the share from B; a forged `Stopped` is ignored;
//! A's real `Stopped` makes B stop serving.

mod common;

use std::time::Duration;

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::id_to_hex;
use qbl_core::store::DownloadState;

const TIMEOUT: Duration = Duration::from_secs(120);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn receivers_serve_each_other_and_stop_is_signed() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;
    let c = start(&dirs(tmp.path(), "c"), &lookup, None).await;
    assert!(b.settings().keep_seeding_after_complete);

    let src = tmp.path().join("src").join("swarm.bin");
    write_pseudo_random(&src, 6 * MIB, 11);
    let share = a.create_share(&src).await.unwrap();
    let sid = id_to_hex(&share.id);
    let invite = a.share_invite_text(&sid).await.unwrap();

    // B downloads from A and becomes a seed.
    let rec = b
        .start_download(&invite, Some(tmp.path().join("dl_b")), None)
        .await
        .unwrap();
    wait_completed(&b, &rec.id, TIMEOUT).await;

    // A pauses: only B can serve now.
    a.pause_share(&sid).await.unwrap();
    let target_c = tmp.path().join("dl_c");
    let rec_c = c.start_download(&invite, Some(target_c.clone()), None).await.unwrap();
    wait_completed(&c, &rec_c.id, TIMEOUT).await;
    assert!(same_content(&src, &target_c.join("swarm.bin")));
    let b_peers_seen = c.peers_of(&sid).await.unwrap();
    assert!(
        b_peers_seen.iter().any(|p| p.endpoint_id == b.endpoint_id().to_string()),
        "C should list B as a source: {b_peers_seen:?}"
    );

    // C forges a Stopped (signed by C, not by A): B keeps serving.
    c.debug_broadcast_stopped(&sid).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let d = start(&dirs(tmp.path(), "d"), &lookup, None).await;
    let target_d = tmp.path().join("dl_d");
    // Remove C from the picture so that only B can serve D.
    c.remove_download(&sid, false).await.unwrap();
    let rec_d = d.start_download(&invite, Some(target_d.clone()), None).await.unwrap();
    wait_completed(&d, &rec_d.id, TIMEOUT).await;
    assert!(same_content(&src, &target_d.join("swarm.bin")));
    d.remove_download(&sid, false).await.unwrap();

    // A really stops the share: B stops serving, its file stays.
    a.stop_share(&sid).await.unwrap();
    wait_until(TIMEOUT, || async {
        b.list_downloads()
            .await
            .unwrap()
            .iter()
            .any(|r| r.id == share.id && !r.seeding)
    })
    .await;
    assert!(tmp.path().join("dl_b").join("swarm.bin").exists());

    let e = start(&dirs(tmp.path(), "e"), &lookup, None).await;
    let rec_e = e
        .start_download(&invite, Some(tmp.path().join("dl_e")), None)
        .await
        .unwrap();
    // Nobody serves the share any more.
    tokio::time::sleep(Duration::from_secs(6)).await;
    let state = e
        .list_downloads()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.id == rec_e.id)
        .unwrap()
        .state;
    assert!(
        matches!(state, DownloadState::WaitingForPeers | DownloadState::Connecting),
        "{state:?}"
    );

    for n in [e, d, c, b, a] {
        n.shutdown().await;
    }
}
