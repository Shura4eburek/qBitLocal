#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Download speed over a link with a round trip of tens of milliseconds.
//!
//! `cargo test --profile big-test -p qbl-core --test latency -- --ignored --nocapture`
//! (`QBL_RTT_MS`, `QBL_SPEED_MB` change the link and the file).

mod common;

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use common::*;
use iroh::EndpointAddr;
use iroh::address_lookup::MemoryLookup;
use qbl_core::id_to_hex;
use qbl_core::store::DownloadState;

/// What went through the proxy towards the downloader.
#[derive(Default)]
struct Passed {
    bytes: AtomicU64,
    packets: AtomicU64,
    /// Sum of the real delays, in microseconds.
    delay_us: AtomicU64,
}

fn socket(addr: &str) -> UdpSocket {
    let s = UdpSocket::bind(addr).unwrap();
    let sock = socket2::SockRef::from(&s);
    sock.set_recv_buffer_size(32 * MIB as usize).unwrap();
    sock.set_send_buffer_size(32 * MIB as usize).unwrap();
    s
}

/// Forwards datagrams of `from` to `target` through `to`, each one `delay` later.
fn pipe(
    from: UdpSocket,
    to: UdpSocket,
    delay: Duration,
    seen: Option<Arc<Mutex<Option<SocketAddr>>>>,
    target: Arc<Mutex<Option<SocketAddr>>>,
    passed: Arc<Passed>,
) {
    let (tx, rx) = mpsc::channel::<(Instant, Vec<u8>)>();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 65_536];
        loop {
            // Windows reports an ICMP "port unreachable" of an earlier send here.
            let Ok((n, peer)) = from.recv_from(&mut buf) else { continue };
            if let Some(seen) = &seen {
                *seen.lock().unwrap() = Some(peer);
            }
            if tx.send((Instant::now(), buf[..n].to_vec())).is_err() {
                return;
            }
        }
    });
    std::thread::spawn(move || {
        while let Ok((at, data)) = rx.recv() {
            let wait = (at + delay).saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
            let Some(addr) = *target.lock().unwrap() else { continue };
            passed.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
            passed.packets.fetch_add(1, Ordering::Relaxed);
            passed.delay_us.fetch_add(at.elapsed().as_micros() as u64, Ordering::Relaxed);
            to.send_to(&data, addr).ok();
        }
    });
}

/// The sender listens on IPv4 only and the downloader on IPv6 only, so they cannot find a
/// direct path around the proxy.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "speed measurement, run it alone with --profile big-test"]
async fn round_trip_does_not_cap_the_speed() {
    let env = |name: &str, default: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
    let rtt = Duration::from_millis(env("QBL_RTT_MS", 59));
    let size = env("QBL_SPEED_MB", 512) * MIB;

    let tmp = tempfile::tempdir().unwrap();
    let (la, lb) = (MemoryLookup::new(), MemoryLookup::new());
    let a = start(&dirs(tmp.path(), "a"), &la, None).await;
    let b = start(&dirs(tmp.path(), "b"), &lb, Some("[::1]:0".parse().unwrap())).await;

    let (v4, v6) = (socket("127.0.0.1:0"), socket("[::1]:0"));
    let sender = Arc::new(Mutex::new(Some(ip_addr(&a))));
    let receiver = Arc::new(Mutex::new(None));
    let (up, down) = (Arc::new(Passed::default()), Arc::new(Passed::default()));
    let (v4b, v6b) = (v4.try_clone().unwrap(), v6.try_clone().unwrap());
    let proxy = v6.local_addr().unwrap();
    pipe(v6, v4, rtt / 2, Some(receiver.clone()), sender, up);
    pipe(v4b, v6b, rtt / 2, None, receiver, down.clone());
    lb.add_endpoint_info(EndpointAddr::new(a.endpoint_addr().id).with_ip_addr(proxy));

    let src = tmp.path().join("src").join("big.bin");
    write_pseudo_random(&src, size, 7);
    let share = a.create_share(&src).await.unwrap();
    let invite = a.share_invite_text(&id_to_hex(&share.id)).await.unwrap();

    // Speed between 10% and 90% of the file, as seen on the wire.
    let wire = down.clone();
    let clock = tokio::spawn(async move {
        let mut from = None;
        loop {
            let n = wire.bytes.load(Ordering::Relaxed);
            match from {
                None if n >= size / 10 => from = Some((Instant::now(), n)),
                Some((t, n0)) if n >= size / 10 * 9 => return (n - n0) as f64 / t.elapsed().as_secs_f64(),
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    let target = tmp.path().join("dl");
    let rec = b.start_download(&invite, Some(target.clone()), None).await.unwrap();
    wait_download(&b, &rec.id, "speed", Duration::from_secs(300), |r| r.state == DownloadState::Completed).await;
    let speed = clock.await.unwrap();

    let packets = down.packets.load(Ordering::Relaxed).max(1);
    let delay = Duration::from_micros(down.delay_us.load(Ordering::Relaxed) / packets);
    // The window of noq by default: 1.25 MB per stream and round trip.
    let old_cap = 1_250_000.0 / rtt.as_secs_f64();
    eprintln!(
        "{:.1} MB/s; one-way delay {delay:?} of {:?}; {:.1} MB in {packets} packets through the proxy; old cap {:.1} MB/s",
        speed / 1e6,
        rtt / 2,
        down.bytes.load(Ordering::Relaxed) as f64 / 1e6,
        old_cap / 1e6,
    );
    assert!(same_content(&src, &target.join("big.bin")));
    assert!(down.bytes.load(Ordering::Relaxed) >= size, "the download went around the proxy");
    b.shutdown().await;
    a.shutdown().await;
    assert!(speed > old_cap * 1.5, "the round trip still caps the speed");
}
