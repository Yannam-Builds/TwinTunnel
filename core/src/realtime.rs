//! Call and game protection (opt-in): notices a voice call or game on a network from the shape of
//! its UDP traffic, and eases TwinTunnel's own bulk transfers off that network while it lasts.
//!
//! Only counts are kept: packets and bytes per second in each direction for the last few seconds of
//! each UDP association, in memory. No payload is read, nothing is stored or sent anywhere, and no
//! port number decides anything. A flow looks like a call or game when, for four seconds straight,
//! it carries a steady stream of small packets both ways: 15 to 200 packets a second each way,
//! averaging at most 400 bytes, under 400 kbit/s, with an even rate (DNS is too short, browsing over
//! QUIC and video use big packets, torrents are bursty and big).
//!
//! What happens then: link downloads on that network drop to one stream, new link downloads and new
//! torrent connections prefer other networks. Nothing is duplicated, no paused or capped network is
//! used, and the protection lifts ten seconds after the last such flow ends.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

const WINDOW: usize = 4;
const RING: usize = WINDOW + 1;
const HOLD_SECS: u64 = 10;

/// Counters of one UDP association: a small ring of one-second buckets.
pub struct FlowMeter {
    born: Instant,
    /// [bucket][up packets, up bytes, down packets, down bytes]
    ring: [[AtomicU32; 4]; RING],
    /// which second each bucket holds
    second: [AtomicU64; RING],
}

impl FlowMeter {
    fn new() -> FlowMeter {
        FlowMeter { born: Instant::now(), ring: Default::default(), second: Default::default() }
    }

    fn now(&self) -> u64 {
        self.born.elapsed().as_secs()
    }

    /// Counts one datagram (`up` = leaving for the network).
    pub fn note(&self, up: bool, bytes: usize) {
        let sec = self.now();
        let i = (sec as usize) % RING;
        if self.second[i].swap(sec, Ordering::Relaxed) != sec {
            for c in &self.ring[i] {
                c.store(0, Ordering::Relaxed);
            }
        }
        let (p, b) = if up { (0, 1) } else { (2, 3) };
        self.ring[i][p].fetch_add(1, Ordering::Relaxed);
        self.ring[i][b].fetch_add(bytes.min(u32::MAX as usize) as u32, Ordering::Relaxed);
    }

    /// The last WINDOW full seconds, oldest first, or None if the flow is younger than that.
    fn window(&self) -> Option<[[u32; 4]; WINDOW]> {
        let now = self.now();
        if now < WINDOW as u64 {
            return None;
        }
        let mut out = [[0u32; 4]; WINDOW];
        for (k, sec) in (now - WINDOW as u64..now).enumerate() {
            let i = (sec as usize) % RING;
            if self.second[i].load(Ordering::Relaxed) == sec {
                for j in 0..4 {
                    out[k][j] = self.ring[i][j].load(Ordering::Relaxed);
                }
            }
        }
        Some(out)
    }

    pub fn looks_realtime(&self) -> bool {
        self.window().is_some_and(|w| classify(&w))
    }
}

/// The rule itself, on per-second [up pkts, up bytes, down pkts, down bytes].
pub fn classify(w: &[[u32; 4]; WINDOW]) -> bool {
    for dir in [0usize, 2] {
        let pkts: Vec<f64> = w.iter().map(|s| s[dir] as f64).collect();
        let bytes: f64 = w.iter().map(|s| s[dir + 1] as f64).sum();
        let total: f64 = pkts.iter().sum();
        if pkts.iter().any(|p| !(15.0..=200.0).contains(p)) {
            return false;
        }
        if bytes / total > 400.0 {
            return false;
        }
        if bytes / WINDOW as f64 * 8.0 > 400_000.0 {
            return false;
        }
        // steady: the per-second counts stay within about a third of their mean
        let mean = total / WINDOW as f64;
        let var = pkts.iter().map(|p| (p - mean).powi(2)).sum::<f64>() / WINDOW as f64;
        if var.sqrt() / mean > 0.35 {
            return false;
        }
    }
    true
}

/// All live flows, by network.
#[derive(Default)]
pub struct Watch {
    flows: Mutex<Vec<(String, Weak<FlowMeter>)>>,
    /// network id -> when a call or game was last seen on it
    seen: Mutex<std::collections::HashMap<String, Instant>>,
}

impl Watch {
    /// A meter for a new UDP association on `link`.
    pub fn track(&self, link: &str) -> Arc<FlowMeter> {
        let m = Arc::new(FlowMeter::new());
        let mut f = self.flows.lock().unwrap();
        f.retain(|(_, w)| w.strong_count() > 0);
        f.push((link.to_string(), Arc::downgrade(&m)));
        m
    }

    /// Once a second: which networks have a call or game now (held for HOLD_SECS after it ends).
    pub fn tick(&self) -> std::collections::HashSet<String> {
        let live: Vec<(String, Arc<FlowMeter>)> = {
            let mut f = self.flows.lock().unwrap();
            f.retain(|(_, w)| w.strong_count() > 0);
            f.iter().filter_map(|(l, w)| w.upgrade().map(|m| (l.clone(), m))).collect()
        };
        let mut seen = self.seen.lock().unwrap();
        for (l, m) in live {
            if m.looks_realtime() {
                seen.insert(l, Instant::now());
            }
        }
        seen.retain(|_, at| at.elapsed().as_secs() < HOLD_SECS);
        seen.keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steady(pkts: u32, size: u32) -> [[u32; 4]; WINDOW] {
        [[pkts, pkts * size, pkts, pkts * size]; WINDOW]
    }

    #[test]
    fn calls_and_games_but_not_the_rest() {
        assert!(classify(&steady(50, 160)), "voice: 50 packets/s of 160 bytes");
        assert!(classify(&steady(30, 90)), "game: 30 small packets/s");
        assert!(classify(&steady(64, 250)), "game: 64 ticks/s");
        assert!(!classify(&steady(3, 80)), "DNS-like trickle");
        assert!(!classify(&steady(120, 1200)), "QUIC browsing or video: big packets");
        assert!(!classify(&steady(600, 1400)), "bulk");
        assert!(!classify(&steady(190, 380)), "too much data for a call (580 kbit/s)");
        // one-way: a stream with only ACK-like replies
        assert!(!classify(&[[50, 8000, 2, 100]; WINDOW]));
        // bursty: torrent-like
        assert!(!classify(&[[150, 30000, 150, 30000], [16, 3000, 16, 3000], [140, 28000, 140, 28000], [20, 4000, 20, 4000]]));
    }

    #[test]
    fn meter_counts_seconds() {
        let m = FlowMeter::new();
        m.note(true, 100);
        m.note(false, 200);
        let i = 0;
        assert_eq!(m.ring[i][0].load(Ordering::Relaxed), 1);
        assert_eq!(m.ring[i][3].load(Ordering::Relaxed), 200);
        assert!(m.window().is_none(), "too young to judge");
    }
}
