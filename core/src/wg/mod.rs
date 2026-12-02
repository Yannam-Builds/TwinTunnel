//! A WireGuard tunnel in userspace: boringtun does the crypto, smoltcp is the TCP/IP stack inside
//! the tunnel, and the encrypted UDP socket is pinned to one adapter. No virtual adapter, no
//! routes, no admin rights.

mod device;
pub mod dns;
mod tcp;
mod udp;

pub use tcp::TcpStream;
pub use udp::UdpSocket;

use crate::pin::{self, Pin};
use crate::wgconf::WgConf;
use anyhow::{anyhow, Context, Result};
use boringtun::noise::{Tunn, TunnResult};
use boringtun::x25519::{PublicKey, StaticSecret};
use device::QueueDevice;
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::time::Instant as SmolInstant;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// How long without a handshake before a tunnel counts as down. WireGuard re-handshakes every
/// two minutes while in use, and the keepalive keeps an idle tunnel fresh.
pub const HANDSHAKE_STALE: Duration = Duration::from_secs(180);

pub(crate) struct Stack {
    pub iface: Interface,
    pub sockets: SocketSet<'static>,
    pub dev: QueueDevice,
    /// Closed sockets waiting for their FIN exchange to finish before removal.
    pub dying: Vec<(SocketHandle, Instant)>,
}

pub(crate) struct Inner {
    pub name: String,
    tunn: Mutex<Tunn>,
    udp: Arc<tokio::net::UdpSocket>,
    endpoint: SocketAddr,
    pub stack: Mutex<Stack>,
    pub poke: Notify,
    pub v4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
    pub dns: Vec<IpAddr>,
    closed: AtomicBool,
    next_port: AtomicU16,
    pub rx: AtomicU64,
    pub tx: AtomicU64,
}

impl Inner {
    pub fn ephemeral_port(&self) -> u16 {
        40000 + self.next_port.fetch_add(1, Ordering::Relaxed) % 20000
    }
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
    pub async fn start(name: &str, conf: &WgConf, endpoint: SocketAddr, pin: &Pin) -> Result<Tunnel> {
        let udp = Arc::new(pin::udp(pin)?);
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
                    IpAddr::V6(a) => {
                        v6.get_or_insert(*a);
                        IpCidr::new(IpAddress::Ipv6(*a), 128)
                    }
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
            endpoint,
            stack: Mutex::new(Stack { iface, sockets: SocketSet::new(vec![]), dev, dying: vec![] }),
            poke: Notify::new(),
            v4,
            v6,
            dns: conf.dns.clone(),
            closed: AtomicBool::new(false),
            next_port: AtomicU16::new(rand::random::<u16>()),
            rx: AtomicU64::new(0),
            tx: AtomicU64::new(0),
        });
        tokio::spawn(receive_loop(inner.clone()));
        tokio::spawn(stack_loop(inner.clone()));
        tokio::spawn(timer_loop(inner.clone()));
        // Start the handshake now rather than on the first packet.
        let mut buf = vec![0u8; 256];
        let pkt = match inner.tunn.lock().unwrap().format_handshake_initiation(&mut buf, false) {
            TunnResult::WriteToNetwork(p) => Some(p.to_vec()),
            _ => None,
        };
        if let Some(p) = pkt {
            let _ = inner.udp.send_to(&p, inner.endpoint).await;
        }
        Ok(Tunnel { inner })
    }

    pub fn name(&self) -> &str {
        &self.inner.name
    }

    pub fn endpoint(&self) -> SocketAddr {
        self.inner.endpoint
    }

    pub fn has_v6(&self) -> bool {
        self.inner.v6.is_some()
    }

    pub fn handshake_age(&self) -> Option<Duration> {
        self.inner.tunn.lock().unwrap().time_since_last_handshake()
    }

    pub fn healthy(&self) -> bool {
        matches!(self.handshake_age(), Some(d) if d < HANDSHAKE_STALE)
    }

    /// Waits for the first handshake (useful at start-up and in tests).
    pub async fn wait_ready(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        while !self.healthy() {
            if Instant::now() > deadline {
                return Err(anyhow!("{}: no handshake from {} within {:?}", self.inner.name, self.inner.endpoint, timeout));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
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
        self.inner.closed.store(true, Ordering::Relaxed);
        self.inner.poke.notify_one();
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

/// Resolves a config's "host:port" endpoint through the adapter itself (not the system resolver,
/// which may already sit behind the whole-PC virtual adapter).
pub async fn resolve_endpoint(endpoint: &str, pin: &Pin) -> Result<SocketAddr> {
    if let Ok(sa) = endpoint.parse::<SocketAddr>() {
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

async fn send_out(inner: &Inner, packets: Vec<Vec<u8>>) {
    for p in packets {
        let _ = inner.udp.send_to(&p, inner.endpoint).await;
    }
}

/// Encrypted datagrams in, IP packets out to the stack.
async fn receive_loop(inner: Arc<Inner>) {
    let mut buf = vec![0u8; 65536];
    let mut out = vec![0u8; 65536];
    while !inner.closed.load(Ordering::Relaxed) {
        let n = match tokio::time::timeout(Duration::from_secs(1), inner.udp.recv_from(&mut buf)).await {
            Err(_) => continue, // re-check `closed`
            Ok(Ok((n, from))) if from == inner.endpoint => n,
            Ok(Ok(_)) => continue,
            // Windows reports ICMP "port unreachable" as a reset on the next receive: not fatal.
            Ok(Err(_)) => {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            }
        };
        let mut replies = vec![];
        let mut delivered: Vec<Vec<u8>> = vec![];
        {
            // boringtun's own log lines (handshakes, timeouts) say which tunnel they're about
            let _span = tracing::info_span!("tunnel", name = %inner.name).entered();
            let mut tunn = inner.tunn.lock().unwrap();
            let mut first = true;
            loop {
                let src: &[u8] = if first { &buf[..n] } else { &[] };
                let res = tunn.decapsulate(None, src, &mut out);
                first = false;
                match res {
                    TunnResult::WriteToNetwork(p) => {
                        replies.push(p.to_vec());
                        continue; // queued packets may follow a completed handshake
                    }
                    TunnResult::WriteToTunnelV4(p, _) | TunnResult::WriteToTunnelV6(p, _) => {
                        delivered.push(p.to_vec());
                    }
                    TunnResult::Done | TunnResult::Err(_) => {}
                }
                break;
            }
        }
        // Never hold the crypto lock and the stack lock together (stack_loop takes them in turn).
        if !delivered.is_empty() {
            inner.stack.lock().unwrap().dev.rx.extend(delivered);
            inner.poke.notify_one();
        }
        send_out(&inner, replies).await;
    }
}

/// Runs the TCP/IP stack and encrypts what it wants to send.
async fn stack_loop(inner: Arc<Inner>) {
    let mut cipher = vec![0u8; 65536 + 256];
    while !inner.closed.load(Ordering::Relaxed) {
        let (packets, delay) = {
            let mut st = inner.stack.lock().unwrap();
            let Stack { iface, sockets, dev, dying } = &mut *st;
            let now = smol_now();
            iface.poll(now, dev, sockets);
            let plain: Vec<Vec<u8>> = dev.tx.drain(..).collect();
            dying.retain(|(h, since)| {
                let s = sockets.get_mut::<smoltcp::socket::tcp::Socket>(*h);
                let done = matches!(s.state(), smoltcp::socket::tcp::State::Closed | smoltcp::socket::tcp::State::TimeWait);
                if done || since.elapsed() > Duration::from_secs(30) {
                    s.abort();
                    sockets.remove(*h);
                    false
                } else {
                    true
                }
            });
            let delay = iface.poll_delay(now, sockets).map(|d| Duration::from_micros(d.total_micros()));
            (plain, delay)
        }; // stack lock released before the crypto lock is taken
        let packets: Vec<Vec<u8>> = {
            let mut tunn = inner.tunn.lock().unwrap();
            packets
                .iter()
                .filter_map(|p| match tunn.encapsulate(p, &mut cipher) {
                    TunnResult::WriteToNetwork(c) => Some(c.to_vec()),
                    _ => None,
                })
                .collect()
        };
        let busy = !packets.is_empty();
        send_out(&inner, packets).await;
        if busy {
            continue; // the stack may have more to send right away
        }
        let wait = delay.unwrap_or(Duration::from_millis(200)).min(Duration::from_millis(200));
        tokio::select! {
            _ = inner.poke.notified() => {}
            _ = tokio::time::sleep(wait) => {}
        }
    }
    // Tunnel closing: drop every socket so readers and writers see the end.
    if let Ok(mut st) = inner.stack.lock() {
        for (_, socket) in st.sockets.iter_mut() {
            if let smoltcp::socket::Socket::Tcp(s) = socket {
                s.abort();
            }
        }
    }
}

/// Keepalives, re-handshakes and session expiry.
async fn timer_loop(inner: Arc<Inner>) {
    let mut buf = vec![0u8; 256];
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    while !inner.closed.load(Ordering::Relaxed) {
        tick.tick().await;
        let pkt = match tracing::info_span!("tunnel", name = %inner.name).in_scope(|| inner.tunn.lock().unwrap().update_timers(&mut buf)) {
            TunnResult::WriteToNetwork(p) => Some(p.to_vec()),
            _ => None,
        };
        if let Some(p) = pkt {
            let _ = inner.udp.send_to(&p, inner.endpoint).await;
        }
    }
}
