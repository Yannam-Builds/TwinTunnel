//! UDP sockets inside a tunnel (DNS, SOCKS UDP relay: DHT, uTP, UDP trackers, games).

use super::Inner;
use anyhow::{anyhow, Result};
use smoltcp::iface::SocketHandle;
use smoltcp::socket::udp::{PacketBuffer, PacketMetadata, Socket};
use smoltcp::wire::{IpAddress, IpEndpoint, IpListenEndpoint};
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::task::Poll;

pub struct UdpSocket {
    inner: Arc<Inner>,
    handle: SocketHandle,
    port: u16,
    _room: tokio::sync::OwnedSemaphorePermit,
}

impl UdpSocket {
    pub(crate) fn bind(inner: Arc<Inner>, v6: bool) -> Result<UdpSocket> {
        let addr: IpAddress = if v6 {
            IpAddress::Ipv6(inner.v6.ok_or_else(|| anyhow!("{} has no IPv6 address", inner.name))?)
        } else {
            IpAddress::Ipv4(inner.v4.ok_or_else(|| anyhow!("{} has no IPv4 address", inner.name))?)
        };
        let bulk = super::WINDOW.try_with(|w| *w == super::Window::Narrow).unwrap_or(false);
        let (size, room) = [256 << 10, 64 << 10].into_iter().find_map(|size| {
            super::buffer_room_for(2 * (size + 256 * std::mem::size_of::<PacketMetadata>()), bulk).map(|p| (size, p))
        }).ok_or_else(|| anyhow!("Tunnel datagram buffers are full"))?;
        let meta = || vec![PacketMetadata::EMPTY; 256];
        let mut s = Socket::new(PacketBuffer::new(meta(), vec![0; size]), PacketBuffer::new(meta(), vec![0; size]));
        let (handle, port) = {
            let mut st = inner.stack.lock().map_err(|_| anyhow!("Tunnel stopped"))?;
            if inner.closed.is_cancelled() {
                return Err(anyhow!("Tunnel stopped"));
            }
            let port = st.free_port(true)?;
            s.bind(IpListenEndpoint { addr: Some(addr), port }).map_err(|e| anyhow!("udp bind: {e}"))?;
            st.udp_ports.insert(port);
            (st.sockets.add(s), port)
        };
        Ok(UdpSocket { inner, handle, port, _room: room })
    }

    pub async fn send_to(&self, data: &[u8], to: SocketAddr) -> Result<()> {
        let ep = IpEndpoint::new(IpAddress::from(to.ip()), to.port());
        let send = std::future::poll_fn(|cx| {
            let mut st = self.inner.stack.lock().map_err(|_| anyhow!("Tunnel stopped"))?;
            let s = st.sockets.get_mut::<Socket>(self.handle);
            if s.can_send() {
                Poll::Ready(s.send_slice(data, ep).map_err(|e| anyhow!("udp send: {e}")))
            } else {
                s.register_send_waker(cx.waker());
                Poll::Pending
            }
        });
        tokio::select! {
            biased;
            _ = self.inner.closed.cancelled() => return Err(anyhow!("Tunnel stopped")),
            result = send => result?,
        }
        self.inner.tx.fetch_add(data.len() as u64, Ordering::Relaxed);
        self.inner.poke.notify_one();
        Ok(())
    }

    pub async fn recv_from(&self, buf: &mut [u8]) -> Result<(usize, SocketAddr)> {
        let recv = std::future::poll_fn(|cx| {
            let mut st = self.inner.stack.lock().map_err(|_| anyhow!("Tunnel stopped"))?;
            let s = st.sockets.get_mut::<Socket>(self.handle);
            match s.recv_slice(buf) {
                Ok((n, meta)) => {
                    let from = SocketAddr::new(meta.endpoint.addr.into(), meta.endpoint.port);
                    Poll::Ready(anyhow::Ok((n, from)))
                }
                Err(smoltcp::socket::udp::RecvError::Exhausted) => {
                    s.register_recv_waker(cx.waker());
                    Poll::Pending
                }
                Err(e) => Poll::Ready(Err(anyhow!("udp recv: {e}"))),
            }
        });
        let r = tokio::select! {
            biased;
            _ = self.inner.closed.cancelled() => return Err(anyhow!("Tunnel stopped")),
            result = recv => result?,
        };
        self.inner.rx.fetch_add(r.0 as u64, Ordering::Relaxed);
        Ok(r)
    }
}

impl Drop for UdpSocket {
    fn drop(&mut self) {
        if let Ok(mut st) = self.inner.stack.lock() {
            st.sockets.remove(self.handle);
            st.udp_ports.remove(&self.port);
        }
    }
}
