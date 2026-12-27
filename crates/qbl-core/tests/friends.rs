//! T012–T014: friends and direct chats (specs/004-friends-direct-messages, quickstart).
//! In-process nodes on localhost without relay; addresses go through `MemoryLookup`.

mod common;

use std::time::{Duration, Instant};

use common::*;
use iroh::address_lookup::MemoryLookup;
use qbl_core::friend::{FriendAdd, FriendInfo};
use qbl_core::{CoreError, CoreEvent, Node};
use serde_json::Value;

const TIMEOUT: Duration = Duration::from_secs(30);

// ---- helpers --------------------------------------------------------------------------

struct Pair {
    tmp: tempfile::TempDir,
    lookup: MemoryLookup,
    a: Node,
    b: Node,
}

impl Pair {
    fn dirs(&self, name: &str) -> Dirs {
        dirs(self.tmp.path(), name)
    }
}

async fn pair_nodes() -> Pair {
    let tmp = tempfile::tempdir().unwrap();
    let lookup = MemoryLookup::new();
    let a = start(&dirs(tmp.path(), "a"), &lookup, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lookup, None).await;
    Pair { tmp, lookup, a, b }
}

fn id(node: &Node) -> String {
    node.endpoint_id().to_string()
}

fn dm_with(peer: &Node) -> String {
    format!("dm-{}", id(peer))
}

async fn wait_for(what: &str, timeout: Duration, cond: impl Fn() -> bool) {
    let started = Instant::now();
    while started.elapsed() < timeout {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timeout ({timeout:?}) waiting for {what}");
}

fn friends(node: &Node) -> Vec<FriendInfo> {
    node.friend_list().unwrap()
}

/// All events of a chat; empty while the chat is not open.
fn events(node: &Node, chat: &str) -> Vec<Value> {
    node.room_messages(chat, None, 500).unwrap_or_default()
}

fn chats(node: &Node, chat: &str) -> Vec<String> {
    events(node, chat)
        .iter()
        .filter(|e| e["body"]["type"] == "Chat")
        .map(|e| e["body"]["text"].as_str().unwrap().to_owned())
        .collect()
}

fn delivered(node: &Node, chat: &str, event_id: &str) -> bool {
    events(node, chat)
        .iter()
        .find(|e| e["id"] == event_id)
        .map(|e| e["delivered"].as_bool().expect("own dm event has `delivered`"))
        .expect("own event is in the log")
}

async fn send(node: &Node, chat: &str, text: &str) -> String {
    let ev = node
        .room_send(chat, text)
        .await
        .unwrap_or_else(|e| panic!("room_send failed: {e:?}; friends = {:?}", friends(node)));
    ev["id"].as_str().unwrap().to_owned()
}

async fn wait_text(node: &Node, chat: &str, text: &str, timeout: Duration) {
    let what = format!("text {:?}", text.chars().take(20).collect::<String>());
    wait_for(&what, timeout, || chats(node, chat).iter().any(|t| t == text)).await;
}

/// Exactly one friend (`peer`), with the right chat id and not marked as removed.
fn assert_one_friend(node: &Node, peer: &Node, who: &str) {
    let list = friends(node);
    assert_eq!(list.len(), 1, "{who}: {list:?}");
    assert_eq!(list[0].endpoint_id, id(peer), "{who}: {list:?}");
    assert_eq!(list[0].dm_id, dm_with(peer), "{who}: {list:?}");
    assert!(!list[0].removed_by_peer, "{who}: marked as removed by peer: {list:?}");
}

/// A creates a code, B enters it while A is online.
async fn add_by_code(a: &Node, b: &Node) -> String {
    let code = a.friend_code_create().unwrap().text;
    match b.friend_add(&code).await.unwrap() {
        FriendAdd::Added { friend } => assert_eq!(friend.endpoint_id, id(a)),
        other => panic!("expected Added, got {other:?}"),
    }
    code
}

/// Both chats are open and see each other; gives a racing initial pull time to finish.
async fn wait_both_online(a: &Node, b: &Node) {
    wait_for("both friends online", TIMEOUT, || {
        friends(a).iter().any(|f| f.endpoint_id == id(b) && f.online)
            && friends(b).iter().any(|f| f.endpoint_id == id(a) && f.online)
    })
    .await;
}

/// Both online and every own event (the `Join`s included) is acknowledged.
async fn settled(a: &Node, b: &Node) {
    wait_both_online(a, b).await;
    let (dm_a, dm_b) = (dm_with(b), dm_with(a));
    wait_for("all events delivered", Duration::from_secs(45), || {
        [(a, &dm_a), (b, &dm_b)].iter().all(|(n, dm)| {
            let ev = events(n, dm);
            !ev.is_empty() && ev.iter().all(|e| e["mine"] != true || e["delivered"] == true)
        })
    })
    .await;
}

/// Friendship for the delivery and UI tests: A → code → B, then a settled chat.
async fn befriend(a: &Node, b: &Node) {
    add_by_code(a, b).await;
    settled(a, b).await;
    assert_one_friend(a, b, "A");
    assert_one_friend(b, a, "B");
}

async fn stop(node: Node) {
    node.shutdown().await;
    drop(node);
}

// ---- T012 -----------------------------------------------------------------------------

/// №1: code → friendship on both sides, one chat, message ≤ 2 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q01_code_makes_friends_and_one_chat() {
    let p = pair_nodes().await;
    add_by_code(&p.a, &p.b).await;
    wait_both_online(&p.a, &p.b).await;
    assert_one_friend(&p.a, &p.b, "A");
    assert_one_friend(&p.b, &p.a, "B");

    send(&p.a, &dm_with(&p.b), "привет").await;
    wait_text(&p.b, &dm_with(&p.a), "привет", Duration::from_secs(2)).await;
    let ev = events(&p.b, &dm_with(&p.a));
    let msg = ev.iter().find(|e| e["body"]["type"] == "Chat").unwrap();
    assert_eq!(msg["mine"], false);
    assert_eq!(msg["dm"], id(&p.a));
    stop(p.a).await;
    stop(p.b).await;
}

/// №1: after a restart of both nodes the friend and the history are still there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q01_friend_and_history_survive_restart() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let (dm_a, dm_b) = (dm_with(&p.b), dm_with(&p.a));
    let (id_a, id_b) = (id(&p.a), id(&p.b));
    let sent = send(&p.a, &dm_a, "до перезапуска").await;
    wait_text(&p.b, &dm_b, "до перезапуска", Duration::from_secs(5)).await;
    wait_for("delivered", TIMEOUT, || delivered(&p.a, &dm_a, &sent)).await;

    let (da, db) = (p.dirs("a"), p.dirs("b"));
    stop(p.a).await;
    stop(p.b).await;
    let a = start(&da, &p.lookup, None).await;
    let b = start(&db, &p.lookup, None).await;
    assert_eq!((id(&a), id(&b)), (id_a, id_b));
    assert_one_friend(&a, &b, "A");
    assert_one_friend(&b, &a, "B");
    assert_eq!(chats(&a, &dm_a), ["до перезапуска"]);
    assert_eq!(chats(&b, &dm_b), ["до перезапуска"]);
    send(&b, &dm_b, "после перезапуска").await;
    wait_text(&a, &dm_a, "после перезапуска", Duration::from_secs(45)).await;
    stop(a).await;
    stop(b).await;
}

/// №2: both redeem each other's code at once → one friend and one chat on each side.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q02_crossed_codes_give_one_friend() {
    let p = pair_nodes().await;
    let code_a = p.a.friend_code_create().unwrap().text;
    let code_b = p.b.friend_code_create().unwrap().text;
    let (ra, rb) = tokio::join!(p.a.friend_add(&code_b), p.b.friend_add(&code_a));
    assert!(matches!(ra, Ok(FriendAdd::Added { .. })), "A: {ra:?}");
    assert!(matches!(rb, Ok(FriendAdd::Added { .. })), "B: {rb:?}");
    wait_both_online(&p.a, &p.b).await;
    assert_one_friend(&p.a, &p.b, "A");
    assert_one_friend(&p.b, &p.a, "B");

    send(&p.a, &dm_with(&p.b), "от A").await;
    send(&p.b, &dm_with(&p.a), "от B").await;
    wait_text(&p.b, &dm_with(&p.a), "от A", Duration::from_secs(15)).await;
    wait_text(&p.a, &dm_with(&p.b), "от B", Duration::from_secs(15)).await;
    stop(p.a).await;
    stop(p.b).await;
}

/// №3: own code is refused; the same code entered again by the same friend is accepted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q03_own_code_and_repeat() {
    let p = pair_nodes().await;
    let own = p.a.friend_code_create().unwrap().text;
    let err = p.a.friend_add(&own).await.unwrap_err();
    assert!(matches!(err, CoreError::FriendCodeOwn), "{err:?}");
    assert!(friends(&p.a).is_empty());

    let code = add_by_code(&p.a, &p.b).await;
    let again = p.b.friend_add(&code).await.unwrap();
    assert!(matches!(again, FriendAdd::Added { .. }), "{again:?}");
    wait_both_online(&p.a, &p.b).await;
    assert_one_friend(&p.a, &p.b, "A");
    assert_one_friend(&p.b, &p.a, "B");
    stop(p.a).await;
    stop(p.b).await;
}

/// №3: the reply to `Redeem` is lost after the code was redeemed; the retry is accepted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q03_lost_reply_is_recovered_by_retry() {
    let p = pair_nodes().await;
    let code = p.a.friend_code_create().unwrap().text;
    p.a.debug_drop_redeem_reply();
    match p.b.friend_add(&code).await {
        Ok(FriendAdd::Added { friend }) => panic!("the reply must be lost, got {friend:?}"),
        other => eprintln!("first friend_add with a lost reply: {other:?}"),
    }
    assert!(friends(&p.b).is_empty());
    // B has not learnt of the friendship yet: that is not "B removed A".
    assert_one_friend(&p.a, &p.b, "A, before the retry");
    let retry = p.b.friend_add(&code).await.unwrap();
    assert!(matches!(retry, FriendAdd::Added { .. }), "{retry:?}");
    assert!(p.b.friend_pending().unwrap().is_empty());
    wait_both_online(&p.a, &p.b).await;
    assert_one_friend(&p.a, &p.b, "A");
    assert_one_friend(&p.b, &p.a, "B");
    send(&p.a, &dm_with(&p.b), "после повтора").await;
    wait_text(&p.b, &dm_with(&p.a), "после повтора", Duration::from_secs(15)).await;
    stop(p.a).await;
    stop(p.b).await;
}

/// №4: a third node with a redeemed code gets `FriendCodeUsed` and sees nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q04_used_code_gives_third_party_nothing() {
    let p = pair_nodes().await;
    let c = start(&p.dirs("c"), &p.lookup, None).await;
    let code = p.a.friend_code_create().unwrap().text;
    let added = p.b.friend_add(&code).await.unwrap();
    assert!(matches!(added, FriendAdd::Added { .. }), "{added:?}");
    wait_both_online(&p.a, &p.b).await;
    send(&p.a, &dm_with(&p.b), "только для B").await;
    wait_text(&p.b, &dm_with(&p.a), "только для B", Duration::from_secs(15)).await;

    let err = c.friend_add(&code).await.unwrap_err();
    assert!(matches!(err, CoreError::FriendCodeUsed), "{err:?}");
    assert!(friends(&c).is_empty());
    assert!(c.friend_pending().unwrap().is_empty());
    assert!(c.room_list().unwrap().is_empty());
    assert!(c.room_messages(&dm_with(&p.a), None, 50).is_err());
    assert!(c.room_messages(&dm_with(&p.b), None, 50).is_err());
    assert!(c.room_send(&dm_with(&p.a), "чужой").await.is_err());

    let a_friends = friends(&p.a);
    assert_eq!(a_friends.len(), 1, "{a_friends:?}");
    assert_eq!(a_friends[0].endpoint_id, id(&p.b));
    stop(p.a).await;
    stop(p.b).await;
    stop(c).await;
}

/// №5: the creator is offline → `Pending`; the friendship completes after it starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q05_offline_creator_completes_later() {
    let p = pair_nodes().await;
    let da = p.dirs("a");
    let code = p.a.friend_code_create().unwrap().text;
    let addr = ip_addr(&p.a);
    let id_a = id(&p.a);
    stop(p.a).await;

    match p.b.friend_add(&code).await.unwrap() {
        FriendAdd::Pending { creator, .. } => assert_eq!(creator, id_a),
        other => panic!("expected Pending, got {other:?}"),
    }
    let pending = p.b.friend_pending().unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert!(friends(&p.b).is_empty());

    // The same port: the address inside the code stays valid.
    let a = start(&da, &p.lookup, Some(addr)).await;
    let started = Instant::now();
    wait_for("B gets the friend", Duration::from_secs(60), || !friends(&p.b).is_empty()).await;
    eprintln!("q05: friendship completed {:?} after A started", started.elapsed());
    assert!(p.b.friend_pending().unwrap().is_empty());
    wait_both_online(&a, &p.b).await;
    assert_one_friend(&a, &p.b, "A");
    assert_one_friend(&p.b, &a, "B");
    stop(a).await;
    stop(p.b).await;
}

// ---- T013 -----------------------------------------------------------------------------

/// №6: B writes 5 while A is off, A writes 300 while B is off; both end up with 305.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q06_offline_histories_merge() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let (dm_a, dm_b) = (dm_with(&p.b), dm_with(&p.a));
    let (da, db) = (p.dirs("a"), p.dirs("b"));

    stop(p.a).await;
    for i in 0..5 {
        send(&p.b, &dm_b, &format!("b{i}")).await;
    }
    stop(p.b).await;
    let a = start(&da, &p.lookup, None).await;
    for i in 0..300 {
        send(&a, &dm_a, &format!("a{i}")).await;
    }
    let b = start(&db, &p.lookup, None).await;

    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(90)
        && (chats(&a, &dm_a).len() < 305 || chats(&b, &dm_b).len() < 305)
    {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let (ca, cb) = (chats(&a, &dm_a), chats(&b, &dm_b));
    assert_eq!((ca.len(), cb.len()), (305, 305), "messages on (A, B) after 90 s");
    eprintln!("q06: merged in {:?}", started.elapsed());
    let ids = |n: &Node, dm: &str| -> Vec<String> {
        events(n, dm)
            .iter()
            .filter(|e| e["body"]["type"] == "Chat")
            .map(|e| e["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(ids(&a, &dm_a), ids(&b, &dm_b), "same order by cursor");
    wait_for("everything delivered", Duration::from_secs(45), || {
        [(&a, &dm_a), (&b, &dm_b)]
            .iter()
            .all(|(n, dm)| events(n, dm).iter().all(|e| e["mine"] != true || e["delivered"] == true))
    })
    .await;
    stop(a).await;
    stop(b).await;
}

/// №7: a message bigger than a gossip frame and a shared file arrive and are acked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q07_big_message_and_file_are_delivered() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let (dm_a, dm_b) = (dm_with(&p.b), dm_with(&p.a));

    let big = "я".repeat(4000);
    let sent = send(&p.a, &dm_a, &big).await;
    wait_text(&p.b, &dm_b, &big, TIMEOUT).await;
    wait_for("big message delivered", TIMEOUT, || delivered(&p.a, &dm_a, &sent)).await;

    let src = p.tmp.path().join("src").join("dm.bin");
    write_pseudo_random(&src, 2 * MIB, 7);
    let ev = p.a.room_share_file(&dm_a, &src).await.unwrap();
    let shared = ev["id"].as_str().unwrap().to_owned();
    eprintln!("q07: FileShared body is {} bytes of JSON", ev["body"].to_string().len());
    wait_until(TIMEOUT, || async { p.b.room_files(&dm_b).await.unwrap().len() == 1 }).await;
    wait_for("file event delivered", TIMEOUT, || delivered(&p.a, &dm_a, &shared)).await;
    let file = p.b.room_files(&dm_b).await.unwrap().remove(0);
    assert_eq!(file.name, "dm.bin");
    assert!(!file.mine);
    let dl = p
        .b
        .room_download_file(&dm_b, &file.root_hash, Some(p.tmp.path().join("dl_b")))
        .await
        .unwrap();
    wait_completed(&p.b, &dl.id, Duration::from_secs(60)).await;
    assert!(same_content(&src, &p.tmp.path().join("dl_b").join("dm.bin")));

    p.b.room_mark_read(&dm_b).unwrap();
    assert_eq!(friends(&p.b)[0].unread_count, 0);
    stop(p.a).await;
    stop(p.b).await;
}

/// №8: B drops its first two acks; the `Nudge` repeats and A still learns of the delivery.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q08_lost_acks_are_repeated_after_nudge() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let (dm_a, dm_b) = (dm_with(&p.b), dm_with(&p.a));
    let mut bus = p.a.subscribe();
    p.b.debug_drop_acks(&id(&p.a), 2).unwrap();

    let sent = send(&p.a, &dm_a, "без квитанции").await;
    wait_text(&p.b, &dm_b, "без квитанции", Duration::from_secs(5)).await;
    assert!(!delivered(&p.a, &dm_a, &sent), "delivered although the ack was dropped");
    let started = Instant::now();
    wait_for("delivered after nudge", Duration::from_secs(40), || delivered(&p.a, &dm_a, &sent)).await;
    eprintln!("q08: delivered after {:?}", started.elapsed());

    let mut notified = false;
    loop {
        match bus.try_recv() {
            Ok(CoreEvent::DmDelivered { id, event_ids }) => {
                notified |= id == dm_a && event_ids.contains(&sent);
            }
            Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(_) => break,
        }
    }
    assert!(notified, "no DmDelivered event for the message");
    stop(p.a).await;
    stop(p.b).await;
}

/// №9: B offline → not delivered; B returns → delivered, unread 1, `DmCaughtUp{count: 1}`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q09_offline_message_is_delivered_later() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let (dm_a, dm_b) = (dm_with(&p.b), dm_with(&p.a));
    p.b.room_mark_read(&dm_b).unwrap();
    let db = p.dirs("b");
    stop(p.b).await;

    let sent = send(&p.a, &dm_a, "пока тебя нет").await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!delivered(&p.a, &dm_a, &sent));

    // B starts without A's address, so that nothing is pulled before we subscribe.
    let fresh = MemoryLookup::new();
    let b = start(&db, &fresh, None).await;
    let mut bus = b.subscribe();
    fresh.add_endpoint_info(p.a.endpoint_addr());
    p.lookup.add_endpoint_info(b.endpoint_addr());

    let friend = id(&p.a);
    let count = tokio::time::timeout(Duration::from_secs(75), async {
        loop {
            match bus.recv().await {
                Ok(CoreEvent::DmCaughtUp { friend: f, count }) if f == friend => break count,
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(e) => panic!("event bus: {e}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no DmCaughtUp; B has {:?}", chats(&b, &dm_b)));
    assert_eq!(count, 1);
    wait_text(&b, &dm_b, "пока тебя нет", TIMEOUT).await;
    wait_for("delivered", Duration::from_secs(45), || delivered(&p.a, &dm_a, &sent)).await;
    assert_eq!(friends(&b)[0].unread_count, 1, "unread of B: {:?}", friends(&b));
    stop(p.a).await;
    stop(b).await;
}

// ---- T014 -----------------------------------------------------------------------------

/// №15: each code entered in the wrong field gets its own hint.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q15_wrong_field_hints() {
    let p = pair_nodes().await;
    let code = p.a.friend_code_create().unwrap().text;
    let err = p.b.room_join(&code).await.unwrap_err();
    assert!(matches!(err, CoreError::FriendCodeInRoomField), "{err:?}");

    let room = p.a.room_create("Комната", None).await.unwrap();
    let err = p.b.friend_add(&room.id_text).await.unwrap_err();
    assert!(matches!(err, CoreError::RoomIdInFriendField), "{err:?}");

    let src = p.tmp.path().join("src").join("inv.bin");
    write_pseudo_random(&src, MIB, 15);
    let share = p.a.create_share(&src).await.unwrap();
    let invite = p.a.share_invite_text(&qbl_core::id_to_hex(&share.id)).await.unwrap();
    for text in [invite.as_str(), "qbl1abc"] {
        let err = p.b.friend_add(text).await.unwrap_err();
        assert!(matches!(err, CoreError::InviteInFriendField), "{text}: {err:?}");
    }
    let err = p.b.friend_add("не код").await.unwrap_err();
    assert!(matches!(err, CoreError::FriendCodeInvalid), "{err:?}");
    assert!(friends(&p.b).is_empty());
    assert!(p.b.friend_pending().unwrap().is_empty());
    stop(p.a).await;
    stop(p.b).await;
}

/// №16: direct chats are not rooms: not listed, cannot be left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q16_dm_is_not_a_room() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    for (node, peer) in [(&p.a, &p.b), (&p.b, &p.a)] {
        let rooms = node.room_list().unwrap();
        assert!(rooms.is_empty(), "{rooms:?}");
        assert!(node.room_leave(&dm_with(peer)).await.is_err());
        assert_one_friend(node, peer, "after room_leave");
        assert!(!events(node, &dm_with(peer)).is_empty());
    }
    stop(p.a).await;
    stop(p.b).await;
}

// ---- T028 (US2): status, unread, reconnect --------------------------------------------

type Bus = tokio::sync::broadcast::Receiver<CoreEvent>;

/// Drains the bus and tells whether it held a `FriendUpdate` of `peer`.
fn friend_updated(bus: &mut Bus, peer: &str) -> bool {
    use tokio::sync::broadcast::error::TryRecvError;
    let mut seen = false;
    loop {
        match bus.try_recv() {
            Ok(CoreEvent::FriendUpdate(v)) => seen |= v["endpoint_id"] == peer,
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(_) => return seen,
        }
    }
}

fn friend_of(node: &Node, peer: &str) -> Option<FriendInfo> {
    friends(node).into_iter().find(|f| f.endpoint_id == peer)
}

/// A restarted with B down shows B offline; B starting turns it online.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t028_status_follows_the_friend() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let (da, db) = (p.dirs("a"), p.dirs("b"));
    let id_b = id(&p.b);
    assert!(friend_of(&p.a, &id_b).unwrap().online);

    stop(p.b).await;
    stop(p.a).await;
    let a = start(&da, &p.lookup, None).await;
    let mut bus = a.subscribe();
    assert!(!friend_of(&a, &id_b).unwrap().online, "B is down");

    let b = start(&db, &p.lookup, None).await;
    wait_for("B online at A", Duration::from_secs(60), || friend_of(&a, &id_b).unwrap().online).await;
    // The event follows the flag after a database write.
    let started = Instant::now();
    while !friend_updated(&mut bus, &id_b) {
        assert!(started.elapsed() < Duration::from_secs(5), "no FriendUpdate when B came online");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop(a).await;
    stop(b).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "slow: presence TTL 150 s"]
async fn t028_friend_goes_offline_after_ttl() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let id_b = id(&p.b);
    let mut bus = p.a.subscribe();
    stop(p.b).await;
    let started = Instant::now();
    wait_for("B offline at A", Duration::from_secs(180), || !friend_of(&p.a, &id_b).unwrap().online).await;
    eprintln!("t028: offline after {:?}", started.elapsed());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(friend_updated(&mut bus, &id_b), "no FriendUpdate when B went offline");
    stop(p.a).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t028_unread_counts_messages_but_not_join() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let (dm_a, dm_b) = (dm_with(&p.b), dm_with(&p.a));
    let id_b = id(&p.b);
    let unread = || friend_of(&p.a, &id_b).unwrap().unread_count;
    assert!(events(&p.a, &dm_a).iter().any(|e| e["body"]["type"] == "Join" && e["mine"] == false));
    assert_eq!(unread(), 0, "Join must not count");

    let mut bus = p.a.subscribe();
    for text in ["раз", "два", "три"] {
        send(&p.b, &dm_b, text).await;
    }
    wait_for("3 unread", Duration::from_secs(15), || unread() == 3).await;
    assert!(friend_updated(&mut bus, &id_b), "no FriendUpdate on new unread");

    p.a.room_mark_read(&dm_a).unwrap();
    assert_eq!(unread(), 0);
    assert!(friend_updated(&mut bus, &id_b), "no FriendUpdate on mark_read");
    // Nothing brings the counter back (repeated pulls of the same events).
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(unread(), 0);
    stop(p.a).await;
    stop(p.b).await;
}

/// A late message with a smaller Lamport time than ours still becomes unread.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t028_late_message_with_small_lamport_is_unread() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let (dm_a, dm_b) = (dm_with(&p.b), dm_with(&p.a));
    let (da, db) = (p.dirs("a"), p.dirs("b"));
    let id_b = id(&p.b);

    stop(p.a).await;
    send(&p.b, &dm_b, "раннее от B").await;
    stop(p.b).await;
    let a = start(&da, &p.lookup, None).await;
    for i in 0..10 {
        send(&a, &dm_a, &format!("a{i}")).await;
    }
    a.room_mark_read(&dm_a).unwrap();
    assert_eq!(friend_of(&a, &id_b).unwrap().unread_count, 0);
    let b = start(&db, &p.lookup, None).await;
    wait_text(&a, &dm_a, "раннее от B", Duration::from_secs(60)).await;
    let order = chats(&a, &dm_a);
    assert_ne!(order.last().unwrap(), "раннее от B", "the message is not late: {order:?}");
    // The counter is updated after the event is stored.
    wait_for("1 unread", Duration::from_secs(5), || friend_of(&a, &id_b).unwrap().unread_count == 1).await;
    stop(a).await;
    stop(b).await;
}

/// B restarts and reconnects by itself (it dials A on start; A still counts it as online).
/// A message of A reaches it with no further actions.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t028_message_reaches_a_restarted_friend() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let (dm_a, dm_b) = (dm_with(&p.b), dm_with(&p.a));
    let db = p.dirs("b");
    stop(p.b).await;
    let b = start(&db, &p.lookup, None).await;
    let sent = send(&p.a, &dm_a, "после перезапуска B").await;
    let started = Instant::now();
    wait_text(&b, &dm_b, "после перезапуска B", Duration::from_secs(45)).await;
    wait_for("delivered", Duration::from_secs(45), || delivered(&p.a, &dm_a, &sent)).await;
    eprintln!("t028: delivered {:?} after send", started.elapsed());
    stop(p.a).await;
    stop(b).await;
}

/// Only A can dial: B starts without A's address, so A's periodic rejoin must find it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t028_rejoin_of_the_other_side_reconnects() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let (dm_a, dm_b) = (dm_with(&p.b), dm_with(&p.a));
    let (da, db) = (p.dirs("a"), p.dirs("b"));
    stop(p.b).await;
    stop(p.a).await;
    let a = start(&da, &p.lookup, None).await;
    let fresh = MemoryLookup::new();
    let b = start(&db, &fresh, None).await;
    p.lookup.add_endpoint_info(b.endpoint_addr());

    let started = Instant::now();
    let sent = send(&a, &dm_a, "A звонит сам").await;
    wait_text(&b, &dm_b, "A звонит сам", Duration::from_secs(75)).await;
    wait_for("delivered", Duration::from_secs(45), || delivered(&a, &dm_a, &sent)).await;
    eprintln!("t028: rejoin of A delivered {:?} after send", started.elapsed());
    stop(a).await;
    stop(b).await;
}

// ---- T033 (US3): files -----------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t033_file_share_download_and_remove() {
    let p = pair_nodes().await;
    befriend(&p.a, &p.b).await;
    let (dm_a, dm_b) = (dm_with(&p.b), dm_with(&p.a));

    let src = p.tmp.path().join("src").join("eight.bin");
    write_pseudo_random(&src, 8 * MIB, 33);
    p.a.room_share_file(&dm_a, &src).await.unwrap();
    wait_until(TIMEOUT, || async { p.b.room_files(&dm_b).await.unwrap().len() == 1 }).await;
    let file = p.b.room_files(&dm_b).await.unwrap().remove(0);
    assert_eq!((file.name.as_str(), file.size, file.mine), ("eight.bin", 8 * MIB, false));
    assert_eq!(file.author, id(&p.a));

    let target = p.tmp.path().join("dl_b");
    let dl = p.b.room_download_file(&dm_b, &file.root_hash, Some(target.clone())).await.unwrap();
    wait_completed(&p.b, &dl.id, Duration::from_secs(60)).await;
    assert!(same_content(&src, &target.join("eight.bin")));

    assert!(p.b.room_remove_file(&dm_b, &file.root_hash).await.is_err(), "B removed A's file");
    assert_eq!(p.a.room_files(&dm_a).await.unwrap().len(), 1);
    assert_eq!(p.b.room_files(&dm_b).await.unwrap().len(), 1);

    p.a.room_remove_file(&dm_a, &file.root_hash).await.unwrap();
    wait_until(TIMEOUT, || async {
        p.a.room_files(&dm_a).await.unwrap().is_empty() && p.b.room_files(&dm_b).await.unwrap().is_empty()
    })
    .await;
    assert!(same_content(&src, &target.join("eight.bin")), "the downloaded copy must stay");
    stop(p.a).await;
    stop(p.b).await;
}

// ---- T036 (US4): removal and friendship again ------------------------------------------

/// Friends with one message from each side.
async fn talked(a: &Node, b: &Node) {
    befriend(a, b).await;
    send(a, &dm_with(b), "старое от A").await;
    send(b, &dm_with(a), "старое от B").await;
    settled(a, b).await;
    wait_text(a, &dm_with(b), "старое от B", Duration::from_secs(15)).await;
    wait_text(b, &dm_with(a), "старое от A", Duration::from_secs(15)).await;
}

fn assert_gone(a: &Node, id_b: &str) {
    assert!(friends(a).is_empty(), "{:?}", friends(a));
    let err = a.room_messages(&format!("dm-{id_b}"), None, 50).unwrap_err();
    assert!(matches!(err, CoreError::RoomNotFound), "{err:?}");
}

async fn wait_removed_by_peer(b: &Node, id_a: &str, timeout: Duration) {
    let started = Instant::now();
    wait_for("removed_by_peer at B", timeout, || friend_of(b, id_a).unwrap().removed_by_peer).await;
    eprintln!("t036: removed_by_peer after {:?}", started.elapsed());
    let err = b.room_send(&format!("dm-{id_a}"), "после удаления").await.unwrap_err();
    assert!(matches!(err, CoreError::FriendRemoved), "{err:?}");
}

/// №10: A removes B while B is online.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q10_remove_online_friend() {
    let p = pair_nodes().await;
    talked(&p.a, &p.b).await;
    let (id_a, id_b) = (id(&p.a), id(&p.b));
    p.a.friend_remove(&id_b).await.unwrap();
    assert_gone(&p.a, &id_b);
    wait_removed_by_peer(&p.b, &id_a, Duration::from_secs(10)).await;
    assert_gone(&p.a, &id_b);
    stop(p.a).await;
    stop(p.b).await;
}

/// №11: B is offline during the removal and learns it from the `Unknown` pull reply.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q11_remove_offline_friend() {
    let p = pair_nodes().await;
    talked(&p.a, &p.b).await;
    let (id_a, id_b) = (id(&p.a), id(&p.b));
    let db = p.dirs("b");
    stop(p.b).await;
    p.a.friend_remove(&id_b).await.unwrap();
    assert_gone(&p.a, &id_b);
    // Let the best-effort `Removed` (5 s) expire: only the pull can tell B now.
    tokio::time::sleep(Duration::from_secs(7)).await;
    let b = start(&db, &p.lookup, None).await;
    wait_removed_by_peer(&b, &id_a, Duration::from_secs(60)).await;
    stop(p.a).await;
    stop(b).await;
}

/// №12: friendship again after №10; `a_creates` = who makes the new code.
async fn refriend(a_creates: bool) {
    let p = pair_nodes().await;
    talked(&p.a, &p.b).await;
    let (id_a, id_b) = (id(&p.a), id(&p.b));
    let (dm_a, dm_b) = (dm_with(&p.b), dm_with(&p.a));
    p.a.friend_remove(&id_b).await.unwrap();
    wait_removed_by_peer(&p.b, &id_a, Duration::from_secs(10)).await;

    if a_creates {
        add_by_code(&p.a, &p.b).await;
    } else {
        add_by_code(&p.b, &p.a).await;
    }
    // Let both initial pulls finish before looking at the flags.
    wait_for("old history back at A", Duration::from_secs(45), || {
        let c = chats(&p.a, &dm_a);
        c.iter().any(|t| t == "старое от A") && c.iter().any(|t| t == "старое от B")
    })
    .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_one_friend(&p.a, &p.b, "A after friendship again");
    assert_one_friend(&p.b, &p.a, "B after friendship again");

    send(&p.a, &dm_a, "новое от A").await;
    send(&p.b, &dm_b, "новое от B").await;
    wait_text(&p.b, &dm_b, "новое от A", Duration::from_secs(45)).await;
    wait_text(&p.a, &dm_a, "новое от B", Duration::from_secs(45)).await;
    settled(&p.a, &p.b).await;
    stop(p.a).await;
    stop(p.b).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q12_refriend_with_code_of_a() {
    refriend(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn q12_refriend_with_code_of_b() {
    refriend(false).await;
}
