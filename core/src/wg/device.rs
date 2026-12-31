//! The smoltcp side of the tunnel: IP packets queue in from WireGuard and out to it.
//!
//! Packet buffers are reused: a packet the stack has read, or one that has been encrypted and
//! sent, goes back to `free`, so a fast transfer doesn't allocate per packet.

use smoltcp::phy::{self, Device, DeviceCapabilities, Medium};
use smoltcp::time::Instant;
use std::collections::VecDeque;

/// Spare buffers kept for reuse; more than this are dropped (a burst shouldn't pin memory).
const KEEP: usize = 256;

pub(crate) struct QueueDevice {
    pub rx: VecDeque<Vec<u8>>,
    pub tx: VecDeque<Vec<u8>>,
    /// Spares for packets the stack sends.
    pub free: Vec<Vec<u8>>,
    /// Packets the stack has read; the tunnel loop moves them back to `free`.
    pub spent: Vec<Vec<u8>>,
    mtu: usize,
}

impl QueueDevice {
    pub fn new(mtu: usize) -> Self {
        QueueDevice { rx: VecDeque::new(), tx: VecDeque::new(), free: Vec::new(), spent: Vec::new(), mtu }
    }

    /// Puts read packets back with the spares.
    pub fn recycle(&mut self) {
        while let Some(b) = self.spent.pop() {
            self.give(b);
        }
    }

    pub fn give(&mut self, b: Vec<u8>) {
        if self.free.len() < KEEP && b.capacity() >= 1024 {
            self.free.push(b);
        }
    }
}

pub(crate) struct Rx<'a>(Option<Vec<u8>>, &'a mut Vec<Vec<u8>>);
pub(crate) struct Tx<'a>(&'a mut VecDeque<Vec<u8>>, &'a mut Vec<Vec<u8>>);

impl phy::RxToken for Rx<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(mut self, f: F) -> R {
        let b = self.0.take().unwrap_or_default();
        let r = f(&b);
        if self.1.len() < KEEP {
            self.1.push(b);
        }
        r
    }
}

impl phy::TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut buf = self.1.pop().unwrap_or_default();
        buf.clear();
        buf.resize(len, 0);
        let r = f(&mut buf);
        self.0.push_back(buf);
        r
    }
}

impl Device for QueueDevice {
    type RxToken<'a> = Rx<'a>;
    type TxToken<'a> = Tx<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Rx<'_>, Tx<'_>)> {
        let p = self.rx.pop_front()?;
        let QueueDevice { tx, free, spent, .. } = self;
        Some((Rx(Some(p), spent), Tx(tx, free)))
    }

    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        let QueueDevice { tx, free, .. } = self;
        Some(Tx(tx, free))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ip;
        c.max_transmission_unit = self.mtu;
        c
    }
}
