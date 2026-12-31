use std::{collections::HashMap, sync::Arc};

use librqbit_core::lengths::ChunkInfo;
use parking_lot::Mutex;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

const PER_PEER: usize = 512;

type Pending = Arc<Mutex<HashMap<ChunkInfo, Arc<CancellationToken>>>>;

pub(super) struct UploadRequests {
    pending: Pending,
    slots: Arc<Semaphore>,
}

impl Default for UploadRequests {
    fn default() -> Self {
        Self { pending: Default::default(), slots: Arc::new(Semaphore::new(PER_PEER)) }
    }
}

impl UploadRequests {
    pub fn request(&self, chunk: ChunkInfo, torrent_slots: &Arc<Semaphore>) -> Option<UploadRequest> {
        use std::collections::hash_map::Entry;
        let peer = self.slots.clone().try_acquire_owned().ok()?;
        let torrent = torrent_slots.clone().try_acquire_owned().ok()?;
        let mut pending = self.pending.lock();
        let Entry::Vacant(entry) = pending.entry(chunk.clone()) else { return None };
        let cancel = Arc::new(CancellationToken::new());
        entry.insert(cancel.clone());
        Some(UploadRequest { chunk, cancel, pending: self.pending.clone(), _peer: peer, _torrent: torrent })
    }

    pub fn cancel(&self, chunk: &ChunkInfo) -> bool {
        if let Some(token) = self.pending.lock().remove(chunk) {
            token.cancel();
            return true;
        }
        false
    }

    pub fn cancel_all(&self) -> bool {
        let pending = std::mem::take(&mut *self.pending.lock());
        if pending.is_empty() { return false; }
        for token in pending.into_values() {
            token.cancel();
        }
        true
    }
}

// Keep both permits through the writer, including cancelled requests still in a queue.
pub(crate) struct UploadRequest {
    pub chunk: ChunkInfo,
    pub cancel: Arc<CancellationToken>,
    pending: Pending,
    _peer: OwnedSemaphorePermit,
    _torrent: OwnedSemaphorePermit,
}

impl std::fmt::Debug for UploadRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UploadRequest").field("chunk", &self.chunk).finish()
    }
}

impl Drop for UploadRequest {
    fn drop(&mut self) {
        let mut pending = self.pending.lock();
        if pending.get(&self.chunk).is_some_and(|c| Arc::ptr_eq(c, &self.cancel)) {
            pending.remove(&self.chunk);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use librqbit_core::lengths::Lengths;

    #[test]
    fn cancellation_keeps_queue_space_reserved_until_the_writer_drops_it() {
        let lengths = Lengths::new(32768, 32768).unwrap();
        let piece = lengths.validate_piece_index(0).unwrap();
        let chunk = lengths.chunk_info_from_received_data(piece, 0, 16384).unwrap();
        let torrent = Arc::new(Semaphore::new(2));
        let peer = UploadRequests::default();
        let other_peer = UploadRequests::default();
        let first = peer.request(chunk.clone(), &torrent).unwrap();
        assert!(peer.request(chunk.clone(), &torrent).is_none());
        peer.cancel(&chunk);
        assert!(first.cancel.is_cancelled());
        let next = peer.request(chunk.clone(), &torrent).unwrap();
        assert!(!next.cancel.is_cancelled());
        assert!(other_peer.request(chunk.clone(), &torrent).is_none());
        // The admission sweep drops cancelled entries while preserving replacements.
        let mut queue = [first, next].into_iter().collect::<std::collections::VecDeque<_>>();
        queue.retain(|request| !request.cancel.is_cancelled());
        assert_eq!(queue.len(), 1);
        assert!(peer.request(chunk.clone(), &torrent).is_none());
        assert!(other_peer.request(chunk, &torrent).is_some());
        drop(queue);
        assert_eq!(torrent.available_permits(), 2);
    }
}
