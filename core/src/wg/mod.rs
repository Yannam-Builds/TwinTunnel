//! A WireGuard tunnel in userspace: boringtun does the crypto, smoltcp is the TCP/IP stack inside
//! the tunnel, and the encrypted UDP socket is pinned to one adapter. No virtual adapter, no
//! routes, no admin rights.

pub(crate) mod device;
pub mod dns;
mod tcp;
mod udp;

pub use tcp::{TcpStream, Window, WINDOW};
pub use udp::UdpSocket;

use crate::pin::{self, Pin};
use crate::quota::{Allowance, UDP_OVERHEAD};
use crate::wgconf::WgConf;
use anyhow::{anyhow, Context, Result};
use boringtun::noise::{Tunn, TunnResult};
use boringtun::noise::errors::WireGuardError;
use boringtun::x25519::{PublicKey, StaticSecret};
use device::QueueDevice;
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::time::Instant as SmolInstant;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

/// How long without a handshake before a tunnel counts as down. WireGuard re-handshakes every
/// two minutes while in use, and the keepalive keeps an idle tunnel fresh.
pub const HANDSHAKE_STALE: Duration = Duration::from_secs(180);
const PORTS: u16 = 20_000;
const DRAIN_ROOM: usize = 65_536 + 32;
const SEND_WAIT: Duration = Duration::from_secs(2);

// Keep socket and relay buffers below 384 MiB across all links and adapters.
static SOCKET_MEMORY: std::sync::LazyLock<Arc<Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(Semaphore::new(352 << 10)));

static APP_MEMORY: std::sync::LazyLock<Arc<Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(Semaphore::new(32 << 10)));

pub(crate) fn buffer_room(bytes: usize) -> Option<OwnedSemaphorePermit> {
    buffer_room_for(bytes, false)
}

pub(crate) fn buffer_room_for(bytes: usize, bulk: bool) -> Option<OwnedSemaphorePermit> {
    socket_room(&SOCKET_MEMORY, &APP_MEMORY, bytes, bulk)
}

fn socket_room(shared: &Arc<Semaphore>, apps: &Arc<Semaphore>, bytes: usize, bulk: bool) -> Option<OwnedSemaphorePermit> {
    let n = u32::try_from(bytes.div_ceil(1024)).ok()?;
    shared.clone().try_acquire_many_owned(n).ok()
        .or_else(|| if bulk { None } else { apps.clone().try_acquire_many_owned(n).ok() })
}

pub(crate) struct Stack {
    pub iface: Interface,
    pub sockets: SocketSet<'static>,
    pub dev: QueueDevice,
    /// Closed sockets waiting for their FIN exchange to finish before removal.
    dying: Vec<(SocketHandle, u16, Instant, OwnedSemaphorePermit)>,
    tcp_ports: HashSet<u16>,
    udp_ports: HashSet<u16>,
    next_port: u16,
}

impl Stack {
    fn free_port(&mut self, udp: bool) -> Result<u16> {
        let used = if udp { &self.udp_ports } else { &self.tcp_ports };
        for _ in 0..PORTS {
            let port = 40_000 + self.next_port;
            self.next_port = (self.next_port + 1) % PORTS;
            if !used.contains(&port) {
                return Ok(port);
            }
        }
        Err(anyhow!("No free tunnel ports"))
    }
}

pub(crate) struct Inner {
    pub name: String,
    tunn: Mutex<Tunn>,
    udp: Arc<tokio::net::UdpSocket>,
    /// Batching for `udp`: what the OS can coalesce per call.
    batch: quinn_udp::UdpSocketState,
    endpoint: SocketAddr,
    endpoint_checked: Mutex<Instant>,
    pub stack: Mutex<Stack>,
    pub poke: Notify,
    pub v4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
    pub dns: Vec<IpAddr>,
    closed: CancellationToken,
    pub rx: AtomicU64,
    pub tx: AtomicU64,
    /// Encrypted datagram bytes received / sent, as the network sees them (plus IP/UDP headers).
    pub wire_rx: AtomicU64,
    pub wire_tx: AtomicU64,
    /// The uplink's data allowance: every datagram is charged to it, and nothing is sent once it's
    /// used up (no data, keepalives or handshakes).
    allowance: Option<Arc<crate::quota::Allowance>>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TunnelDiag {
    pub sockets: usize,
    pub syn: usize,
    pub established: usize,
    pub closing: usize,
    pub closed: usize,
    pub udp: usize,
    pub dying: usize,
    pub dev_rx: usize,
    pub dev_tx: usize,
    pub free: usize,
    pub spent: usize,
    pub queued_rx: usize,
    pub queued_tx: usize,
    pub buffers: u64,
}

#[derive(Clone)]
pub struct Tunnel {
    pub(crate) inner: Arc<Inner>,
}

fn smol_now() -> SmolInstant {
    SmolInstant::now()
}

impl Tunnel {
    /// Starts a tunnel whose encrypted packets can only leave through `pin`.
    /// `endpoint` must already be resolved (see resolve_endpoint).
    pub async fn start(name: &str, conf: &WgConf, endpoint: SocketAddr, pin: &Pin, allowance: Option<Arc<crate::quota::Allowance>>) -> Result<Tunnel> {
        anyhow::ensure!(endpoint.is_ipv4(), "WireGuard needs an IPv4 server address");
        let udp = Arc::new(pin::udp(pin)?);
        let batch = quinn_udp::UdpSocketState::new((&*udp).into())?;
        // quinn-udp sets "don't fragment" (QUIC probes the path MTU itself). WireGuard doesn't,
        // and a full-size packet must still get through a link with a smaller MTU: undo it.
        pin::allow_fragments(&udp);
        let secret = StaticSecret::from(conf.private_key);
        let peer = PublicKey::from(conf.peer_public);
        let index = rand::random::<u32>() >> 8;
        let tunn = Tunn::new(secret, peer, conf.preshared, Some(conf.keepalive), index, None);

        let mut dev = QueueDevice::new(conf.mtu);
        let mut iface = Interface::new(Config::new(HardwareAddress::Ip), &mut dev, smol_now());
        let (mut v4, mut v6) = (None, None);
        iface.update_ip_addrs(|addrs| {
            for ip in &conf.addresses {
                let cidr = match ip {
                    IpAddr::V4(a) => {
                        v4.get_or_insert(*a);
                        IpCidr::new(IpAddress::Ipv4(*a), 32)
                    }
                    IpAddr::V6(a) if conf.allow_ipv6 => {
                        v6.get_or_insert(*a);
                        IpCidr::new(IpAddress::Ipv6(*a), 128)
                    }
                    IpAddr::V6(_) => continue,
                };
                let _ = addrs.push(cidr);
            }
        });
        // With an IP-level device the gateway is never looked up; it only has to exist.
        if v4.is_some() {
            iface.routes_mut().add_default_ipv4_route(Ipv4Addr::new(10, 255, 255, 254)).ok();
        }
        if v6.is_some() {
            iface.routes_mut().add_default_ipv6_route(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1)).ok();
        }

        let inner = Arc::new(Inner {
            name: name.to_string(),
            tunn: Mutex::new(tunn),
            udp,
            batch,
            endpoint,
            endpoint_checked: Mutex::new(Instant::now()),
            stack: Mutex::new(Stack {
                iface, sockets: SocketSet::new(vec![]), dev, dying: vec![],
                tcp_ports: HashSet::new(), udp_ports: HashSet::new(), next_port: rand::random::<u16>() % PORTS,
            }),
            poke: Notify::new(),
            v4,
            v6,
            dns: conf.dns.clone(),
            closed: CancellationToken::new(),
            rx: AtomicU64::new(0),
            tx: AtomicU64::new(0),
            wire_rx: AtomicU64::new(0),
            wire_tx: AtomicU64::new(0),
            allowance,
        });
        let i = inner.clone();
        tokio::spawn(async move {
            use futures_util::FutureExt;
            if std::panic::AssertUnwindSafe(async {
                tokio::select! {
                    biased;
                    _ = i.closed.cancelled() => {},
                    _ = io_loop(i.clone()) => {},
                    _ = timer_loop(i.clone()) => {},
                }
            }).catch_unwind().await.is_err() {
                tracing::error!("Tunnel packet processing stopped unexpectedly");
            }
            i.closed.cancel();
            if let Ok(mut st) = i.stack.lock() {
                for (_, socket) in st.sockets.iter_mut() {
                    if let smoltcp::socket::Socket::Tcp(s) = socket {
                        s.abort();
                    }
                }
                let Stack { sockets, tcp_ports, dying, .. } = &mut *st;
                for (h, port, _, _) in dying.drain(..) {
                    sockets.remove(h);
                    tcp_ports.remove(&port);
                }
            }
        });
        Ok(Tunnel { inner })
    }

    /// Socket and queue counts for the diagnostics log.
    pub fn diag(&self) -> TunnelDiag {
        use smoltcp::socket::tcp::State;
        let Ok(st) = self.inner.stack.lock() else { return TunnelDiag::default() };
        let mut d = TunnelDiag { dying: st.dying.len(), dev_rx: st.dev.rx.len(), dev_tx: st.dev.tx.len(), free: st.dev.free.len(), spent: st.dev.spent.len(), ..Default::default() };
        for (_, s) in st.sockets.iter() {
            d.sockets += 1;
            match s {
                smoltcp::socket::Socket::Tcp(s) => {
                    match s.state() {
                        State::SynSent | State::SynReceived | State::Listen => d.syn += 1,
                        State::Established => d.established += 1,
                        State::Closed | State::TimeWait => d.closed += 1,
                        _ => d.closing += 1,
                    }
                    d.queued_rx += s.recv_queue();
                    d.queued_tx += s.send_queue();
                    d.buffers += (s.recv_capacity() + s.send_capacity()) as u64;
                }
                smoltcp::socket::Socket::Udp(s) => {
                    d.udp += 1;
                    d.buffers += (s.payload_recv_capacity() + s.payload_send_capacity()) as u64;
                }
                #[allow(unreachable_patterns)]
                _ => {}
            }
        }
        d
    }

    pub fn name(&self) -> &str {
        &self.inner.name
    }

    pub fn endpoint(&self) -> SocketAddr {
        self.inner.endpoint
    }

    pub(crate) fn endpoint_retry_due(&self) -> bool {
        let mut checked = self.inner.endpoint_checked.lock().unwrap();
        if checked.elapsed() < Duration::from_secs(60) {
            return false;
        }
        *checked = Instant::now();
        true
    }

    pub fn has_v6(&self) -> bool {
        self.inner.v6.is_some()
    }

    pub fn handshake_age(&self) -> Option<Duration> {
        if self.is_closed() {
            return None;
        }
        self.inner.tunn.lock().ok()?.time_since_last_handshake()
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.inner.closed.is_cancelled()
    }

    pub fn healthy(&self) -> bool {
        matches!(self.handshake_age(), Some(d) if d < HANDSHAKE_STALE)
    }

    /// Waits for the first handshake (useful at start-up and in tests).
    pub async fn wait_ready(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        while !self.healthy() {
            if self.is_closed() {
                return Err(anyhow!("Tunnel stopped"));
            }
            if Instant::now() > deadline {
                return Err(anyhow!("{}: no handshake from {} within {:?}", self.inner.name, self.inner.endpoint, timeout));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }

    /// Encrypted bytes received + sent on the network, headers included.
    pub fn wire_bytes(&self) -> u64 {
        self.inner.wire_rx.load(Ordering::Relaxed) + self.inner.wire_tx.load(Ordering::Relaxed)
    }

    /// Payload bytes received / sent through this tunnel.
    pub fn counters(&self) -> (u64, u64) {
        (self.inner.rx.load(Ordering::Relaxed), self.inner.tx.load(Ordering::Relaxed))
    }

    pub async fn connect(&self, addr: SocketAddr) -> Result<TcpStream> {
        TcpStream::connect(self.inner.clone(), addr).await
    }

    pub fn udp(&self, v6: bool) -> Result<UdpSocket> {
        UdpSocket::bind(self.inner.clone(), v6)
    }

    /// Looks a name up through the tunnel's own DNS servers.
    pub async fn resolve(&self, host: &str, want_v6: bool) -> Result<IpAddr> {
        if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
            return Ok(ip);
        }
        dns::resolve(self, host, want_v6).await
    }

    pub fn shutdown(&self) {
        self.inner.closed.cancel();
    }
}

/// Resolves a config's "host:port" endpoint through the adapter itself (not the system resolver,
/// which may already sit behind the whole-PC virtual adapter).
pub async fn resolve_endpoint(endpoint: &str, pin: &Pin) -> Result<SocketAddr> {
    if let Ok(sa) = endpoint.parse::<SocketAddr>() {
        anyhow::ensure!(sa.is_ipv4(), "WireGuard needs an IPv4 server address");
        return Ok(sa);
    }
    let (host, port) = endpoint.rsplit_once(':').context("Endpoint needs host:port")?;
    let port: u16 = port.parse().context("bad Endpoint port")?;
    match dns::resolve_direct(host, pin).await {
        Ok(ip) => Ok(SocketAddr::new(IpAddr::V4(ip), port)),
        Err(_) => {
            let mut addrs = tokio::net::lookup_host((host, port)).await?;
            addrs.find(|a| a.is_ipv4()).context("VPN server has no IPv4 address")
        }
    }
}

/// Every encrypted datagram leaves through here, so it's counted once.
async fn send_one(inner: &Inner, p: &[u8]) {
    let n = p.len() as u64 + UDP_OVERHEAD;
    let deadline = tokio::time::Instant::now() + SEND_WAIT;
    while !inner.closed.is_cancelled() && matches!(tokio::time::timeout_at(deadline, inner.udp.writable()).await, Ok(Ok(()))) {
        let sent = Allowance::account(inner.allowance.as_deref(), n, || {
            let sent = inner.udp.try_send_to(p, inner.endpoint);
            let bytes = if sent.is_ok() { n } else { 0 };
            (sent, bytes)
        });
        match sent {
            Some(Ok(_)) => {
                inner.wire_tx.fetch_add(n, Ordering::Relaxed);
                return;
            }
            Some(Err(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {},
            _ => return,
        }
    }
}

async fn send_out(inner: &Inner, packets: Vec<Vec<u8>>) {
    for p in packets {
        send_one(inner, &p).await;
    }
}

/// Encrypted datagrams waiting to go out, packed so runs of equal size leave in one system call
/// (UDP segmentation offload) where the OS supports it.
struct Outbox {
    buf: Vec<u8>,
    /// (start, len) of each datagram in `buf`
    parts: Vec<(usize, usize)>,
}

impl Outbox {
    fn new() -> Outbox {
        Outbox { buf: Vec::with_capacity(64 << 10), parts: Vec::new() }
    }

    /// Room for one more datagram; returns the slice to encrypt into.
    fn slot(&mut self, room: usize) -> &mut [u8] {
        let at = self.buf.len();
        self.buf.resize(at + room, 0);
        &mut self.buf[at..]
    }

    fn commit(&mut self, len: usize, room: usize) {
        let at = self.buf.len() - room;
        self.buf.truncate(at + len);
        self.parts.push((at, len));
    }

    fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    async fn flush(&mut self, inner: &Inner) {
        let max = inner.batch.max_gso_segments().max(1);
        let deadline = tokio::time::Instant::now() + SEND_WAIT;
        let mut i = 0;
        while i < self.parts.len() {
            // a run: every datagram but the last exactly `size`, at most `max`, under 64 KiB
            let (start, size) = self.parts[i];
            let mut j = i + 1;
            let mut end = start + size;
            while j < self.parts.len() && j - i < max && end + self.parts[j].1 <= 65000 {
                let (s, l) = self.parts[j];
                if s != end || l > size {
                    break;
                }
                end = s + l;
                j += 1;
                if l < size {
                    break; // a shorter one can only end a run
                }
            }
            let count = (j - i) as u64;
            if inner.closed.is_cancelled() || inner.allowance.as_ref().is_some_and(|a| !a.allowed()) {
                break;
            }
            let t = quinn_udp::Transmit {
                destination: inner.endpoint,
                ecn: None,
                contents: &self.buf[start..end],
                segment_size: (count > 1).then_some(size),
                src_ip: None,
            };
            let n = (end - start) as u64 + count * UDP_OVERHEAD;
            let mut blocked = false;
            let sent = loop {
                let result = inner.udp.try_io(tokio::io::Interest::WRITABLE, || {
                    let r = Allowance::account(inner.allowance.as_deref(), n, || {
                        let r = inner.batch.try_send((&*inner.udp).into(), &t);
                        let bytes = if r.is_ok() { n } else { 0 };
                        (r, bytes)
                    });
                    blocked = r.is_none();
                    r.unwrap_or_else(|| Err(std::io::ErrorKind::ConnectionAborted.into()))
                });
                match result {
                    Ok(()) => break true,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if !matches!(tokio::time::timeout_at(deadline, inner.udp.writable()).await, Ok(Ok(()))) {
                            break false;
                        }
                    }
                    Err(_) => break false,
                }
            };
            if blocked {
                break;
            }
            if sent {
                inner.wire_tx.fetch_add(n, Ordering::Relaxed);
            }
            i = j;
        }
        self.buf.clear();
        self.parts.clear();
    }
}

/// Everything a tunnel does with packets, in one task: read every datagram waiting (many per
/// system call), decrypt, run the TCP/IP stack, encrypt what it wants to send and send it in
/// batches. One task means no hand-offs between threads for each packet.
async fn io_loop(inner: Arc<Inner>) {
    let gro = inner.batch.gro_segments();
    // with receive coalescing each buffer holds many datagrams; without it, one each
    let (count, size) = if cfg!(windows) || gro > 1 { (if cfg!(windows) { 1 } else { 4 }, 65536) } else { (quinn_udp::BATCH_SIZE.min(32), 2048) };
    let mut bufs: Vec<Vec<u8>> = (0..count).map(|_| vec![0u8; size]).collect();
    let mut meta = vec![quinn_udp::RecvMeta::default(); count];
    let mut spare: Vec<Vec<u8>> = Vec::new();
    let mut delivered: Vec<Vec<u8>> = Vec::new();
    let mut replies: Vec<Vec<u8>> = Vec::new();
    let mut drain = Vec::new();
    let mut plain: std::collections::VecDeque<Vec<u8>> = std::collections::VecDeque::new();
    let mut outbox = Outbox::new();
    let span = tracing::info_span!("tunnel", name = %inner.name);
    tracing::debug!(gro, gso = inner.batch.max_gso_segments(), "tunnel {} batching", inner.name);
    let dbg = std::env::var("TT_BATCH_DEBUG").is_ok();
    let (mut calls, mut dgrams, mut last_dbg) = (0u64, 0u64, Instant::now());
    if dbg {
        eprintln!("[batch] {} gro={gro} gso={}", inner.name, inner.batch.max_gso_segments());
    }
    // Bound headers even if each coalesced segment contains just one byte.
    let max = (count * size) as u64 * (1 + UDP_OVERHEAD) + count as u64 * (65_536 + UDP_OVERHEAD);
    'packets: loop {
        // 1. every datagram that's waiting (bounded, so one busy tunnel can't hog a thread)
        let mut received = 0usize;
        for _ in 0..16 {
            let mut blocked = false;
            let got = {
                let mut slices: Vec<std::io::IoSliceMut> = bufs.iter_mut().map(|b| std::io::IoSliceMut::new(b)).collect();
                inner.udp.try_io(tokio::io::Interest::READABLE, || {
                    let r = Allowance::account(inner.allowance.as_deref(), max, || {
                        let r = inner.batch.recv((&*inner.udp).into(), &mut slices, &mut meta);
                        let bytes = r.as_ref().map_or(0, |n| meta.iter().take(*n).filter(|m| m.addr == inner.endpoint)
                            .map(|m| m.len as u64 + m.len.min(size).div_ceil(m.stride.max(1)).max(1) as u64 * UDP_OVERHEAD).sum());
                        (r.map(|n| (n, bytes)), bytes)
                    });
                    blocked = r.is_none();
                    r.unwrap_or_else(|| Err(std::io::ErrorKind::ConnectionAborted.into()))
                })
            };
            if blocked {
                let Some(a) = inner.allowance.as_ref() else { return };
                if !a.allowed() {
                    return;
                }
                a.wait_for_margin(max).await;
                continue 'packets;
            }
            let (n, wire) = match got {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                // Windows reports ICMP "port unreachable" as a reset on the next receive: not fatal
                Err(_) => break,
            };
            received += n;
            inner.wire_rx.fetch_add(wire, Ordering::Relaxed);
            if dbg {
                calls += 1;
                dgrams += meta.iter().take(n).map(|m| (m.len / m.stride.max(1)) as u64 + u64::from(m.len % m.stride.max(1) != 0)).sum::<u64>();
                if last_dbg.elapsed() > Duration::from_secs(3) {
                    eprintln!("[batch] {} {:.1} datagrams per receive call", inner.name, dgrams as f64 / calls as f64);
                    (calls, dgrams, last_dbg) = (0, 0, Instant::now());
                }
            }
            let _g = span.enter();
            let mut tunn = inner.tunn.lock().unwrap();
            for (m, b) in meta.iter().zip(&bufs).take(n) {
                if m.addr != inner.endpoint || m.len > b.len() {
                    continue;
                }
                let stride = m.stride.max(1);
                for seg in b[..m.len].chunks(stride) {
                    let mut out = spare.pop().unwrap_or_default();
                    out.clear();
                    out.resize(seg.len().max(256), 0);
                    match tunn.decapsulate(None, seg, &mut out) {
                        TunnResult::WriteToNetwork(p) => {
                            replies.push(p.to_vec());
                            drain_queue(&mut tunn, &mut drain, &mut replies);
                        }
                        TunnResult::WriteToTunnelV4(p, _) | TunnResult::WriteToTunnelV6(p, _) => {
                            let len = p.len();
                            out.truncate(len);
                            delivered.push(std::mem::take(&mut out));
                        }
                        TunnResult::Done | TunnResult::Err(_) => {}
                    }
                    if out.capacity() > 0 {
                        spare.push(out);
                    }
                }
            }
            drop(tunn);
            if n < count {
                break;
            }
        }
        if !replies.is_empty() {
            let _ = tokio::time::timeout(SEND_WAIT, send_out(&inner, std::mem::take(&mut replies))).await;
        }

        // 2. the TCP/IP stack: take in what arrived, let it run, collect what it sends
        let delay = {
            let mut st = inner.stack.lock().unwrap();
            let Stack { iface, sockets, dev, dying, tcp_ports, .. } = &mut *st;
            dev.rx.extend(delivered.drain(..));
            dev.recycle();
            for b in spare.drain(spare.len().saturating_sub(64)..) {
                dev.give(b);
            }
            for b in plain.drain(..) {
                dev.give(b);
            }
            let now = smol_now();
            iface.poll(now, dev, sockets);
            std::mem::swap(&mut plain, &mut dev.tx);
            // keep some spares on this side for the next decrypts
            while spare.len() < 32 {
                match dev.free.pop() {
                    Some(b) => spare.push(b),
                    None => break,
                }
            }
            dying.retain(|(h, port, since, _)| {
                let s = sockets.get_mut::<smoltcp::socket::tcp::Socket>(*h);
                let done = matches!(s.state(), smoltcp::socket::tcp::State::Closed | smoltcp::socket::tcp::State::TimeWait);
                if done || since.elapsed() > Duration::from_secs(30) {
                    s.abort();
                    sockets.remove(*h);
                    tcp_ports.remove(port);
                    false
                } else {
                    true
                }
            });
            iface.poll_delay(now, sockets).map(|d| Duration::from_micros(d.total_micros()))
        }; // stack lock released before the crypto lock is taken

        // 3. encrypt and send
        let sending = !plain.is_empty();
        if sending {
            {
                let mut tunn = inner.tunn.lock().unwrap();
                for p in &plain {
                    let room = (p.len() + 32).max(148);
                    let slot = outbox.slot(room);
                    match tunn.encapsulate(p, slot) {
                        TunnResult::WriteToNetwork(c) => {
                            let len = c.len();
                            outbox.commit(len, room);
                        }
                        TunnResult::Err(e) => {
                            tracing::debug!("Couldn't send a WireGuard packet: {e:?}");
                            outbox.commit(0, room);
                        }
                        _ => outbox.commit(0, room),
                    }
                }
                outbox.parts.retain(|(_, l)| *l > 0);
            }
            if !outbox.is_empty() {
                outbox.flush(&inner).await;
            }
        }

        if received > 0 || sending {
            // more may be waiting already; let other tasks run between rounds
            tokio::task::yield_now().await;
            continue;
        }
        let wait = delay.unwrap_or(Duration::from_millis(200)).min(Duration::from_millis(200));
        tokio::select! {
            r = inner.udp.readable() => {
                if r.is_err() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
            _ = inner.poke.notified() => {}
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

fn drain_queue(tunn: &mut Tunn, out: &mut Vec<u8>, replies: &mut Vec<Vec<u8>>) {
    out.resize(DRAIN_ROOM, 0);
    while let TunnResult::WriteToNetwork(packet) = tunn.decapsulate(None, &[], out) {
        replies.push(packet.to_vec());
    }
}

/// Keepalives, re-handshakes and session expiry.
async fn timer_loop(inner: Arc<Inner>) {
    let mut buf = vec![0u8; 256];
    // Send the first handshake even if nothing is using the tunnel yet.
    let first = match inner.tunn.lock().unwrap().format_handshake_initiation(&mut buf, false) {
        TunnResult::WriteToNetwork(p) => Some(p.to_vec()),
        _ => None,
    };
    if let Some(p) = first {
        send_one(&inner, &p).await;
    }
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut expired_at = None;
    loop {
        tick.tick().await;
        let pkt = {
            let mut tunn = inner.tunn.lock().unwrap();
            match tunn.update_timers(&mut buf) {
                TunnResult::Err(WireGuardError::ConnectionExpired) => {
                    if !restart_due(&mut expired_at, tokio::time::Instant::now()) {
                        continue;
                    }
                    match tunn.format_handshake_initiation(&mut buf, true) {
                        TunnResult::WriteToNetwork(p) => Some(p.to_vec()),
                        _ => None,
                    }
                }
                TunnResult::WriteToNetwork(p) => {
                    expired_at = None;
                    Some(p.to_vec())
                }
                _ => {
                    expired_at = None;
                    None
                }
            }
        };
        if let Some(p) = pkt {
            send_one(&inner, &p).await;
        }
    }
}

fn restart_due(expired_at: &mut Option<tokio::time::Instant>, now: tokio::time::Instant) -> bool {
    if now - *expired_at.get_or_insert(now) < Duration::from_secs(5) {
        return false;
    }
    *expired_at = None;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Tunn, Tunn) {
        let a = StaticSecret::from([7; 32]);
        let b = StaticSecret::from([9; 32]);
        let (a_pub, b_pub) = (PublicKey::from(&a), PublicKey::from(&b));
        (Tunn::new(a, b_pub, None, None, 1, None), Tunn::new(b, a_pub, None, None, 2, None))
    }

    fn test_stack() -> Stack {
        let mut dev = QueueDevice::new(1500);
        let iface = Interface::new(Config::new(HardwareAddress::Ip), &mut dev, smol_now());
        Stack { iface, dev, sockets: SocketSet::new(vec![]), dying: vec![], tcp_ports: HashSet::new(), udp_ports: HashSet::new(), next_port: 0 }
    }

    #[test]
    fn drains_a_full_packet_after_a_handshake_reply() {
        let (mut client, mut server) = pair();
        let mut client_out = vec![0u8; 256];
        let mut server_out = vec![0u8; DRAIN_ROOM];
        let mut pending = vec![0x45; 1200];
        pending[2..4].copy_from_slice(&1200u16.to_be_bytes());
        let TunnResult::WriteToNetwork(init) = client.encapsulate(&pending, &mut client_out) else { panic!("no handshake") };
        let TunnResult::WriteToNetwork(response) = server.decapsulate(None, init, &mut server_out) else { panic!("no reply") };
        let TunnResult::WriteToNetwork(keepalive) = client.decapsulate(None, response, &mut client_out) else { panic!("no keepalive") };
        assert!(matches!(server.decapsulate(None, keepalive, &mut server_out), TunnResult::Done));
        let mut replies = Vec::new();
        drain_queue(&mut client, &mut client_out, &mut replies);
        assert_eq!(replies.len(), 1);
        let TunnResult::WriteToTunnelV4(packet, _) = server.decapsulate(None, &replies[0], &mut server_out) else { panic!("no queued packet") };
        assert_eq!(&*packet, pending.as_slice());
    }

    #[test]
    fn small_packet_has_room_to_start_a_handshake() {
        let (mut client, _) = pair();
        let packet = [0u8; 40];
        let mut out = vec![0; (packet.len() + 32).max(148)];
        assert!(matches!(client.encapsulate(&packet, &mut out), TunnResult::WriteToNetwork(p) if p.len() == 148));
    }

    #[test]
    fn handshake_restart_waits_between_attempts() {
        let start = tokio::time::Instant::now();
        let mut expired = None;
        assert!(!restart_due(&mut expired, start));
        assert!(!restart_due(&mut expired, start + Duration::from_secs(4)));
        assert!(restart_due(&mut expired, start + Duration::from_secs(5)));
        assert!(!restart_due(&mut expired, start + Duration::from_secs(5)));
    }

    #[test]
    fn socket_buffers_must_fit_the_shared_budget() {
        let shared = Arc::new(Semaphore::new(1024));
        let apps = Arc::new(Semaphore::new(256));
        let _peers: Vec<_> = (0..2).map(|_| socket_room(&shared, &apps, 512 << 10, true).unwrap()).collect();
        assert!(socket_room(&shared, &apps, 64 << 10, true).is_none());
        let _dns = socket_room(&shared, &apps, 64 << 10, false).unwrap();
        assert!(socket_room(&shared, &apps, 192 << 10, false).is_some());
    }

    #[test]
    fn tunnel_ports_skip_occupied_ports_and_fail_when_full() {
        let mut s = test_stack();
        s.tcp_ports.extend(40_000..60_000);
        assert!(s.free_port(false).is_err());
        assert_eq!(s.free_port(true).unwrap(), 40_000);
        s.tcp_ports.remove(&59_999);
        assert_eq!(s.free_port(false).unwrap(), 59_999);
        assert_eq!(s.free_port(true).unwrap(), 40_000);
    }

    #[tokio::test]
    async fn stopped_tunnel_wakes_a_udp_reader() {
        let udp = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let t = Tunnel { inner: Arc::new(Inner {
            name: "test".into(), tunn: Mutex::new(pair().0),
            batch: quinn_udp::UdpSocketState::new((&*udp).into()).unwrap(),
            endpoint_checked: Mutex::new(Instant::now()), endpoint: udp.local_addr().unwrap(), udp,
            stack: Mutex::new(test_stack()), poke: Notify::new(),
            v4: Some(Ipv4Addr::LOCALHOST), v6: None, dns: vec![],
            closed: CancellationToken::new(), rx: AtomicU64::new(0), tx: AtomicU64::new(0),
            wire_rx: AtomicU64::new(0), wire_tx: AtomicU64::new(0), allowance: None,
        }) };
        let socket = t.udp(false).unwrap();
        let mut buf = [0; 1];
        let read = socket.recv_from(&mut buf);
        tokio::pin!(read);
        assert!(futures_util::poll!(&mut read).is_pending());
        t.shutdown();
        assert!(tokio::time::timeout(Duration::from_secs(1), read).await.unwrap().is_err());
        assert!(socket.send_to(&[1], "127.0.0.1:9".parse().unwrap()).await.is_err());
    }
}
