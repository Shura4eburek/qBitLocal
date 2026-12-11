//! Preparing a share can be cancelled while its files are being hashed.

mod common;

use std::time::Duration;

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::CoreError;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn share_preparation_can_be_cancelled() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let src = tmp.path().join("src").join("big.bin");
    write_pseudo_random(&src, 1024 * MIB, 91);

    let node = a.clone();
    let path = src.clone();
    let task = tokio::spawn(async move { node.create_share(&path).await });
    // Cancel as soon as the preparation is registered.
    wait_until(Duration::from_secs(30), || async { a.cancel_share_create(&src) }).await;
    let res = task.await.unwrap();
    assert!(matches!(res, Err(CoreError::Cancelled)), "{res:?}");
    assert!(a.list_shares().await.unwrap().is_empty());
    assert!(!a.cancel_share_create(&src), "nothing left to cancel");

    // The same path can be shared afterwards.
    let rec = a.create_share(&src).await.unwrap();
    assert_eq!(rec.total_size, 1024 * MIB);
    a.shutdown().await;
}
