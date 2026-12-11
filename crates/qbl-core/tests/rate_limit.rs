//! T053: global speed limits. Upload and download limits hold the average rate (±10%),
//! a changed limit applies to a running transfer.

mod common;

use std::time::{Duration, Instant};

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::{Node, id_to_hex};

const SIZE: u64 = 8 * MIB;
/// 2 MiB/s → 8 MiB in 4 s.
const LIMIT_KBPS: u64 = 2048;
const EXPECTED: f64 = 4.0;

async fn set_limits(node: &Node, down_kbps: u64, up_kbps: u64) {
    let mut s = node.settings();
    s.download_limit_kbps = down_kbps;
    s.upload_limit_kbps = up_kbps;
    node.set_settings(s).await.unwrap();
}

/// Shares a fresh file on `from`, downloads it on `to`, returns the duration.
async fn timed_transfer(tmp: &std::path::Path, from: &Node, to: &Node, tag: &str, seed: u64) -> f64 {
    let src = tmp.join(format!("src_{tag}")).join("limited.bin");
    write_pseudo_random(&src, SIZE, seed);
    let share = from.create_share(&src).await.unwrap();
    let invite = from.share_invite_text(&id_to_hex(&share.id)).await.unwrap();
    let started = Instant::now();
    let rec = to
        .start_download(&invite, Some(tmp.join(format!("dl_{tag}"))), None)
        .await
        .unwrap();
    wait_completed(to, &rec.id, Duration::from_secs(60)).await;
    started.elapsed().as_secs_f64()
}

fn assert_rate(secs: f64, what: &str) {
    // Lower bound is strict (the limit must hold); the upper one allows connection setup.
    assert!(secs >= EXPECTED * 0.9, "{what}: {secs:.2} s is faster than the limit");
    assert!(secs <= EXPECTED * 1.1 + 1.5, "{what}: {secs:.2} s is too slow");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn upload_and_download_limits_hold_and_change_live() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;

    // Unlimited baseline is far faster than the limit.
    let free = timed_transfer(tmp.path(), &a, &b, "free", 10).await;
    assert!(free < EXPECTED / 2.0, "baseline {free:.2} s");

    // Upload limit on the sender.
    set_limits(&a, 0, LIMIT_KBPS).await;
    let up = timed_transfer(tmp.path(), &a, &b, "up", 20).await;
    assert_rate(up, "upload limit");
    set_limits(&a, 0, 0).await;

    // Download limit on the receiver.
    set_limits(&b, LIMIT_KBPS, 0).await;
    let down = timed_transfer(tmp.path(), &a, &b, "down", 30).await;
    assert_rate(down, "download limit");

    // Live change: 1 MiB/s would need 8 s; lifting the limit after 1.5 s finishes early.
    set_limits(&b, 1024, 0).await;
    let src = tmp.path().join("src_live").join("limited.bin");
    write_pseudo_random(&src, SIZE, 40);
    let share = a.create_share(&src).await.unwrap();
    let invite = a.share_invite_text(&id_to_hex(&share.id)).await.unwrap();
    let started = Instant::now();
    let rec = b
        .start_download(&invite, Some(tmp.path().join("dl_live")), None)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let partial = b
        .list_downloads()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.id == rec.id)
        .unwrap()
        .downloaded_bytes;
    assert!(partial < SIZE / 2, "limit 1 MiB/s, but {partial} bytes in 1.5 s");
    set_limits(&b, 0, 0).await;
    wait_completed(&b, &rec.id, Duration::from_secs(60)).await;
    let live = started.elapsed().as_secs_f64();
    assert!(live < 5.0, "lifted limit should finish early, took {live:.2} s");

    a.shutdown().await;
    b.shutdown().await;
}
