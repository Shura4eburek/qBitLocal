//! `.qbl` with a file list (specs/005-qbl-file-list): preview without the sender, partial
//! selection, restart, damaged and lying lists.

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::*;
use data_encoding::BASE64;
use iroh::address_lookup::MemoryLookup;
use qbl_core::store::DownloadState;
use qbl_core::{Node, id_to_hex};

const TIMEOUT: Duration = Duration::from_secs(60);
const PREFIX: &str = "qbl-list1:";
/// Different sizes, one of them empty.
const FILES: [(&str, u64); 4] = [("a.bin", 40_000), ("sub/b.bin", 300_000), ("sub/пусто.txt", 0), ("z.bin", 70_001)];

fn make_source(tmp: &Path) -> PathBuf {
    let root = tmp.join("src").join("Папка");
    for (i, (rel, size)) in FILES.iter().enumerate() {
        write_pseudo_random(&root.join(rel), *size, i as u64 + 3);
    }
    root
}

async fn save(node: &Node, id: &str, tmp: &Path) -> String {
    let path = tmp.join("share.qbl");
    node.save_invite(id, &path).await.unwrap();
    std::fs::read_to_string(path).unwrap()
}

/// Rewrites the sizes in the list of a `.qbl` file.
fn change_sizes(text: &str, f: impl FnOnce(&mut Vec<u64>)) -> String {
    use std::io::{Read, Write};
    let (invite, list) = text.trim().split_once('\n').unwrap();
    let packed = BASE64.decode(list.strip_prefix(PREFIX).unwrap().as_bytes()).unwrap();
    let mut raw = Vec::new();
    flate2::read::DeflateDecoder::new(&packed[..]).read_to_end(&mut raw).unwrap();
    let (seq, meta, mut sizes): (Vec<u8>, Vec<u8>, Vec<u64>) = postcard::from_bytes(&raw).unwrap();
    f(&mut sizes);
    let raw = postcard::to_stdvec(&(seq, meta, sizes)).unwrap();
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(&raw).unwrap();
    format!("{invite}\n{PREFIX}{}\n", BASE64.encode(&enc.finish().unwrap()))
}

fn lists_left(d: &Dirs) -> usize {
    std::fs::read_dir(d.data.join("download-lists")).map_or(0, Iterator::count)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_preview_selection_and_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let (da, db) = (dirs(tmp.path(), "a"), dirs(tmp.path(), "b"));
    let src = make_source(tmp.path());
    let a = start(&da, &lookup, None).await;
    let addr = ip_addr(&a);
    let id = id_to_hex(&a.create_share(&src).await.unwrap().id);
    a.shutdown().await;
    drop(a);

    // T020: a share restored after a restart is saved as well.
    let a = start(&da, &lookup, Some(addr)).await;
    let text = save(&a, &id, tmp.path()).await;
    a.shutdown().await;
    drop(a);

    let b = start(&db, &lookup, None).await;
    let preview = b.inspect_invite(&text).await.unwrap();
    assert!(preview.files_known && !preview.list_rejected);
    let got: Vec<(String, u64)> = preview.files.iter().map(|f| (f.path.clone(), f.size)).collect();
    for (rel, size) in FILES {
        assert!(got.contains(&(format!("Папка/{rel}"), size)), "{rel}");
    }
    let picked: Vec<u32> = (0..got.len() as u32).filter(|i| got[*i as usize].0.contains("/sub/")).collect();
    assert_eq!(picked.len(), 2);

    let target = tmp.path().join("dl");
    let rec = b.start_download(&text, Some(target.clone()), Some(picked.clone())).await.unwrap();
    assert_eq!(rec.total_bytes, 300_000);
    assert_eq!(b.start_download(&text, None, None).await.unwrap().id, rec.id);
    assert_eq!(b.list_downloads().await.unwrap().len(), 1);
    assert_eq!(lists_left(&db), 1);
    b.shutdown().await;
    drop(b);

    // The receiver restarts before the sender is back.
    let b = start(&db, &lookup, None).await;
    let a = start(&da, &lookup, Some(addr)).await;
    wait_completed(&b, &rec.id, TIMEOUT).await;
    assert!(same_content(&src.join("sub/b.bin"), &target.join("Папка/sub/b.bin")));
    assert!(target.join("Папка/sub/пусто.txt").exists());
    assert!(!target.join("Папка/a.bin").exists());
    assert_eq!(lists_left(&db), 0);
    b.shutdown().await;
    drop(b);
    a.shutdown().await;
    drop(a);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn damaged_list_falls_back_to_the_invite() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let src = make_source(tmp.path());
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;
    let id = id_to_hex(&a.create_share(&src).await.unwrap().id);
    let text = change_sizes(&save(&a, &id, tmp.path()).await, |s| s[0] += 1);

    let preview = b.inspect_invite(&text).await.unwrap();
    assert!(preview.list_rejected);
    // The sender is online: the list comes from it.
    assert!(preview.files_known);
    assert_eq!(preview.file_count, 4);

    let target = tmp.path().join("dl");
    let rec = b.start_download(&text, Some(target.clone()), None).await.unwrap();
    wait_completed(&b, &rec.id, TIMEOUT).await;
    for (rel, _) in FILES {
        assert!(same_content(&src.join(rel), &target.join("Папка").join(rel)), "{rel}");
    }
    b.shutdown().await;
    a.shutdown().await;
}

/// The sum is right, single sizes are not: the files are still correct, and so is the total.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lying_sizes_are_corrected() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let src = make_source(tmp.path());
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;
    let id = id_to_hex(&a.create_share(&src).await.unwrap().id);
    let text = save(&a, &id, tmp.path()).await;
    let honest = b.inspect_invite(&text).await.unwrap();
    let big = honest.files.iter().position(|f| f.size == 300_000).unwrap();
    let small = honest.files.iter().position(|f| f.size == 40_000).unwrap();
    let text = change_sizes(&text, |s| s.swap(big, small));

    let preview = b.inspect_invite(&text).await.unwrap();
    assert!(!preview.list_rejected);
    assert_eq!(preview.files[big].size, 40_000);

    let target = tmp.path().join("dl");
    let rec = b.start_download(&text, Some(target.clone()), Some(vec![big as u32])).await.unwrap();
    assert_eq!(rec.total_bytes, 40_000);
    wait_completed(&b, &rec.id, TIMEOUT).await;
    assert!(same_content(&src.join("sub/b.bin"), &target.join("Папка/sub/b.bin")));
    let list = b.list_downloads().await.unwrap();
    assert_eq!(list[0].total_bytes, 300_000);
    assert_eq!(list[0].downloaded_bytes, 300_000);
    assert_eq!(list[0].state, DownloadState::Completed);
    b.shutdown().await;
    a.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopped_share_is_not_saved() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let src = make_source(tmp.path());
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let id = id_to_hex(&a.create_share(&src).await.unwrap().id);
    a.stop_share(&id).await.unwrap();
    let path = tmp.path().join("x.qbl");
    assert!(a.save_invite(&id, &path).await.is_err());
    assert!(!path.exists());
    a.shutdown().await;
}

/// Understated sizes must not switch off the speed limit (and the free space checks):
/// the receiver notices the extra data and asks the sender for proven sizes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn understated_sizes_do_not_lift_the_limits() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let src = tmp.path().join("src").join("dir");
    write_pseudo_random(&src.join("big.bin"), 8 * MIB, 5);
    write_pseudo_random(&src.join("small.bin"), 10, 6);
    let db = dirs(tmp.path(), "b");
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&db, &lookup, None).await;
    let mut s = b.settings();
    s.download_limit_kbps = 2048;
    b.set_settings(s).await.unwrap();
    let id = id_to_hex(&a.create_share(&src).await.unwrap().id);
    let text = change_sizes(&save(&a, &id, tmp.path()).await, |s| s.swap(0, 1));
    let preview = b.inspect_invite(&text).await.unwrap();
    let big = preview.files.iter().position(|f| f.path.ends_with("big.bin")).unwrap();
    assert_eq!(preview.files[big].size, 10);

    let target = tmp.path().join("dl");
    let t = std::time::Instant::now();
    let rec = b.start_download(&text, Some(target.clone()), Some(vec![big as u32])).await.unwrap();
    // The real total is known while the file is still being downloaded.
    wait_download(&b, &rec.id, "real total", TIMEOUT, |r| {
        assert_ne!(r.state, DownloadState::Completed, "finished before the sizes were fixed");
        r.total_bytes == 8 * MIB
    })
    .await;
    wait_completed(&b, &rec.id, TIMEOUT).await;
    assert!(t.elapsed() > Duration::from_millis(2500), "{:?}", t.elapsed());
    assert!(same_content(&src.join("big.bin"), &target.join("dir/big.bin")));
    assert_eq!(lists_left(&db), 0);
    b.shutdown().await;
    a.shutdown().await;
}
