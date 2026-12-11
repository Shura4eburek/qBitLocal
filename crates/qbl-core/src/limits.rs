//! Connection limits of the provider side (FR-012): slots per share with a FIFO queue;
//! global speed limits (FR-011): [`RateLimiter`].
//!
//! A peer is *active* for a share while it has an open connection with a request for it.
//! A `qbl/hello` that gets `Welcome` reserves a slot for [`RESERVE_TTL`], so the peer does
//! not lose it to a racing newcomer before its first request. Peers that do not fit wait
//! in a queue; an entry expires when the peer stops asking ([`QUEUE_TTL`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use iroh::EndpointId;
use iroh_blobs::Hash;

pub(crate) const RESERVE_TTL: Duration = Duration::from_secs(15);
pub(crate) const QUEUE_TTL: Duration = Duration::from_secs(20);

/// Global token bucket in bytes per second; 0 = unlimited. The rate can change at any
/// time. A request bigger than the bucket is let through and paid back later ("debt"),
/// so chunk sizes do not matter, only the average rate.
#[derive(Debug)]
pub(crate) struct RateLimiter {
    rate: AtomicU64,
    /// (tokens, last refill); tokens may be negative (debt).
    bucket: Mutex<(f64, Instant)>,
}

/// Burst allowance: a quarter of a second of traffic.
const BURST_SECS: f64 = 0.25;

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(0)
    }
}

impl RateLimiter {
    pub(crate) fn new(bytes_per_sec: u64) -> Self {
        Self {
            rate: AtomicU64::new(bytes_per_sec),
            bucket: Mutex::new((0.0, Instant::now())),
        }
    }

    pub(crate) fn set_rate(&self, bytes_per_sec: u64) {
        if self.rate.swap(bytes_per_sec, Ordering::Relaxed) != bytes_per_sec {
            // Forget the debt of the old rate.
            *self.bucket.lock().unwrap_or_else(PoisonError::into_inner) = (0.0, Instant::now());
        }
    }

    pub(crate) fn rate(&self) -> u64 {
        self.rate.load(Ordering::Relaxed)
    }

    /// How long to wait before `n` bytes may go; takes them from the bucket.
    fn reserve(&self, n: u64) -> Duration {
        let rate = self.rate();
        if rate == 0 {
            return Duration::ZERO;
        }
        let rate = rate as f64;
        let mut b = self.bucket.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        let refill = now.duration_since(b.1).as_secs_f64() * rate;
        b.0 = (b.0 + refill).min(rate * BURST_SECS);
        b.1 = now;
        b.0 -= n as f64;
        if b.0 >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-b.0 / rate)
        }
    }

    /// Waits until `n` bytes fit into the limit.
    pub(crate) async fn acquire(&self, n: u64) {
        let wait = self.reserve(n);
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admit {
    Welcome,
    /// 1-based position in the queue.
    Busy(u32),
}

#[derive(Debug, Default)]
pub(crate) struct Gate {
    queues: HashMap<Hash, VecDeque<(EndpointId, Instant)>>,
    reserved: HashMap<(Hash, EndpointId), Instant>,
}

impl Gate {
    fn purge(&mut self, now: Instant) {
        self.reserved
            .retain(|_, at| now.duration_since(*at) < RESERVE_TTL);
        for q in self.queues.values_mut() {
            q.retain(|(_, seen)| now.duration_since(*seen) < QUEUE_TTL);
        }
        self.queues.retain(|_, q| !q.is_empty());
    }

    fn occupied(&self, root: Hash, active: &HashSet<EndpointId>) -> usize {
        let reserved = self
            .reserved
            .keys()
            .filter(|(r, p)| *r == root && !active.contains(p))
            .count();
        active.len() + reserved
    }

    fn holds(&self, root: Hash, peer: EndpointId, active: &HashSet<EndpointId>) -> bool {
        active.contains(&peer) || self.reserved.contains_key(&(root, peer))
    }

    /// Answer to a `hello` of `peer` for `root`. `max == 0` means unlimited.
    pub(crate) fn admit(
        &mut self,
        root: Hash,
        peer: EndpointId,
        active: &HashSet<EndpointId>,
        max: u32,
        now: Instant,
    ) -> Admit {
        self.purge(now);
        if max == 0 || self.holds(root, peer, active) {
            if max != 0 && !active.contains(&peer) {
                self.reserved.insert((root, peer), now);
            }
            return Admit::Welcome;
        }
        let free = self.occupied(root, active) < max as usize;
        let queue = self.queues.entry(root).or_default();
        let first = queue.front().is_none_or(|(p, _)| *p == peer);
        if free && first {
            queue.retain(|(p, _)| *p != peer);
            self.reserved.insert((root, peer), now);
            return Admit::Welcome;
        }
        let pos = match queue.iter().position(|(p, _)| *p == peer) {
            Some(i) => {
                queue[i].1 = now;
                i
            }
            None => {
                queue.push_back((peer, now));
                queue.len() - 1
            }
        };
        Admit::Busy(pos as u32 + 1)
    }

    /// Whether a blob request of `peer` for `root` is served (also for clients that skipped
    /// `hello`: they get a free slot only when nobody waits).
    pub(crate) fn may_request(
        &mut self,
        root: Hash,
        peer: EndpointId,
        active: &HashSet<EndpointId>,
        max: u32,
        now: Instant,
    ) -> bool {
        self.purge(now);
        if max == 0 || self.holds(root, peer, active) {
            return true;
        }
        let nobody_waits = self.queues.get(&root).is_none_or(VecDeque::is_empty);
        nobody_waits && self.occupied(root, active) < max as usize
    }

    /// Peers waiting for `root`, in order.
    pub(crate) fn queued(&self, root: Hash, now: Instant) -> Vec<EndpointId> {
        self.queues
            .get(&root)
            .map(|q| {
                q.iter()
                    .filter(|(_, seen)| now.duration_since(*seen) < QUEUE_TTL)
                    .map(|(p, _)| *p)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The peer made its first request: it is active now, the reservation is not needed.
    pub(crate) fn activated(&mut self, root: Hash, peer: EndpointId) {
        self.reserved.remove(&(root, peer));
    }

    pub(crate) fn forget_share(&mut self, root: Hash) {
        self.queues.remove(&root);
        self.reserved.retain(|(r, _), _| *r != root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::SecretKey;

    fn peer(n: u8) -> EndpointId {
        SecretKey::from_bytes(&[n; 32]).public()
    }

    #[test]
    fn unlimited_always_welcomes() {
        let mut g = Gate::default();
        let root = Hash::new(b"x");
        let now = Instant::now();
        for n in 1..10 {
            assert_eq!(g.admit(root, peer(n), &HashSet::new(), 0, now), Admit::Welcome);
        }
    }

    #[test]
    fn fifo_queue_and_slot_release() {
        let mut g = Gate::default();
        let root = Hash::new(b"x");
        let t0 = Instant::now();
        let (a, b, c) = (peer(1), peer(2), peer(3));
        let mut active = HashSet::new();

        assert_eq!(g.admit(root, a, &active, 1, t0), Admit::Welcome);
        active.insert(a);
        g.activated(root, a);
        assert_eq!(g.admit(root, b, &active, 1, t0), Admit::Busy(1));
        assert_eq!(g.admit(root, c, &active, 1, t0), Admit::Busy(2));
        // Without hello, c cannot jump the queue either.
        assert!(!g.may_request(root, c, &active, 1, t0));
        assert!(g.may_request(root, a, &active, 1, t0));

        // a leaves, its reservation is long gone: b is first.
        active.clear();
        let t1 = t0 + RESERVE_TTL + Duration::from_secs(1);
        assert_eq!(g.admit(root, c, &active, 1, t0 + Duration::from_secs(1)), Admit::Busy(2));
        assert_eq!(g.admit(root, b, &active, 1, t0 + Duration::from_secs(1)), Admit::Welcome);
        assert!(g.may_request(root, b, &active, 1, t0 + Duration::from_secs(2)));
        // b's reservation holds the slot (b has not requested yet).
        assert_eq!(g.admit(root, c, &active, 1, t0 + Duration::from_secs(2)), Admit::Busy(1));
        // b never came: the reservation expires and c gets the slot.
        assert_eq!(g.admit(root, c, &active, 1, t1 + Duration::from_secs(2)), Admit::Welcome);
    }

    #[test]
    fn queue_entries_expire() {
        let mut g = Gate::default();
        let root = Hash::new(b"x");
        let t0 = Instant::now();
        let active: HashSet<_> = [peer(1)].into();
        assert_eq!(g.admit(root, peer(2), &active, 1, t0), Admit::Busy(1));
        assert_eq!(g.queued(root, t0), vec![peer(2)]);
        assert!(g.queued(root, t0 + QUEUE_TTL).is_empty());
    }

    #[test]
    fn rate_limiter_pays_back_debt() {
        let lim = RateLimiter::new(1000);
        // Burst = 250 bytes; 1250 bytes → 1 s of debt.
        let first = lim.reserve(250);
        assert!(first.is_zero() || first < Duration::from_millis(260));
        let wait = lim.reserve(1000);
        assert!(wait >= Duration::from_millis(900), "{wait:?}");
        lim.set_rate(0);
        assert!(lim.reserve(1 << 30).is_zero());
    }
}
