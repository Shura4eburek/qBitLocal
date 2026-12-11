//! T076 / SC-004: a big file survives 3+ interruptions (receiver restarts and a paused
//! sender) with a byte-exact result. Ignored by default (tens of GB, minutes):
//!
//! ```text
//! QBL_BIG_DIR=D:\qbl-bigtest QBL_BIG_GB=20 cargo test --release -p qbl-core --test big_transfer -- --ignored --nocapture
//! ```

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::id_to_hex;
use qbl_core::store::DownloadState;

const TIMEOUT: Duration = Duration::from_secs(4 * 3600);

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore]
async fn big_file_survives_interruptions() {
    let root = PathBuf::from(std::env::var("QBL_BIG_DIR").expect("QBL_BIG_DIR"));
    let gb: u64 = std::env::var("QBL_BIG_GB").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    let size = gb * 1024 * MIB;
    std::fs::create_dir_all(&root).unwrap();
    let tmp = tempfile::tempdir_in(&root).unwrap();
    let lookup = MemoryLookup::new();
    let t0 = Instant::now();

    let src = tmp.path().join("src").join("big.bin");
    write_pseudo_random(&src, size, 4242);
    eprintln!("source of {gb} GB written in {:?}", t0.elapsed());

    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let share = a.create_share(&src).await.unwrap();
    let sid = id_to_hex(&share.id);
    let invite = a.share_invite_text(&sid).await.unwrap();
    eprintln!("share created at {:?}", t0.elapsed());

    let db = dirs(tmp.path(), "b");
    let target = tmp.path().join("dl_b");
    let mut b = start(&db, &lookup, None).await;
    let rec = b.start_download(&invite, Some(target.clone()), None).await.unwrap();

    // Three receiver restarts at 25/50/75%, a paused sender in between.
    for (i, pct) in [25u64, 50, 75].into_iter().enumerate() {
        let mark = size * pct / 100;
        let got = wait_download(&b, &rec.id, "progress", TIMEOUT, |r| {
            r.downloaded_bytes >= mark || r.state == DownloadState::Completed
        })
        .await;
        assert!(got.state != DownloadState::Completed, "finished before interruption {i}");
        eprintln!("{pct}% at {:?}: restarting the receiver", t0.elapsed());
        b.shutdown().await;
        drop(b);
        if i == 1 {
            a.pause_share(&sid).await.unwrap();
            tokio::time::sleep(Duration::from_secs(3)).await;
            a.resume_share(&sid).await.unwrap();
            eprintln!("sender paused and resumed");
        }
        b = start(&db, &lookup, None).await;
    }

    wait_completed(&b, &rec.id, TIMEOUT).await;
    eprintln!("completed at {:?}, comparing", t0.elapsed());
    assert!(same_content(&src, &target.join("big.bin")), "content differs");
    eprintln!("identical, total {:?}", t0.elapsed());

    b.shutdown().await;
    a.shutdown().await;
}
