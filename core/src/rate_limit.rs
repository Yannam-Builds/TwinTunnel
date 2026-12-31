//! Speed limits: token buckets shared by every connection on a network (and one for Slow mode).
//!
//! TCP is paced by reading more slowly: the relay takes tokens before it reads the next block, so
//! the sender's window fills and it slows down at the source. UDP can't be slowed that way: datagrams
//! going out wait their turn, datagrams arriving over the limit are dropped. An unset limit costs one
//! atomic load per block.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

pub struct Bucket {
    /// bytes per second; 0 = no limit
    rate: AtomicU64,
    state: Mutex<State>,
    changed: watch::Sender<u64>,
    refunded: tokio::sync::Notify,
    /// Bytes waiting for an outgoing datagram, bounded to one packet when refilling.
    datagram_waiting: AtomicUsize,
}

struct State {
    tokens: f64,
    at: Instant,
    /// Cumulative tickets for TCP bytes that already moved, and how many have been paid.
    billed: f64,
    paid: f64,
}

impl State {
    fn new(tokens: f64) -> Self {
        Self { tokens, at: Instant::now(), billed: 0.0, paid: 0.0 }
    }

    fn pay_tcp(&mut self, n: f64) {
        let n = n.min(self.tokens).min(self.billed - self.paid);
        self.tokens -= n;
        self.paid += n;
    }
}

pub(crate) struct Credit<'a> {
    bucket: &'a Bucket,
    paid: usize,
    generation: u64,
    waiting: usize,
}

impl Credit<'_> {
    fn stop_waiting(&mut self) {
        if self.waiting != 0 {
            self.bucket.datagram_waiting.fetch_sub(self.waiting, Ordering::Relaxed);
            self.waiting = 0;
        }
    }

    pub(crate) fn spend(mut self) {
        self.paid = 0;
    }
}

impl Drop for Credit<'_> {
    fn drop(&mut self) {
        self.stop_waiting();
        if self.paid != 0 {
            let mut st = self.bucket.state.lock().unwrap();
            if self.generation == *self.bucket.changed.borrow() {
                st.tokens += self.paid as f64;
                self.bucket.refunded.notify_one();
            }
        }
    }
}

impl Default for Bucket {
    fn default() -> Self {
        Bucket {
            rate: AtomicU64::new(0), state: Mutex::new(State::new(0.0)),
            changed: watch::channel(0).0, refunded: Default::default(), datagram_waiting: Default::default(),
        }
    }
}

impl Bucket {
    pub fn new(bps: u64) -> Bucket {
        let b = Bucket::default();
        b.set_rate(bps);
        b
    }

    pub fn set_rate(&self, bps: u64) {
        let mut st = self.state.lock().unwrap();
        if self.rate.swap(bps, Ordering::Relaxed) != bps {
            *st = State::new(Self::burst(bps));
            self.changed.send_modify(|v| *v += 1);
        }
    }

    pub fn rate(&self) -> u64 {
        self.rate.load(Ordering::Relaxed)
    }

    /// Allowed burst: an eighth of a second, at least 16 KiB.
    fn burst(rate: u64) -> f64 {
        (rate as f64 / 8.0).max(16384.0)
    }

    fn refill(st: &mut State, rate: u64, need: usize) {
        let now = Instant::now();
        st.tokens += now.duration_since(st.at).as_secs_f64() * rate as f64;
        st.at = now;
        // Whatever couldn't have been saved for a datagram pays older TCP bytes.
        let burst = Self::burst(rate).max(need as f64);
        let excess = (st.tokens - burst).max(0.0);
        st.pay_tcp(excess);
        st.tokens = st.tokens.min(burst);
    }

    /// Queue bytes that already moved, in completion order. Any waiter can pay older tickets.
    /// No stream owns the head of the queue, and UDP can draw available tokens independently.
    pub(crate) fn charge(self: &Arc<Self>, n: usize) -> Option<std::pin::Pin<Box<dyn Future<Output = ()> + Send>>> {
        if n == 0 || self.rate() == 0 {
            return None;
        }
        let mut changed = self.changed.subscribe();
        let ticket = {
            let mut st = self.state.lock().unwrap();
            let rate = self.rate();
            if rate == 0 {
                return None;
            }
            changed.borrow_and_update();
            let datagram = self.datagram_waiting.load(Ordering::Relaxed).min(64 << 10);
            Self::refill(&mut st, rate, datagram);
            let empty = st.billed == st.paid;
            st.billed += n as f64;
            if empty {
                let available = (st.tokens - datagram as f64).max(0.0);
                st.pay_tcp(available);
            }
            if st.billed == st.paid {
                return None;
            }
            st.billed
        };
        let bucket = self.clone();
        Some(Box::pin(async move {
            loop {
                let wait = {
                    let mut st = bucket.state.lock().unwrap();
                    let rate = bucket.rate();
                    if rate == 0 || changed.has_changed().unwrap_or(true) {
                        return;
                    }
                    let datagram = bucket.datagram_waiting.load(Ordering::Relaxed).min(64 << 10);
                    Self::refill(&mut st, rate, datagram);
                    let available = (st.tokens - datagram as f64).max(0.0);
                    let due = (ticket - st.paid).max(0.0);
                    st.pay_tcp(due.min(available));
                    let left = ticket - st.paid;
                    if left < 0.001 {
                        return;
                    }
                    // Wait for this much real traffic to be paid, then check again.
                    Duration::from_secs_f64(left.min(Self::burst(rate)) / rate as f64)
                };
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = changed.changed() => return,
                }
            }
        }))
    }

    /// Waits until `n` bytes fit under the limit.
    pub async fn take(&self, n: usize) {
        if n == 0 || self.rate() == 0 {
            return;
        }
        self.reserve(n).await.spend();
    }

    pub(crate) async fn reserve(&self, mut n: usize) -> Credit<'_> {
        let mut credit = Credit { bucket: self, paid: 0, generation: 0, waiting: 0 };
        if n == 0 || self.rate() == 0 {
            return credit;
        }
        credit.waiting = n.min(64 << 10);
        self.datagram_waiting.fetch_add(credit.waiting, Ordering::Relaxed);
        let mut changed = self.changed.subscribe();
        let total = n;
        while n > 0 {
            let chunk = n.min(64 << 10);
            loop {
                changed.borrow_and_update();
                let wait = {
                    let mut st = self.state.lock().unwrap();
                    let rate = self.rate();
                    if rate == 0 {
                        credit.stop_waiting();
                        return credit;
                    }
                    let generation = *self.changed.borrow();
                    if credit.generation != generation {
                        n = total;
                        credit.paid = 0;
                        credit.generation = generation;
                    }
                    let chunk = n.min(chunk);
                    Self::refill(&mut st, rate, chunk);
                    if st.tokens >= chunk as f64 {
                        st.tokens -= chunk as f64;
                        credit.paid += chunk;
                        n -= chunk;
                        break;
                    }
                    Duration::from_secs_f64((chunk as f64 - st.tokens) / rate as f64)
                };
                // Sleep without owning tokens for this chunk or holding a lock.
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = changed.changed() => {}
                    _ = self.refunded.notified() => {}
                }
            }
        }
        credit.stop_waiting();
        credit
    }

    /// For datagrams that can't wait: false = over the limit, drop it.
    pub fn try_take(&self, n: usize) -> bool {
        if self.rate() == 0 {
            return true;
        }
        let mut st = self.state.lock().unwrap();
        let rate = self.rate();
        if rate == 0 {
            return true;
        }
        Self::refill(&mut st, rate, n);
        if st.tokens < n as f64 {
            return false;
        }
        st.tokens -= n as f64;
        true
    }
}

/// A network's limits: one bucket per direction.
#[derive(Default)]
pub struct Shaper {
    pub down: Arc<Bucket>,
    pub up: Arc<Bucket>,
}

impl Shaper {
    /// Megabits per second (None = no limit) to bytes per second.
    pub fn set_mbps(&self, down: Option<f64>, up: Option<f64>) {
        self.down.set_rate(mbps_to_bps(down));
        self.up.set_rate(mbps_to_bps(up));
    }
}

pub fn mbps_to_bps(m: Option<f64>) -> u64 {
    m.filter(|m| m.is_finite() && *m > 0.0).map(|m| (m * 1_000_000.0 / 8.0) as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn paces_to_the_rate() {
        let b = Bucket::new(1_000_000);
        let t = Instant::now();
        for _ in 0..50 {
            b.take(20_000).await; // 1 MB at 1 MB/s, minus the first burst
        }
        let s = t.elapsed().as_secs_f64();
        assert!(s > 0.75 && s < 1.3, "took {s}s");
    }

    #[tokio::test]
    async fn unset_is_free() {
        let b = Bucket::default();
        let t = Instant::now();
        for _ in 0..100_000 {
            b.take(65536).await;
        }
        assert!(t.elapsed() < Duration::from_millis(200));
    }

    #[test]
    fn drops_datagrams_over_the_limit() {
        let b = Bucket::new(100_000);
        let mut sent = 0;
        for _ in 0..100 {
            if b.try_take(1200) {
                sent += 1;
            }
        }
        // A burst gets through right away; the rest is dropped.
        assert!(sent > 5 && sent < 40, "{sent}");
    }

    #[tokio::test]
    async fn tcp_waiters_leave_fresh_tokens_for_datagrams() {
        let b = Arc::new(Bucket::new(100_000));
        let mut first = b.charge(32_768).unwrap();
        assert!(futures_util::poll!(&mut first).is_pending());
        b.state.lock().unwrap().at -= Duration::from_millis(20);
        assert!(b.try_take(1200));
        let later = b.charge(512).unwrap();
        drop(first);
        b.state.lock().unwrap().at -= Duration::from_secs(1);
        tokio::time::timeout(Duration::from_millis(100), later).await.unwrap();
    }

    #[tokio::test]
    async fn large_datagram_collects_tokens_while_tcp_waits() {
        let b = Arc::new(Bucket::new(12_500));
        let mut tcp = b.charge(32_768).unwrap();
        let mut udp = Box::pin(b.reserve(65_000));
        assert!(futures_util::poll!(&mut udp).is_pending());
        assert!(futures_util::poll!(&mut tcp).is_pending());
        b.state.lock().unwrap().at -= Duration::from_secs(6);
        let _later = b.charge(1024);
        b.refunded.notify_waiters();
        let std::task::Poll::Ready(credit) = futures_util::poll!(&mut udp) else {
            panic!("TCP consumed the datagram's tokens");
        };
        credit.spend();
    }

    #[tokio::test]
    async fn cancellation_refunds_tokens_and_disabling_wakes_waiters() {
        let b = Bucket::new(1);
        let unused = b.reserve(8192).await;
        assert!(!b.try_take(12_000));
        drop(unused);
        assert!(b.try_take(12_000));

        let a = b.take(32_768);
        let c = b.take(32_768);
        tokio::pin!(a, c);
        assert!(futures_util::poll!(&mut a).is_pending());
        assert!(futures_util::poll!(&mut c).is_pending());
        b.set_rate(0);
        tokio::time::timeout(Duration::from_secs(1), async { tokio::join!(a, c); }).await.unwrap();
    }
}
