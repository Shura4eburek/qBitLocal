//! T023: resume after the receiver restarts; sender offline → WaitingForPeers → continues.

mod common;

use std::time::Duration;

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::id_to_hex;
use qbl_core::store::DownloadState;

const TIMEOUT: Duration = Duration::from_secs(300);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn receiver_restart_resumes_without_refetch() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let db = dirs(tmp.path(), "b");
    let b = start(&db, &lookup, None).await;

    let size = 256 * MIB;
    let src = tmp.path().join("src").join("big.bin");
    write_pseudo_random(&src, size, 42);
    let share = a.create_share(&src).await.unwrap();
    let share_id = id_to_hex(&share.id);
    let invite = a.share_invite_text(&share_id).await.unwrap();

    let target = tmp.path().join("dl");
    let rec = b.start_download(&invite, Some(target.clone()), None).await.unwrap();
    let partial = wait_download(&b, &rec.id, "partial", TIMEOUT, |r| {
        r.downloaded_bytes >= size / 10 || r.state == DownloadState::Completed
    })
    .await;
    b.shutdown().await;
    drop(b);
    if partial.state == DownloadState::Completed {
        eprintln!("transfer finished before the interruption; resume not exercised");
        a.shutdown().await;
        return;
    }
    let partial_bytes = partial.downloaded_bytes;
    assert!(partial_bytes < size);

    let b = start(&db, &lookup, None).await;
    let done = wait_completed(&b, &rec.id, TIMEOUT).await;
    assert_eq!(done.downloaded_bytes, size);
    assert!(same_content(&src, &target.join("big.bin")));

    // A sent at most the whole file plus a small overhead (chunk granularity, the
    // request in flight at shutdown), i.e. the received part was not fetched again.
    let uploaded = a
        .list_shares()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.id == share.id)
        .unwrap()
        .uploaded_bytes;
    if uploaded > 0 {
        assert!(
            uploaded < size + size / 20,
            "uploaded {uploaded} bytes for a {size}-byte file (partial was {partial_bytes})"
        );
    }

    b.shutdown().await;
    a.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sender_offline_then_back() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let da = dirs(tmp.path(), "a");
    let a = start(&da, &lookup, None).await;
    let a_addr = ip_addr(&a);

    let src = tmp.path().join("src").join("file.bin");
    write_pseudo_random(&src, 4 * MIB, 5);
    let share = a.create_share(&src).await.unwrap();
    let invite = a.share_invite_text(&id_to_hex(&share.id)).await.unwrap();
    a.shutdown().await;
    drop(a);

    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;
    let target = tmp.path().join("dl");
    let rec = b.start_download(&invite, Some(target.clone()), None).await.unwrap();
    wait_download(&b, &rec.id, "WaitingForPeers", TIMEOUT, |r| {
        r.state == DownloadState::WaitingForPeers
    })
    .await;

    // A comes back on the same address; the share is restored at start.
    let a = start(&da, &lookup, Some(a_addr)).await;
    wait_completed(&b, &rec.id, TIMEOUT).await;
    assert!(same_content(&src, &target.join("file.bin")));

    b.shutdown().await;
    a.shutdown().await;
}
