//! TCP connections inside a tunnel, as tokio AsyncRead/AsyncWrite streams.

use super::Inner;
use anyhow::{anyhow, Result};
use smoltcp::iface::SocketHandle;
use smoltcp::socket::tcp::{Socket, SocketBuffer, State};
use smoltcp::wire::{IpAddress, IpEndpoint};
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_util::sync::WaitForCancellationFutureOwned;

/// How much buffer a connection gets: its receive window, and how much it can have in flight
/// sending. The memory is held for as long as the connection is open (and it is touched as data
/// flows through), so it's sized to what the connection is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    /// One stream that should go as fast as the line allows (a download's range request).
    Wide,
    /// Apps' ordinary connections.
    Normal,
    /// One of many in parallel: torrent peers.
    Narrow,
}

impl Window {
    fn sizes(self) -> (usize, usize) {
        match self {
            Window::Wide => (1 << 20, 64 << 10),
            Window::Normal => (512 << 10, 256 << 10),
            Window::Narrow => (384 << 10, 128 << 10),
        }
    }
}

tokio::task_local! {
    /// The window for tunnel connections opened inside `WINDOW.scope(...)`; Normal otherwise.
    pub static WINDOW: Window;
}

pub struct TcpStream {
    inner: Arc<Inner>,
    handle: SocketHandle,
    port: u16,
    room: Option<tokio::sync::OwnedSemaphorePermit>,
    read_stop: Pin<Box<WaitForCancellationFutureOwned>>,
    write_stop: Pin<Box<WaitForCancellationFutureOwned>>,
    peer: SocketAddr,
    /// We closed our side.
    finished: bool,
}

impl TcpStream {
    pub(crate) async fn connect(inner: Arc<Inner>, addr: SocketAddr) -> Result<TcpStream> {
        let local_ip: IpAddress = match addr.ip() {
            IpAddr::V4(_) => IpAddress::Ipv4(inner.v4.ok_or_else(|| anyhow!("{} has no IPv4 address", inner.name))?),
            IpAddr::V6(_) => IpAddress::Ipv6(inner.v6.ok_or_else(|| anyhow!("{} has no IPv6 address", inner.name))?),
        };
        let window = WINDOW.try_with(|w| *w).unwrap_or(Window::Normal);
        let (rx, tx) = window.sizes();
        let (rx, tx, room) = [(rx, tx, 192 << 10), (128 << 10, 64 << 10, 48 << 10), (32 << 10, 32 << 10, 0)]
            .into_iter().find_map(|(rx, tx, reserve)| {
                // the smallest size may also come out of what's kept for applications
                if reserve != 0 && super::SOCKET_MEMORY.available_permits() < reserve + (rx + tx) / 1024 {
                    return None;
                }
                super::socket_room(&super::SOCKET_MEMORY, &super::APP_MEMORY, rx + tx, window == Window::Narrow)
                    .map(|p| (rx, tx, p))
            })
            .ok_or_else(|| anyhow!("Tunnel connection buffers are full"))?;
        // made before taking the lock: hundreds of peers connecting mustn't hold up the packets
        let mut s = Socket::new(SocketBuffer::new(vec![0; rx]), SocketBuffer::new(vec![0; tx]));
        s.set_nagle_enabled(false);
        let (handle, port) = {
            let mut st = inner.stack.lock().map_err(|_| anyhow!("Tunnel stopped"))?;
            if inner.closed.is_cancelled() {
                return Err(anyhow!("Tunnel stopped"));
            }
            let remote = IpEndpoint::new(IpAddress::from(addr.ip()), addr.port());
            let port = st.free_port(false)?;
            let local = IpEndpoint::new(local_ip, port);
            let super::Stack { iface, sockets, .. } = &mut *st;
            s.connect(iface.context(), remote, local).map_err(|e| anyhow!("connect: {e}"))?;
            let handle = sockets.add(s);
            st.tcp_ports.insert(port);
            (handle, port)
        };
        inner.poke.notify_one();
        let stream = TcpStream {
            read_stop: Box::pin(inner.closed.clone().cancelled_owned()),
            write_stop: Box::pin(inner.closed.clone().cancelled_owned()),
            inner, handle, port, room: Some(room), peer: addr, finished: false,
        };
        let connected = std::future::poll_fn(|cx| {
            let mut st = stream.inner.stack.lock().map_err(|_| anyhow!("Tunnel stopped"))?;
            let s = st.sockets.get_mut::<Socket>(stream.handle);
            match s.state() {
                State::Established | State::CloseWait => Poll::Ready(anyhow::Ok(())),
                State::Closed | State::TimeWait | State::Closing | State::LastAck => {
                    Poll::Ready(Err(io::Error::new(io::ErrorKind::ConnectionRefused, format!("connection to {} refused or reset", stream.peer)).into()))
                }
                _ => {
                    s.register_send_waker(cx.waker());
                    s.register_recv_waker(cx.waker());
                    Poll::Pending
                }
            }
        });
        tokio::select! {
            biased;
            _ = stream.inner.closed.cancelled() => return Err(anyhow!("Tunnel stopped")),
            result = connected => result?,
        }
        Ok(stream)
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }

    pub(crate) fn stop_token(&self) -> tokio_util::sync::CancellationToken {
        self.inner.closed.clone()
    }

    pub(crate) fn check_stopped(&mut self, cx: &mut Context<'_>, read: bool) -> io::Result<()> {
        let stop = if read { &mut self.read_stop } else { &mut self.write_stop };
        if stop.as_mut().poll(cx).is_ready() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        Ok(())
    }
}

impl AsyncRead for TcpStream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.check_stopped(cx, true)?;
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let mut st = self.inner.stack.lock().map_err(|_| io::ErrorKind::ConnectionAborted)?;
        let s = st.sockets.get_mut::<Socket>(self.handle);
        if s.can_recv() {
            // a window update is only urgent when the window was mostly closed; otherwise the ACKs
            // the stack sends for incoming data carry it, and waking the I/O loop per read is waste
            let urgent = s.recv_queue() * 2 >= s.recv_capacity();
            let n = s
                .recv_slice(buf.initialize_unfilled())
                .map_err(|e| io::Error::new(io::ErrorKind::ConnectionReset, e.to_string()))?;
            buf.advance(n);
            drop(st);
            self.inner.rx.fetch_add(n as u64, Ordering::Relaxed);
            if urgent {
                self.inner.poke.notify_one(); // the window opened: let the stack tell the peer
            }
            return Poll::Ready(Ok(()));
        }
        // it can only be fully closed without our having closed it if it was reset: whatever was
        // coming is cut short, which mustn't look like a normal end
        if s.state() == State::Closed && !self.finished {
            return Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()));
        }
        if !s.may_recv() {
            return Poll::Ready(Ok(())); // FIN received or connection gone: end of stream
        }
        s.register_recv_waker(cx.waker());
        Poll::Pending
    }
}

impl AsyncWrite for TcpStream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        self.check_stopped(cx, false)?;
        if data.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut st = self.inner.stack.lock().map_err(|_| io::ErrorKind::ConnectionAborted)?;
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
    fn poll_shutdown(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.finished = true;
        self.inner.stack.lock().map_err(|_| io::ErrorKind::ConnectionAborted)?.sockets.get_mut::<Socket>(self.handle).close();
        self.inner.poke.notify_one();
        Poll::Ready(Ok(()))
    }
}

impl Drop for TcpStream {
    fn drop(&mut self) {
        if let Ok(mut st) = self.inner.stack.lock() {
            if self.inner.closed.is_cancelled() {
                st.sockets.remove(self.handle);
                st.tcp_ports.remove(&self.port);
            } else {
                st.sockets.get_mut::<Socket>(self.handle).close();
                st.dying.push((self.handle, self.port, Instant::now(), self.room.take().unwrap()));
            }
        }
        self.inner.poke.notify_one();
    }
}
