//! T066–T069: receivers serve the parts they already have; seeds are found without
//! the sender; the sender sees receivers' progress; a seed offline during `Stopped`
//! learns about it later.

mod common;

use std::time::Duration;

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::store::DownloadRecord;
use qbl_core::{MemoryRendezvous, Node, id_to_hex};

const TIMEOUT: Duration = Duration::from_secs(120);

async fn record(node: &Node, id: &[u8; 32]) -> DownloadRecord {
    node.list_downloads()
        .await
        .unwrap()
        .into_iter()
        .find(|r| &r.id == id)
        .unwrap()
}

async fn set_upload_limit(node: &Node, kbps: u64) {
    let mut s = node.settings();
    s.upload_limit_kbps = kbps;
    node.set_settings(s).await.unwrap();
}

/// SC-005 / FR-008 / FR-014: C gets data that only partial B has; A sees B's progress.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn partial_receiver_serves_others() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let rv = MemoryRendezvous::default();
    let a = start_rv(&dirs(tmp.path(), "a"), &lookup, &rv).await;
    let b = start_rv(&dirs(tmp.path(), "b"), &lookup, &rv).await;
    let c = start_rv(&dirs(tmp.path(), "c"), &lookup, &rv).await;

    let src = tmp.path().join("src").join("part.bin");
    write_pseudo_random(&src, 16 * MIB, 51);
    let share = a.create_share(&src).await.unwrap();
    let sid = id_to_hex(&share.id);
    let invite = a.share_invite_text(&sid).await.unwrap();
    set_upload_limit(&a, 2048).await;

    let rec_b = b
        .start_download(&invite, Some(tmp.path().join("dl_b")), None)
        .await
        .unwrap();
    wait_until(TIMEOUT, || async { record(&b, &rec_b.id).await.downloaded_bytes >= 6 * MIB }).await;

    // FR-014: the sender sees how far B got.
    let peers = a.peers_of(&sid).await.unwrap();
    let pb = peers
        .iter()
        .find(|p| p.endpoint_id == b.endpoint_id().to_string())
        .unwrap_or_else(|| panic!("A should list B: {peers:?}"));
    let progress = pb.progress.expect("progress of B");
    assert!(progress > 0.2 && progress < 1.0, "{progress}");
    // FR-005 / ipc.md: round-trip time is measured on both sides.
    assert!(pb.rtt_ms.is_some(), "A should know the RTT to B: {pb:?}");
    let pa = b.peers_of(&sid).await.unwrap();
    assert!(
        pa.iter().any(|p| p.endpoint_id == a.endpoint_id().to_string() && p.rtt_ms.is_some()),
        "B should know the RTT to A: {pa:?}"
    );

    // A pauses: from now on only B (partial) can serve C.
    a.pause_share(&sid).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let have_b = record(&b, &rec_b.id).await.downloaded_bytes;
    assert!(have_b < 16 * MIB, "B finished too early");
    let target_c = tmp.path().join("dl_c");
    let rec_c = c.start_download(&invite, Some(target_c.clone()), None).await.unwrap();
    wait_until(TIMEOUT, || async {
        record(&c, &rec_c.id).await.downloaded_bytes >= have_b * 8 / 10
    })
    .await;

    // A comes back: everybody completes with the right content.
    set_upload_limit(&a, 0).await;
    a.resume_share(&sid).await.unwrap();
    wait_completed(&b, &rec_b.id, TIMEOUT).await;
    wait_completed(&c, &rec_c.id, TIMEOUT).await;
    assert!(same_content(&src, &target_c.join("part.bin")));
    assert!(same_content(&src, &tmp.path().join("dl_b").join("part.bin")));

    for n in [c, b, a] {
        n.shutdown().await;
    }
}

/// FR-008 / US1-AC5 / FR-010: the sender goes offline, C still finds seed B by the
/// share rendezvous; B, offline while A stops the share, stops seeding after it returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seeds_found_without_sender_and_learn_about_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let rv = MemoryRendezvous::default();
    let a = start_rv(&dirs(tmp.path(), "a"), &lookup, &rv).await;
    let b_dirs = dirs(tmp.path(), "b");
    let b = start_rv(&b_dirs, &lookup, &rv).await;

    let src = tmp.path().join("src").join("seed.bin");
    write_pseudo_random(&src, 4 * MIB, 61);
    let share = a.create_share(&src).await.unwrap();
    let sid = id_to_hex(&share.id);
    let invite = a.share_invite_text(&sid).await.unwrap();
    let rec_b = b
        .start_download(&invite, Some(tmp.path().join("dl_b")), None)
        .await
        .unwrap();
    wait_completed(&b, &rec_b.id, TIMEOUT).await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    // A goes offline; its invite lists only A.
    let a_dirs = dirs(tmp.path(), "a");
    a.shutdown().await;
    drop(a);
    let c = start_rv(&dirs(tmp.path(), "c"), &lookup, &rv).await;
    let target_c = tmp.path().join("dl_c");
    let rec_c = c.start_download(&invite, Some(target_c.clone()), None).await.unwrap();
    wait_completed(&c, &rec_c.id, TIMEOUT).await;
    assert!(same_content(&src, &target_c.join("seed.bin")));
    c.remove_download(&sid, false).await.unwrap();
    c.shutdown().await;

    // B goes offline, A comes back and stops the share.
    b.shutdown().await;
    drop(b);
    let a = start_rv(&a_dirs, &lookup, &rv).await;
    a.stop_share(&sid).await.unwrap();

    // B returns and asks A: the signed answer stops its seeding.
    let b = start_rv(&b_dirs, &lookup, &rv).await;
    assert!(record(&b, &rec_b.id).await.seeding);
    wait_until(Duration::from_secs(60), || async { !record(&b, &rec_b.id).await.seeding }).await;
    assert!(tmp.path().join("dl_b").join("seed.bin").exists());

    for n in [b, a] {
        n.shutdown().await;
    }
}

/// Edge case "not enough space": the disk fills up during the transfer → the download
/// pauses; with space again it resumes and completes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn download_pauses_when_disk_fills_during_transfer() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use qbl_core::store::DownloadState;

    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let space = Arc::new(AtomicU64::new(u64::MAX / 2));
    let s = space.clone();
    let c = start_with(&dirs(tmp.path(), "c"), &lookup, move |cfg| cfg.free_space = Some(s)).await;

    let src = tmp.path().join("src").join("disk.bin");
    write_pseudo_random(&src, 16 * MIB, 71);
    let share = a.create_share(&src).await.unwrap();
    let sid = id_to_hex(&share.id);
    let invite = a.share_invite_text(&sid).await.unwrap();
    set_upload_limit(&a, 2048).await;

    let target = tmp.path().join("dl_c");
    let rec = c.start_download(&invite, Some(target.clone()), None).await.unwrap();
    wait_until(TIMEOUT, || async { record(&c, &rec.id).await.downloaded_bytes >= 2 * MIB }).await;
    space.store(MIB, Ordering::Relaxed);
    wait_until(TIMEOUT, || async { record(&c, &rec.id).await.state == DownloadState::Paused }).await;
    assert!(record(&c, &rec.id).await.downloaded_bytes < 16 * MIB);

    space.store(u64::MAX / 2, Ordering::Relaxed);
    set_upload_limit(&a, 0).await;
    c.resume_download(&sid).await.unwrap();
    wait_completed(&c, &rec.id, TIMEOUT).await;
    assert!(same_content(&src, &target.join("disk.bin")));

    for n in [c, a] {
        n.shutdown().await;
    }
}

/// SC-005: both receivers download at the same time, the first one started earlier:
/// the second takes at least 30% from the first (so the sender uploads less than
/// two copies minus 30%).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn second_receiver_takes_from_first_while_both_download() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;
    let c = start(&dirs(tmp.path(), "c"), &lookup, None).await;

    let size = 24 * MIB;
    let src = tmp.path().join("src").join("both.bin");
    write_pseudo_random(&src, size, 81);
    let share = a.create_share(&src).await.unwrap();
    let sid = id_to_hex(&share.id);
    let invite = a.share_invite_text(&sid).await.unwrap();
    set_upload_limit(&a, 3072).await;

    let rec_b = b
        .start_download(&invite, Some(tmp.path().join("dl_b")), None)
        .await
        .unwrap();
    wait_until(TIMEOUT, || async { record(&b, &rec_b.id).await.downloaded_bytes >= 12 * MIB }).await;
    let target_c = tmp.path().join("dl_c");
    let rec_c = c.start_download(&invite, Some(target_c.clone()), None).await.unwrap();
    wait_completed(&b, &rec_b.id, TIMEOUT).await;
    wait_completed(&c, &rec_c.id, TIMEOUT).await;
    assert!(same_content(&src, &target_c.join("both.bin")));

    let sent_by_a = a
        .list_shares()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.id == share.id)
        .unwrap()
        .uploaded_bytes;
    let from_b = (2 * size).saturating_sub(sent_by_a);
    eprintln!("SC-005: A sent {} KiB, C took {} KiB of {} from B", sent_by_a / 1024, from_b / 1024, size / 1024);
    assert!(
        from_b * 10 >= size * 3,
        "C got only {} MiB of {} from B (A sent {} MiB)",
        from_b / MIB,
        size / MIB,
        sent_by_a / MIB
    );

    for n in [c, b, a] {
        n.shutdown().await;
    }
}
