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
}

impl UdpSocket {
    pub(crate) fn bind(inner: Arc<Inner>, v6: bool) -> Result<UdpSocket> {
        let addr: IpAddress = if v6 {
            IpAddress::Ipv6(inner.v6.ok_or_else(|| anyhow!("{} has no IPv6 address", inner.name))?)
        } else {
            IpAddress::Ipv4(inner.v4.ok_or_else(|| anyhow!("{} has no IPv4 address", inner.name))?)
        };
        let meta = || vec![PacketMetadata::EMPTY; 256];
        let mut s = Socket::new(PacketBuffer::new(meta(), vec![0; 256 << 10]), PacketBuffer::new(meta(), vec![0; 256 << 10]));
        s.bind(IpListenEndpoint { addr: Some(addr), port: inner.ephemeral_port() })
            .map_err(|e| anyhow!("udp bind: {e}"))?;
        let handle = inner.stack.lock().unwrap().sockets.add(s);
        Ok(UdpSocket { inner, handle })
    }

    pub async fn send_to(&self, data: &[u8], to: SocketAddr) -> Result<()> {
        let ep = IpEndpoint::new(IpAddress::from(to.ip()), to.port());
        std::future::poll_fn(|cx| {
            let mut st = self.inner.stack.lock().unwrap();
            let s = st.sockets.get_mut::<Socket>(self.handle);
            if s.can_send() {
                Poll::Ready(s.send_slice(data, ep).map_err(|e| anyhow!("udp send: {e}")))
            } else {
                s.register_send_waker(cx.waker());
                Poll::Pending
            }
        })
        .await?;
        self.inner.tx.fetch_add(data.len() as u64, Ordering::Relaxed);
        self.inner.poke.notify_one();
        Ok(())
    }

    pub async fn recv_from(&self, buf: &mut [u8]) -> Result<(usize, SocketAddr)> {
        let r = std::future::poll_fn(|cx| {
            let mut st = self.inner.stack.lock().unwrap();
            let s = st.sockets.get_mut::<Socket>(self.handle);
            match s.recv_slice(buf) {
                Ok((n, meta)) => {
                    let from = SocketAddr::new(meta.endpoint.addr.into(), meta.endpoint.port);
                    Poll::Ready(Ok((n, from)))
                }
                Err(smoltcp::socket::udp::RecvError::Exhausted) => {
                    s.register_recv_waker(cx.waker());
                    Poll::Pending
                }
                Err(e) => Poll::Ready(Err(anyhow!("udp recv: {e}"))),
            }
        })
        .await?;
        self.inner.rx.fetch_add(r.0 as u64, Ordering::Relaxed);
        Ok(r)
    }
}

impl Drop for UdpSocket {
    fn drop(&mut self) {
        if let Ok(mut st) = self.inner.stack.lock() {
            st.sockets.remove(self.handle);
        }
    }
}
