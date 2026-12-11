//! T042: rooms without a central server. A, B, C chat; C catches up after being offline;
//! B and C keep working without the creator; the member limit and unknown IDs are refused.

mod common;

use std::time::Duration;

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::{CoreError, Node};

const TIMEOUT: Duration = Duration::from_secs(30);

fn texts(node: &Node, room: &str) -> Vec<String> {
    node.room_messages(room, None, 500)
        .unwrap()
        .into_iter()
        .filter(|e| e["body"]["type"] == "Chat")
        .map(|e| e["body"]["text"].as_str().unwrap().to_owned())
        .collect()
}

async fn wait_text(node: &Node, room: &str, text: &str, timeout: Duration) {
    let started = std::time::Instant::now();
    while started.elapsed() < timeout {
        if texts(node, room).iter().any(|t| t == text) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{text:?} not received; have {:?}", texts(node, room));
}

async fn wait_online(node: &Node, room: &str, count: usize) {
    wait_until(TIMEOUT, || async { node.room_presence(room).unwrap().len() >= count }).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rooms_chat_catch_up_and_survive_the_creator() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;
    let dc = dirs(tmp.path(), "c");
    let c = start(&dc, &lookup, None).await;

    let room = a.room_create("Команда", None).await.unwrap();
    assert_eq!(room.member_limit, 20);
    assert!(room.id_text.starts_with("qbl-"));
    let id = room.id.clone();

    let rb = b.room_join_via(&room.id_text, &[a.endpoint_addr()]).await.unwrap();
    assert_eq!(rb.id, id);
    assert_eq!(rb.name, "Команда");
    c.room_join_via(&room.id_text, &[a.endpoint_addr()]).await.unwrap();
    wait_online(&a, &id, 3).await;

    // Live chat within 2 s.
    a.room_send(&id, "привет").await.unwrap();
    wait_text(&b, &id, "привет", Duration::from_secs(2)).await;
    wait_text(&c, &id, "привет", Duration::from_secs(2)).await;
    let msg = b.room_messages(&id, None, 50).unwrap();
    let last = msg.iter().rev().find(|e| e["body"]["type"] == "Chat").unwrap();
    assert_eq!(last["mine"], false);
    assert_eq!(last["author"], a.endpoint_id().to_string());

    // Unread counts events of others after the last read one.
    assert!(b.room_list().unwrap()[0].unread_count >= 1);
    b.room_mark_read(&id).unwrap();
    assert_eq!(b.room_list().unwrap()[0].unread_count, 0);

    // A shared file is visible to everyone; only the author removes it.
    let src = tmp.path().join("src").join("room.bin");
    write_pseudo_random(&src, 2 * MIB, 5);
    a.room_share_file(&id, &src).await.unwrap();
    wait_until(TIMEOUT, || async { c.room_files(&id).await.unwrap().len() == 1 }).await;
    let file = c.room_files(&id).await.unwrap().remove(0);
    assert_eq!(file.name, "room.bin");
    assert!(!file.mine);
    let dl = c
        .room_download_file(&id, &file.root_hash, Some(tmp.path().join("dl_c")))
        .await
        .unwrap();
    wait_completed(&c, &dl.id, Duration::from_secs(60)).await;
    assert!(same_content(&src, &tmp.path().join("dl_c").join("room.bin")));
    assert!(b.room_remove_file(&id, &file.root_hash).await.is_err());

    // C goes offline and misses messages; after restart it catches up by room-sync.
    c.shutdown().await;
    drop(c);
    a.room_send(&id, "пока C нет").await.unwrap();
    b.room_send(&id, "и ещё одно").await.unwrap();
    wait_text(&a, &id, "и ещё одно", Duration::from_secs(5)).await;
    let c = start(&dc, &lookup, None).await;
    wait_text(&c, &id, "пока C нет", TIMEOUT).await;
    wait_text(&c, &id, "и ещё одно", TIMEOUT).await;

    // The creator leaves the network: B and C still talk.
    a.shutdown().await;
    b.room_send(&id, "без A").await.unwrap();
    wait_text(&c, &id, "без A", Duration::from_secs(10)).await;

    b.shutdown().await;
    c.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn member_limit_and_unknown_rooms_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;
    let d = start(&dirs(tmp.path(), "d"), &lookup, None).await;

    let room = a.room_create("Двое", Some(2)).await.unwrap();
    b.room_join_via(&room.id_text, &[a.endpoint_addr()]).await.unwrap();
    wait_online(&a, &room.id, 2).await;

    let err = d
        .room_join_via(&room.id_text, &[a.endpoint_addr(), b.endpoint_addr()])
        .await
        .unwrap_err();
    assert!(matches!(err, CoreError::RoomFull), "{err:?}");
    assert!(d.room_list().unwrap().is_empty());

    // A wrong ID: members do not know the topic (and cannot prove it), the join fails.
    let wrong = qbl_core::room::id::RoomSecret::random().display();
    let err = d.room_join_via(&wrong, &[a.endpoint_addr()]).await.unwrap_err();
    assert!(matches!(err, CoreError::RoomNotFound), "{err:?}");
    // Nobody to ask at all.
    let err = d.room_join(&wrong).await.unwrap_err();
    assert!(matches!(err, CoreError::RoomNotFound), "{err:?}");

    a.shutdown().await;
    b.shutdown().await;
    d.shutdown().await;
}
