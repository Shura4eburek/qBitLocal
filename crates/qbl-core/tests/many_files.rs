//! A folder with tens of thousands of files is shared and downloaded completely.

mod common;

use std::time::{Duration, Instant};

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::id_to_hex;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn folder_with_many_files_downloads() {
    let n: usize = std::env::var("QBL_MANY_FILES").ok().and_then(|v| v.parse().ok()).unwrap_or(5_000);
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;

    let src = tmp.path().join("src").join("many");
    for i in 0..n {
        let dir = src.join(format!("d{:03}", i % 200));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("f{i}.bin")), format!("file {i} ").repeat(1 + i % 50)).unwrap();
    }
    let t0 = Instant::now();
    let share = a.create_share(&src).await.unwrap();
    eprintln!("shared {n} files in {:?}", t0.elapsed());
    let sid = id_to_hex(&share.id);
    let invite = a.share_invite_text(&sid).await.unwrap();

    let t = Instant::now();
    let preview = b.inspect_invite(&invite).await.unwrap();
    eprintln!("inspected in {:?}, list known: {}", t.elapsed(), preview.files_known);
    // The count comes from the invite, whether the list arrived in time or not.
    assert_eq!(preview.file_count as usize, n);

    // The `.qbl` file with the list: saved and opened within the limits of specs/005.
    let qbl = tmp.path().join("many.qbl");
    let t = Instant::now();
    a.save_invite(&sid, &qbl).await.unwrap();
    let text = std::fs::read_to_string(&qbl).unwrap();
    eprintln!("saved .qbl in {:?}: {} bytes", t.elapsed(), text.len());
    assert!(t.elapsed() < Duration::from_secs(5));
    assert!(text.len() < 10_000_000);
    let t = Instant::now();
    let preview = b.inspect_invite(&text).await.unwrap();
    eprintln!("opened .qbl in {:?}", t.elapsed());
    assert!(t.elapsed() < Duration::from_secs(3));
    assert_eq!(preview.files.len(), n);

    // By link or by `.qbl` (QBL_MANY_FROM=qbl).
    let from_qbl = std::env::var("QBL_MANY_FROM").is_ok_and(|v| v == "qbl");
    let invite = if from_qbl { text } else { invite };
    let t1 = Instant::now();
    let target = tmp.path().join("dl");
    let rec = b.start_download(&invite, Some(target.clone()), None).await.unwrap();
    let done = wait_download(&b, &rec.id, "many files", Duration::from_secs(1200), |r| {
        r.state == qbl_core::store::DownloadState::Completed
    })
    .await;
    eprintln!("downloaded in {:?}: {} bytes", t1.elapsed(), done.downloaded_bytes);
    assert!(same_content(&src.join("d007").join("f7.bin"), &target.join("many").join("d007").join("f7.bin")));

    b.shutdown().await;
    a.shutdown().await;
}
