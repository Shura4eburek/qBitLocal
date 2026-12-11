//! T055: settings that apply live vs. after a restart; tray "Pause all" / "Resume all".

mod common;

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::store::ShareState;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_flag_and_pause_all() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;

    // Limits apply live and need no restart; relay and DHT do.
    let mut s = a.settings();
    s.upload_limit_kbps = 512;
    s.max_peers_per_share = 3;
    a.set_settings(s.clone()).await.unwrap();
    assert!(!a.restart_required());
    s.use_dht = true;
    a.set_settings(s.clone()).await.unwrap();
    assert!(a.restart_required());
    s.use_dht = false;
    a.set_settings(s.clone()).await.unwrap();
    assert!(!a.restart_required());
    s.relay_url = Some("ftp://nope".into());
    assert!(a.set_settings(s).await.is_err(), "bad relay URL is rejected");

    let src = tmp.path().join("src").join("p.bin");
    write_pseudo_random(&src, MIB, 7);
    let share = a.create_share(&src).await.unwrap();
    let paused_before = tmp.path().join("src").join("q.bin");
    write_pseudo_random(&paused_before, MIB, 9);
    let other = a.create_share(&paused_before).await.unwrap();
    a.pause_share(&qbl_core::id_to_hex(&other.id)).await.unwrap();

    let state = |id: [u8; 32]| {
        let a = a.clone();
        async move {
            a.list_shares().await.unwrap().into_iter().find(|s| s.id == id).unwrap().state
        }
    };
    a.pause_all().await.unwrap();
    assert!(a.is_paused_all());
    assert_eq!(state(share.id).await, ShareState::Paused);
    a.resume_all().await.unwrap();
    assert!(!a.is_paused_all());
    assert_eq!(state(share.id).await, ShareState::Active);
    // A share paused by the user stays paused.
    assert_eq!(state(other.id).await, ShareState::Paused);

    a.shutdown().await;
}
