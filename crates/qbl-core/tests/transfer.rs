//! T022: file and folder A→B on localhost, byte-for-byte; subset selection (FR-011).

mod common;

use std::time::Duration;

use common::*;
use iroh::address_lookup::MemoryLookup;

const TIMEOUT: Duration = Duration::from_secs(120);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn single_file_a_to_b() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;

    let src = tmp.path().join("src").join("видео файл.bin");
    write_pseudo_random(&src, 8 * MIB + 123, 1);
    let share = a.create_share(&src).await.unwrap();
    assert_eq!(share.file_count, 1);
    let invite = a.share_invite_text(&qbl_core::id_to_hex(&share.id)).await.unwrap();

    let preview = b.inspect_invite(&invite).await.unwrap();
    assert_eq!(preview.size, 8 * MIB + 123);

    let target = tmp.path().join("dl");
    let rec = b.start_download(&invite, Some(target.clone()), None).await.unwrap();
    // Opening the same invite again returns the existing download.
    let again = b.start_download(&invite, Some(target.clone()), None).await.unwrap();
    assert_eq!(again.id, rec.id);

    wait_completed(&b, &rec.id, TIMEOUT).await;
    assert!(same_content(&src, &target.join("видео файл.bin")));
    assert_eq!(b.list_downloads().await.unwrap().len(), 1);

    b.shutdown().await;
    a.shutdown().await;
}

/// The sender does not answer: name, size and file count still come from the invite.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inspect_without_sender_keeps_file_count() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;
    let root = tmp.path().join("src").join("dir");
    for i in 0..3u64 {
        write_pseudo_random(&root.join(format!("{i}.bin")), 1000, i + 1);
    }
    let share = a.create_share(&root).await.unwrap();
    let invite = a.share_invite_text(&qbl_core::id_to_hex(&share.id)).await.unwrap();
    a.shutdown().await;

    let preview = b.inspect_invite(&invite).await.unwrap();
    assert!(!preview.files_known);
    assert!(preview.files.is_empty());
    assert_eq!(preview.file_count, 3);
    b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nested_folder_and_subset() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;
    let c = start(&dirs(tmp.path(), "c"), &lookup, None).await;

    let root = tmp.path().join("src").join("Папка");
    let rels = ["a.txt", "вложенная/b.bin", "вложенная/глубже/c.bin", "日本語.dat"];
    for (i, rel) in rels.iter().enumerate() {
        write_pseudo_random(&root.join(rel), (i as u64 + 1) * 300_000, i as u64 + 7);
    }
    let share = a.create_share(&root).await.unwrap();
    assert_eq!(share.file_count, rels.len() as u32);
    let invite = a.share_invite_text(&qbl_core::id_to_hex(&share.id)).await.unwrap();

    // Full folder to B.
    let target_b = tmp.path().join("dl_b");
    let rec = b.start_download(&invite, Some(target_b.clone()), None).await.unwrap();
    wait_completed(&b, &rec.id, TIMEOUT).await;
    for rel in rels {
        assert!(
            same_content(&root.join(rel), &target_b.join("Папка").join(rel)),
            "mismatch: {rel}"
        );
    }

    // Subset to C: only the files whose names contain "b.bin" / "日本語".
    let preview = c.inspect_invite(&invite).await.unwrap();
    assert!(preview.files_known);
    let picked: Vec<u32> = preview
        .files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.path.ends_with("b.bin") || f.path.contains("日本語"))
        .map(|(i, _)| i as u32)
        .collect();
    assert_eq!(picked.len(), 2);
    let target_c = tmp.path().join("dl_c");
    let rec = c
        .start_download(&invite, Some(target_c.clone()), Some(picked))
        .await
        .unwrap();
    wait_completed(&c, &rec.id, TIMEOUT).await;
    let base = target_c.join("Папка");
    assert!(same_content(&root.join("вложенная/b.bin"), &base.join("вложенная/b.bin")));
    assert!(same_content(&root.join("日本語.dat"), &base.join("日本語.dat")));
    assert!(!base.join("a.txt").exists());
    assert!(!base.join("вложенная/глубже/c.bin").exists());

    c.shutdown().await;
    b.shutdown().await;
    a.shutdown().await;
}
