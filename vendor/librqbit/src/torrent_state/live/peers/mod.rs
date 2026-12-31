use std::{collections::HashSet, net::SocketAddr, sync::{Arc, atomic::Ordering}};

use dashmap::DashMap;
use librqbit_core::lengths::ValidPieceIndex;
use parking_lot::{Mutex, RwLock};

use crate::{
    torrent_state::utils::{TimedExistence, atomic_inc},
    type_aliases::{BF, PeerHandle},
};

use self::stats::{AggregatePeerStats, AggregatePeerStatsAtomic};

use super::peer::{LivePeerState, Peer, PeerRx, PeerState, PeerTx, stats::atomic::PeerCountersAtomic};

pub mod stats;

pub(super) const MAX_KNOWN_PEERS: usize = 2048;

pub(crate) struct PeerStates {
    pub session_stats: Arc<AggregatePeerStatsAtomic>,

    // This keeps track of live addresses we connected to, for PEX.
    pub live_outgoing_peers: RwLock<HashSet<PeerHandle>>,
    pub stats: AggregatePeerStatsAtomic,
    pub states: DashMap<PeerHandle, Peer>,
    pub admit: Mutex<()>,
}

impl Drop for PeerStates {
    fn drop(&mut self) {
        for (_, p) in std::mem::take(&mut self.states).into_iter() {
            p.destroy(self);
        }
    }
}

impl PeerStates {
    pub fn stats(&self) -> AggregatePeerStats {
        self.stats.snapshot()
    }

    // Both insertion paths serialize the capacity check and insertion.
    pub fn make_room(&self) -> bool {
        while self.states.len() >= MAX_KNOWN_PEERS {
            if self.stats.dead.load(Ordering::Relaxed) == 0
                && self.stats.not_needed.load(Ordering::Relaxed) == 0
            {
                return false;
            }
            let idle = |p: &Peer| matches!(p.get_state(), PeerState::Dead | PeerState::NotNeeded);
            let Some(addr) = self.states.iter().find(|p| idle(p.value())).map(|p| *p.key()) else {
                return false;
            };
            self.drop_peer_if(addr, idle);
        }
        true
    }

    pub fn add_if_not_seen(&self, addr: SocketAddr) -> Option<Arc<PeerCountersAtomic>> {
        let _admit = self.admit.lock();
        if self.states.contains_key(&addr) || !self.make_room() {
            return None;
        }
        let peer = Peer::new_with_outgoing_address(addr);
        let counters = peer.stats.counters.clone();
        atomic_inc(&self.stats.queued);
        atomic_inc(&self.session_stats.queued);
        atomic_inc(&self.stats.seen);
        atomic_inc(&self.session_stats.seen);
        self.states.insert(addr, peer);
        Some(counters)
    }
    pub fn with_peer<R>(&self, addr: PeerHandle, f: impl FnOnce(&Peer) -> R) -> Option<R> {
        self.states.get(&addr).map(|e| f(e.value()))
    }

    pub fn with_peer_mut<R>(
        &self,
        addr: PeerHandle,
        reason: &'static str,
        f: impl FnOnce(&mut Peer) -> R,
    ) -> Option<R> {
        use crate::torrent_state::utils::timeit;
        timeit(reason, || self.states.get_mut(&addr))
            .map(|e| f(TimedExistence::new(e, reason).value_mut()))
    }

    pub fn with_live<R>(&self, addr: PeerHandle, f: impl FnOnce(&LivePeerState) -> R) -> Option<R> {
        self.with_peer(addr, |peer| peer.get_live().map(f))
            .flatten()
    }

    pub fn with_live_mut<R>(
        &self,
        addr: PeerHandle,
        reason: &'static str,
        f: impl FnOnce(&mut LivePeerState) -> R,
    ) -> Option<R> {
        self.with_peer_mut(addr, reason, |peer| peer.get_live_mut().map(f))
            .flatten()
    }

    pub fn drop_peer_if(&self, handle: PeerHandle, remove: impl FnOnce(&Peer) -> bool) -> Option<()> {
        let (_, peer) = self.states.remove_if(&handle, |_, p| remove(p))?;
        peer.destroy(self);
        Some(())
    }

    pub fn is_peer_not_interested_and_has_full_torrent(
        &self,
        handle: PeerHandle,
        total_pieces: usize,
    ) -> bool {
        self.with_live(handle, |live| {
            !live.peer_interested && live.has_full_torrent(total_pieces)
        })
        .unwrap_or(false)
    }

    pub fn mark_peer_interested(&self, handle: PeerHandle, is_interested: bool) -> Option<bool> {
        self.with_live_mut(handle, "mark_peer_interested", |live| {
            let prev = live.peer_interested;
            live.peer_interested = is_interested;
            prev
        })
    }

    pub fn update_bitfield(
        &self,
        handle: PeerHandle,
        bitfield: BF,
        total_pieces: usize,
    ) -> Option<()> {
        self.with_live_mut(handle, "update_bitfield", |live| {
            live.bitfield = bitfield;
            self.update_seeder_flag(live, total_pieces);
        })
    }

    // Recompute the cached "this peer has the full torrent" flag after its bitfield
    // changed, keeping the aggregate seeder counters in sync. Must be called on every
    // bitfield change of a live peer.
    pub fn update_seeder_flag(&self, live: &mut LivePeerState, total_pieces: usize) {
        let seeder = live.has_full_torrent(total_pieces);
        if seeder == live.seeder {
            return;
        }
        live.seeder = seeder;
        self.stats.seeder_flag_changed(seeder);
        self.session_stats.seeder_flag_changed(seeder);
    }

    pub fn mark_peer_connecting(&self, h: PeerHandle, counters: &Arc<PeerCountersAtomic>) -> Option<(PeerRx, PeerTx)> {
        self.with_peer_mut(h, "mark_peer_connecting", |peer| {
            if Arc::ptr_eq(&peer.stats.counters, counters) {
                peer.idle_to_connecting(self)
            } else {
                None
            }
        }).flatten()
    }

    pub fn reset_peer_backoff(&self, handle: PeerHandle) {
        self.with_peer_mut(handle, "reset_peer_backoff", |p| {
            p.stats.reset_backoff();
        });
    }

    pub(crate) fn on_steal(
        &self,
        from_peer: SocketAddr,
        to_peer: SocketAddr,
        stolen_idx: ValidPieceIndex,
    ) {
        self.with_peer(to_peer, |p| {
            atomic_inc(&p.stats.counters.times_i_stole);
        });
        self.with_peer(from_peer, |p| {
            atomic_inc(&p.stats.counters.times_stolen_from_me);
        });
        self.stats.inc_steals();
        self.session_stats.inc_steals();

        self.with_live_mut(from_peer, "send_cancellations", |live| {
            live.cancel_inflight_requests_for_piece(stolen_idx);
        });
    }
}

#[cfg(test)]
mod tests {
    use librqbit_core::hash_id::Id20;

    use super::*;
    use crate::stream_connect::ConnectionKind;

    const TOTAL_PIECES: usize = 8;

    fn full_bitfield() -> BF {
        BF::from_boxed_slice(vec![0xffu8; 1].into_boxed_slice())
    }

    fn empty_bitfield() -> BF {
        BF::from_boxed_slice(vec![0u8; 1].into_boxed_slice())
    }

    fn make_peer_states() -> PeerStates {
        PeerStates {
            session_stats: Default::default(),
            live_outgoing_peers: Default::default(),
            stats: Default::default(),
            states: Default::default(),
            admit: Default::default(),
        }
    }

    // Returns the peer handle, keeping the receiving end of the peer channel alive.
    fn add_live_peer(peers: &PeerStates, addr: &str) -> (PeerHandle, PeerRx) {
        let addr: SocketAddr = addr.parse().unwrap();
        peers.add_if_not_seen(addr).unwrap();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        peers
            .with_peer_mut(addr, "test", |peer| {
                peer.incoming_connection(Id20::default(), tx, peers, ConnectionKind::Tcp)
            })
            .unwrap()
            .unwrap();
        (addr, rx)
    }

    fn live_seeders(peers: &PeerStates) -> (u32, u32) {
        (
            peers.stats().live_seeders,
            peers.session_stats.snapshot().live_seeders,
        )
    }

    #[test]
    fn full_bitfield_counts_as_seeder_and_is_uncounted_on_disconnect() {
        let peers = make_peer_states();
        let (addr, _rx) = add_live_peer(&peers, "127.0.0.1:1234");
        assert_eq!(live_seeders(&peers), (0, 0));

        peers
            .update_bitfield(addr, empty_bitfield(), TOTAL_PIECES)
            .unwrap();
        assert_eq!(live_seeders(&peers), (0, 0));

        peers
            .update_bitfield(addr, full_bitfield(), TOTAL_PIECES)
            .unwrap();
        assert_eq!(live_seeders(&peers), (1, 1));

        // Repeated updates must not double-count.
        peers
            .update_bitfield(addr, full_bitfield(), TOTAL_PIECES)
            .unwrap();
        assert_eq!(live_seeders(&peers), (1, 1));

        peers.drop_peer_if(addr, |_| true).unwrap();
        assert_eq!(live_seeders(&peers), (0, 0));
    }

    #[test]
    fn bitfield_completed_piece_by_piece_counts_as_seeder() {
        let peers = make_peer_states();
        let (addr, _rx) = add_live_peer(&peers, "127.0.0.1:1234");
        peers
            .update_bitfield(addr, empty_bitfield(), TOTAL_PIECES)
            .unwrap();

        for piece in 0..TOTAL_PIECES {
            peers
                .with_live_mut(addr, "test", |live| {
                    *live.bitfield.get_mut(piece).unwrap() = true;
                    peers.update_seeder_flag(live, TOTAL_PIECES);
                })
                .unwrap();
            let expected = u32::from(piece == TOTAL_PIECES - 1);
            assert_eq!(live_seeders(&peers), (expected, expected));
        }
    }

    #[test]
    fn seeder_is_uncounted_when_peer_leaves_live_state() {
        let peers = make_peer_states();
        let (addr, _rx) = add_live_peer(&peers, "127.0.0.1:1234");
        peers
            .update_bitfield(addr, full_bitfield(), TOTAL_PIECES)
            .unwrap();
        assert_eq!(live_seeders(&peers), (1, 1));

        peers.with_peer_mut(addr, "test", |p| p.set_not_needed(&peers)).unwrap();
        assert_eq!(live_seeders(&peers), (0, 0));
    }

    #[test]
    fn eviction_keeps_live_peers_and_cancels_the_removed_peers_retry() {
        use tokio_util::sync::CancellationToken;

        let peers = make_peer_states();
        let (live, _rx) = add_live_peer(&peers, "127.0.0.1:1234");
        let addr = |n: usize| SocketAddr::from(([192, 0, 2, 1], n as u16));
        for n in 1..MAX_KNOWN_PEERS {
            peers.add_if_not_seen(addr(n)).unwrap();
        }
        assert!(peers.add_if_not_seen(addr(MAX_KNOWN_PEERS)).is_none());
        let retry = CancellationToken::new();
        peers.with_peer_mut(addr(1), "test", |p| {
            p.set_state(PeerState::Dead, &peers);
            p.retry = Some(retry.clone().drop_guard());
        }).unwrap();
        peers.add_if_not_seen(addr(MAX_KNOWN_PEERS)).unwrap();
        assert!(retry.is_cancelled());
        assert!(peers.with_peer(addr(1), |_| ()).is_none());
        assert!(peers.with_live(live, |_| true).unwrap());
        let p = peers.stats();
        assert_eq!(p.seen as usize, MAX_KNOWN_PEERS);
        assert_eq!(p.live, 1);
        assert_eq!(p.dead, 0);
        assert_eq!(p.queued, p.seen - 1);
        assert_eq!(peers.session_stats.snapshot().seen, p.seen);
    }

    #[test]
    fn seeders_are_counted_per_peer() {
        let peers = make_peer_states();
        let (a, _rx_a) = add_live_peer(&peers, "127.0.0.1:1234");
        let (b, _rx_b) = add_live_peer(&peers, "127.0.0.1:1235");

        peers
            .update_bitfield(a, full_bitfield(), TOTAL_PIECES)
            .unwrap();
        peers
            .update_bitfield(b, empty_bitfield(), TOTAL_PIECES)
            .unwrap();
        assert_eq!(live_seeders(&peers), (1, 1));

        peers
            .update_bitfield(b, full_bitfield(), TOTAL_PIECES)
            .unwrap();
        assert_eq!(live_seeders(&peers), (2, 2));

        peers.drop_peer_if(a, |_| true).unwrap();
        assert_eq!(live_seeders(&peers), (1, 1));
    }
}
