//! TCP connections inside a tunnel, as tokio AsyncRead/AsyncWrite streams.

use super::Inner;
use anyhow::{anyhow, Result};
use smoltcp::iface::SocketHandle;
use smoltcp::socket::tcp::{Socket, SocketBuffer, State};
use smoltcp::wire::{IpAddress, IpEndpoint};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

const RX_BUF: usize = 1 << 20; // the receive window: large, so one stream can go fast
const TX_BUF: usize = 512 << 10;

pub struct TcpStream {
    inner: Arc<Inner>,
    handle: SocketHandle,
    peer: SocketAddr,
}

impl TcpStream {
    pub(crate) async fn connect(inner: Arc<Inner>, addr: SocketAddr) -> Result<TcpStream> {
        let local_ip: IpAddress = match addr.ip() {
            IpAddr::V4(_) => IpAddress::Ipv4(inner.v4.ok_or_else(|| anyhow!("{} has no IPv4 address", inner.name))?),
            IpAddr::V6(_) => IpAddress::Ipv6(inner.v6.ok_or_else(|| anyhow!("{} has no IPv6 address", inner.name))?),
        };
        let handle = {
            let mut st = inner.stack.lock().unwrap();
            let mut s = Socket::new(SocketBuffer::new(vec![0; RX_BUF]), SocketBuffer::new(vec![0; TX_BUF]));
            s.set_nagle_enabled(false);
            let remote = IpEndpoint::new(IpAddress::from(addr.ip()), addr.port());
            let local = IpEndpoint::new(local_ip, inner.ephemeral_port());
            let super::Stack { iface, sockets, .. } = &mut *st;
            s.connect(iface.context(), remote, local).map_err(|e| anyhow!("connect: {e}"))?;
            sockets.add(s)
        };
        inner.poke.notify_one();
        let stream = TcpStream { inner, handle, peer: addr };
        std::future::poll_fn(|cx| {
            let mut st = stream.inner.stack.lock().unwrap();
            let s = st.sockets.get_mut::<Socket>(stream.handle);
            match s.state() {
                State::Established => Poll::Ready(Ok(())),
                State::Closed | State::TimeWait | State::Closing | State::LastAck => {
                    Poll::Ready(Err(anyhow!("connection to {} refused or reset", stream.peer)))
                }
                _ => {
                    s.register_send_waker(cx.waker());
                    s.register_recv_waker(cx.waker());
                    Poll::Pending
                }
            }
        })
        .await?;
        Ok(stream)
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }
}

impl AsyncRead for TcpStream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let mut st = self.inner.stack.lock().unwrap();
        let s = st.sockets.get_mut::<Socket>(self.handle);
        if s.can_recv() {
            let n = s
                .recv_slice(buf.initialize_unfilled())
                .map_err(|e| io::Error::new(io::ErrorKind::ConnectionReset, e.to_string()))?;
            buf.advance(n);
            drop(st);
            self.inner.rx.fetch_add(n as u64, Ordering::Relaxed);
            self.inner.poke.notify_one(); // the window opened: let the stack tell the peer
            return Poll::Ready(Ok(()));
        }
        if !s.may_recv() {
            return Poll::Ready(Ok(())); // FIN received or connection gone: end of stream
        }
        s.register_recv_waker(cx.waker());
        Poll::Pending
    }
}

impl AsyncWrite for TcpStream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        let mut st = self.inner.stack.lock().unwrap();
        let s = st.sockets.get_mut::<Socket>(self.handle);
        if !s.may_send() {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        if s.can_send() {
            let n = s.send_slice(data).map_err(|e| io::Error::new(io::ErrorKind::BrokenPipe, e.to_string()))?;
            drop(st);
            self.inner.tx.fetch_add(n as u64, Ordering::Relaxed);
            self.inner.poke.notify_one();
            return Poll::Ready(Ok(n));
        }
        s.register_send_waker(cx.waker());
        Poll::Pending
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    /// Half-close: sends FIN, reading continues.
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.inner.stack.lock().unwrap().sockets.get_mut::<Socket>(self.handle).close();
        self.inner.poke.notify_one();
        Poll::Ready(Ok(()))
    }
}

impl Drop for TcpStream {
    fn drop(&mut self) {
        if let Ok(mut st) = self.inner.stack.lock() {
            st.sockets.get_mut::<Socket>(self.handle).close();
            st.dying.push((self.handle, Instant::now()));
        }
        self.inner.poke.notify_one();
    }
}
