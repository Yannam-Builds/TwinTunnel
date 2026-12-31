//! A link is one network the app can send traffic over: an adapter used directly, or an adapter
//! with its own WireGuard tunnel. Everything that leaves the app goes through exactly one link.

use crate::adapters::Adapter;
use crate::pin;
use crate::quota::Allowance;
use crate::wg::{self, Tunnel};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin as StdPin;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

/// How long a network that dropped has to stay up before automatic traffic returns to it.
pub const SETTLE: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LinkConfig {
    pub id: String,
    pub name: String,
    /// The adapter's Windows name ("Ethernet 3").
    pub adapter: String,
    /// File name of the WireGuard config in the tunnels folder; None = direct, no VPN.
    pub vpn: Option<String>,
    pub weight: f64,
    pub color: String,
    pub enabled: bool,
    /// The uplink (adapter identity) this network was last seen on: its data budget.
    #[serde(default)]
    pub uplink: Option<String>,
    /// Balanced (the default) or used only when no balanced network can carry traffic.
    #[serde(default)]
    pub priority: Priority,
    /// Speed limits in megabits per second (None = no limit).
    #[serde(default)]
    pub down_mbps: Option<f64>,
    #[serde(default)]
    pub up_mbps: Option<f64>,
    /// A phone hotspot or other battery/data-sensitive uplink: health checks back off while idle.
    #[serde(default)]
    pub hotspot: bool,
    /// Optional TCP health check endpoint. Numeric IPv4 avoids a system DNS lookup on direct links.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_target: Option<std::net::SocketAddrV4>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    #[default]
    Balanced,
    Backup,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum LinkState {
    /// Switched off by the user.
    Paused,
    /// The adapter isn't connected (cable out, tethering off).
    NoAdapter,
    /// The tunnel is starting or waiting for its first handshake.
    Connecting,
    Up,
    /// Connected, but nothing answers through it.
    NoInternet,
    /// Its uplink reached its data limit (or its usage records are unreadable) this cycle.
    Capped,
    Error(String),
}

pub struct Link {
    pub cfg: RwLock<LinkConfig>,
    pub adapter: RwLock<Option<Adapter>>,
    pub tunnel: RwLock<Option<Tunnel>>,
    pub provider: RwLock<String>,
    pub state: RwLock<LinkState>,
    route_revision: AtomicU64,
    pub active: AtomicI64,
    pub total: AtomicU64,
    pub failures: AtomicU64,
    pub rx: AtomicU64,
    pub tx: AtomicU64,
    pub rx_rate: AtomicU64,
    pub tx_rate: AtomicU64,
    pub probed_at: RwLock<Option<Instant>>,
    pub(crate) checking: AtomicBool,
    /// Traffic observed by the health checker.
    pub probed_rx: AtomicU64,
    pub probed_tx: AtomicU64,
    pub direct: RwLock<CancellationToken>,
    named_direct: RwLock<CancellationToken>,
    /// The data allowance of the uplink it's on (known once its adapter has been seen).
    pub allowance: RwLock<Option<Arc<Allowance>>>,
    /// When it last became Up, and when it last stopped being Up (for backup hysteresis).
    pub up_since: RwLock<Option<Instant>>,
    pub down_at: RwLock<Option<Instant>>,
    /// Speed limits shared by every connection on this network.
    pub shaper: crate::rate_limit::Shaper,
    /// A call or game seems to be running over this network (see realtime.rs).
    pub realtime: std::sync::atomic::AtomicBool,
    /// Health checks in a row that found a hotspot idle (each one doubles the wait).
    pub pause_until: RwLock<Option<Instant>>,
    pub idle_checks: std::sync::atomic::AtomicU32,
}

impl Link {
    pub fn new(cfg: LinkConfig) -> Arc<Link> {
        let provider = if cfg.vpn.is_some() { "VPN" } else { "Direct (no VPN)" };
        let shaper = crate::rate_limit::Shaper::default();
        shaper.set_mbps(cfg.down_mbps, cfg.up_mbps);
        Arc::new(Link {
            state: RwLock::new(if cfg.enabled { LinkState::NoAdapter } else { LinkState::Paused }),
            cfg: RwLock::new(cfg),
            adapter: RwLock::new(None),
            tunnel: RwLock::new(None),
            provider: RwLock::new(provider.into()),
            route_revision: AtomicU64::new(0),
            active: AtomicI64::new(0),
            total: AtomicU64::new(0),
            failures: AtomicU64::new(0),
            rx: AtomicU64::new(0),
            tx: AtomicU64::new(0),
            rx_rate: AtomicU64::new(0),
            tx_rate: AtomicU64::new(0),
            probed_at: RwLock::new(None),
            checking: AtomicBool::new(false),
            probed_rx: AtomicU64::new(0),
            probed_tx: AtomicU64::new(0),
            direct: RwLock::new(CancellationToken::new()),
            named_direct: RwLock::new(CancellationToken::new()),
            allowance: RwLock::new(None),
            up_since: RwLock::new(None),
            down_at: RwLock::new(None),
            shaper,
            realtime: std::sync::atomic::AtomicBool::new(false),
            pause_until: Default::default(),
            idle_checks: std::sync::atomic::AtomicU32::new(0),
        })
    }

    pub fn id(&self) -> String {
        self.cfg.read().unwrap().id.clone()
    }
    pub fn name(&self) -> String {
        self.cfg.read().unwrap().name.clone()
    }
    pub fn is_vpn(&self) -> bool {
        self.cfg.read().unwrap().vpn.is_some()
    }

    pub fn set_direct_allowed(&self, allowed: bool) {
        let mut token = self.direct.write().unwrap();
        if !allowed && !token.is_cancelled() {
            token.cancel();
            self.note_route_change();
        } else if allowed && token.is_cancelled() {
            // Only new connections may use the link again.
            *token = CancellationToken::new();
            self.note_route_change();
        }
    }

    pub(crate) fn set_named_direct(&self, allowed: bool) {
        let mut token = self.named_direct.write().unwrap();
        if !allowed {
            token.cancel();
        } else if token.is_cancelled() {
            *token = CancellationToken::new();
        }
    }

    pub(crate) fn stop_transports(&self) {
        self.set_direct_allowed(false);
        self.set_named_direct(false);
        if let Some(t) = self.tunnel.write().unwrap().take() {
            t.shutdown();
        }
        self.note_route_change();
    }
    pub fn weight(&self) -> f64 {
        self.cfg.read().unwrap().weight.max(0.1)
    }
    pub fn enabled(&self) -> bool {
        self.cfg.read().unwrap().enabled && !self.temporarily_paused()
    }

    pub fn temporarily_paused(&self) -> bool {
        self.pause_until.read().unwrap().is_some_and(|until| until > Instant::now())
    }
    pub fn state(&self) -> LinkState {
        self.state.read().unwrap().clone()
    }
    pub fn set_state(&self, s: LinkState) {
        let mut st = self.state.write().unwrap();
        if *st == s {
            return;
        }
        if s == LinkState::Up {
            *self.up_since.write().unwrap() = Some(Instant::now());
        } else if *st == LinkState::Up {
            *self.down_at.write().unwrap() = Some(Instant::now());
        }
        *st = s;
        self.note_route_change();
    }

    pub(crate) fn route_revision(&self) -> u64 {
        self.route_revision.load(Ordering::Acquire)
    }

    pub(crate) fn note_route_change(&self) {
        self.route_revision.fetch_add(1, Ordering::AcqRel);
    }

    pub fn priority(&self) -> Priority {
        self.cfg.read().unwrap().priority
    }

    pub fn allowance(&self) -> Option<Arc<Allowance>> {
        self.allowance.read().unwrap().clone()
    }

    /// Its uplink may not send anything more this cycle.
    pub fn capped(&self) -> bool {
        self.allowance().is_some_and(|a| !a.allowed())
    }

    /// Up, and not just back from a drop: a network that went down recently has to stay up for a
    /// while before automatic traffic returns to it from a backup.
    pub fn settled(&self) -> bool {
        self.state() == LinkState::Up
            && (self.down_at.read().unwrap().is_none() || self.up_since.read().unwrap().is_some_and(|t| t.elapsed() >= SETTLE))
    }

    /// Bytes this link's tunnel moved on the network (0 for direct links).
    pub fn wire_bytes(&self) -> u64 {
        self.tunnel.read().unwrap().as_ref().map(|t| t.wire_bytes()).unwrap_or(0)
    }

    /// Opens a TCP connection to host:port over this link. A VPN link only ever dials through
    /// its tunnel; if the tunnel is gone the dial fails, it never falls back to the adapter.
    pub async fn dial(&self, host: &str, port: u16) -> Result<Conn> {
        self.dial_as(host, port, false).await
    }

    /// The setting that keeps networks without a VPN unused, or a stand-in that allows it: for a
    /// program whose rule names this network (whoever opened the connection watches the rule).
    fn permit(&self, named: bool) -> CancellationToken {
        if named { self.named_direct.read().unwrap().clone() } else { self.direct.read().unwrap().clone() }
    }

    pub(crate) async fn dial_as(&self, host: &str, port: u16, named: bool) -> Result<Conn> {
        if !self.enabled() || self.capped() {
            bail!("{} can't carry traffic right now", self.name());
        }
        if self.is_vpn() {
            let t = self.tunnel.read().unwrap().clone().ok_or_else(|| anyhow!("{} tunnel is not running", self.name()))?;
            let v6 = host.trim_matches(['[', ']']).parse::<std::net::Ipv6Addr>().is_ok(); // names resolve to IPv4
            let ip = t.resolve(host, v6).await?;
            let s = t.connect(SocketAddr::new(ip, port)).await?;
            return Ok(Conn::Tunnel(s));
        }
        let token = self.permit(named);
        let socket = tokio::select! {
            biased;
            _ = token.cancelled() => return Err(direct_blocked().into()),
            result = async {
                let a = self.adapter.read().unwrap().clone().ok_or_else(|| anyhow!("{} is not connected", self.name()))?;
                let addr = match host.parse::<IpAddr>() {
                    Ok(ip) => SocketAddr::new(ip, port),
                    Err(_) => tokio::net::lookup_host((host, port))
                        .await?
                        .find(|a| a.is_ipv4())
                        .ok_or_else(|| anyhow!("{host} has no IPv4 address"))?,
                };
                if addr.is_ipv6() {
                    bail!("direct links carry IPv4 only");
                }
                if self.capped() {
                    bail!("{} reached its data limit", self.name());
                }
                if token.is_cancelled() {
                    return Err(direct_blocked().into());
                }
                pin::tcp(&a.pin(), Some(a.ipv4), addr).await
            } => result?,
        };
        Ok(Conn::Direct(DirectTcp {
            socket: Some(socket),
            allowance: self.allowance(),
            read_cancel: Box::pin(token.clone().cancelled_owned()),
            write_cancel: Box::pin(token.clone().cancelled_owned()),
            margin: [None, None],
            token,
        }))
    }

    /// A UDP socket over this link (for the SOCKS5 UDP relay).
    pub fn udp(&self) -> Result<Datagram> {
        self.udp_as(false, false)
    }

    /// The same, for IPv6 destinations if `v6` (which only tunnels carry).
    pub(crate) fn udp_as(&self, v6: bool, named: bool) -> Result<Datagram> {
        if !self.enabled() || self.capped() {
            bail!("{} can't carry traffic right now", self.name());
        }
        if self.is_vpn() {
            let t = self.tunnel.read().unwrap().clone().ok_or_else(|| anyhow!("{} tunnel is not running", self.name()))?;
            return Ok(Datagram::Tunnel(t.clone(), t.udp(v6)?));
        }
        if v6 {
            bail!("direct links carry IPv4 only");
        }
        let token = self.permit(named);
        if token.is_cancelled() {
            return Err(direct_blocked().into());
        }
        let a = self.adapter.read().unwrap().clone().ok_or_else(|| anyhow!("{} is not connected", self.name()))?;
        Ok(Datagram::Direct(pin::udp_direct(&a.pin(), Some(a.ipv4))?, self.allowance(), token))
    }

    /// Looks a name up the way this link would (inside the tunnel for VPN links).
    pub async fn resolve(&self, host: &str) -> Result<IpAddr> {
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(ip);
        }
        if self.is_vpn() {
            let t = self.tunnel.read().unwrap().clone().ok_or_else(|| anyhow!("{} tunnel is not running", self.name()))?;
            return t.resolve(host, false).await;
        }
        let token = self.direct.read().unwrap().clone();
        let mut addrs = tokio::select! {
            biased;
            _ = token.cancelled() => return Err(direct_blocked().into()),
            addrs = tokio::net::lookup_host((host, 0)) => addrs?,
        };
        addrs
            .find(|a| a.is_ipv4())
            .map(|a| a.ip())
            .ok_or_else(|| anyhow!("{host} has no IPv4 address"))
    }

    /// End-to-end check: can a connection get out over this link?
    pub async fn probe(&self, named: bool, target: Option<std::net::SocketAddrV4>) -> bool {
        if let Some(target) = target {
            return self.probe_tcp(*target.ip(), target.port(), named).await;
        }
        // Through a tunnel: a DNS question (UDP, no cache). It ends with the answer arriving, unlike
        // a TCP connection, whose closing ACK gets no reply and makes WireGuard re-handshake 15 s
        // later on servers that don't send keepalives back (Cloudflare's).
        let tunnel = self.tunnel.read().unwrap().clone();
        if let Some(t) = tunnel {
            for name in ["cloudflare.com", "google.com"] {
                if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_secs(4), t.resolve(name, false)).await {
                    return true;
                }
            }
            // no answer to DNS (some VPNs block outside resolvers): fall back to a TCP connection
        }
        for target in [[1, 1, 1, 1], [8, 8, 8, 8]] {
            if self.probe_tcp(target.into(), 443, named).await {
                return true;
            }
        }
        false
    }

    async fn probe_tcp(&self, ip: std::net::Ipv4Addr, port: u16, named: bool) -> bool {
        if !valid_health_target(std::net::SocketAddrV4::new(ip, port)) {
            return false;
        }
        // dial_as checks quota, selected transport and direct-network permission.
        let host = ip.to_string();
        tokio::time::timeout(Duration::from_secs(4), self.dial_as(&host, port, named))
            .await
            .is_ok_and(|r| r.is_ok())
    }
}

pub(crate) fn valid_health_target(target: std::net::SocketAddrV4) -> bool {
    let ip = target.ip();
    target.port() != 0
        && !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_multicast()
        && !ip.is_broadcast()
}

/// A TCP connection over some link.
/// Direct connections count what their socket reads and writes against the uplink's allowance
/// (tunnels count their encrypted datagrams instead).
pub enum Conn {
    Tunnel(wg::TcpStream),
    Direct(DirectTcp),
}

pub struct DirectTcp {
    socket: Option<tokio::net::TcpStream>,
    allowance: Option<Arc<Allowance>>,
    token: CancellationToken,
    read_cancel: StdPin<Box<WaitForCancellationFutureOwned>>,
    write_cancel: StdPin<Box<WaitForCancellationFutureOwned>>,
    /// Waiting for the usage file to catch up (reading, writing).
    margin: [Option<StdPin<Box<dyn Future<Output = ()> + Send + Sync>>>; 2],
}

impl DirectTcp {
    /// Counted I/O; a metered network that outran its usage file pauses instead of failing.
    fn counted<T>(&mut self, cx: &mut Context<'_>, way: usize, max: u64, mut io: impl FnMut(&mut tokio::net::TcpStream, &mut Context<'_>) -> (Poll<io::Result<T>>, u64)) -> Poll<io::Result<T>> {
        loop {
            if let Some(wait) = &mut self.margin[way] {
                if wait.as_mut().poll(cx).is_pending() {
                    return Poll::Pending;
                }
                self.margin[way] = None;
            }
            let socket = self.socket.as_mut().unwrap();
            if let Some(r) = Allowance::account(self.allowance.as_deref(), max, || io(socket, cx)) {
                return r;
            }
            match self.allowance.clone().filter(|a| a.catching_up()) {
                Some(a) => self.margin[way] = Some(Box::pin(async move { a.wait_for_margin(max).await })),
                None => return Poll::Ready(Err(limit_reached())),
            }
        }
    }

    fn abort(&mut self) {
        if let Some(socket) = self.socket.take() {
            // Drop queued writes when the direct route is revoked.
            let _ = socket2::SockRef::from(&socket).set_linger(Some(Duration::ZERO));
        }
    }
}

impl Drop for DirectTcp {
    fn drop(&mut self) {
        if self.token.is_cancelled() {
            self.abort();
        }
    }
}

impl Conn {
    pub(crate) fn stop_token(&self) -> CancellationToken {
        match self {
            Self::Direct(s) => s.token.clone(),
            Self::Tunnel(s) => s.stop_token(),
        }
    }

    fn check_open(&mut self, cx: &mut Context<'_>, read: bool) -> io::Result<()> {
        match self {
            Self::Tunnel(s) => s.check_stopped(cx, read),
            Self::Direct(_) => self.check_direct(cx, read),
        }
    }

    fn check_direct(&mut self, cx: &mut Context<'_>, read: bool) -> io::Result<()> {
        if let Self::Direct(s) = self {
            let cancel = if read { &mut s.read_cancel } else { &mut s.write_cancel };
            if s.socket.is_none() || cancel.as_mut().poll(cx).is_ready() {
                s.abort();
                return Err(direct_blocked());
            }
        }
        Ok(())
    }
}

pub async fn direct_cancelled(token: Option<&CancellationToken>) {
    match token {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

fn direct_blocked() -> io::Error {
    io::Error::other("direct traffic is disabled")
}

fn limit_reached() -> io::Error {
    io::Error::other("this network reached its data limit")
}

impl AsyncRead for Conn {
    fn poll_read(self: StdPin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let conn = self.get_mut();
        conn.check_direct(cx, true)?;
        match conn {
            Conn::Tunnel(s) => StdPin::new(s).poll_read(cx, buf),
            Conn::Direct(s) => {
                let before = buf.filled().len();
                s.counted(cx, 0, buf.remaining() as u64, |socket, cx| {
                    let r = StdPin::new(socket).poll_read(cx, buf);
                    (r, (buf.filled().len() - before) as u64)
                })
            }
        }
    }
}

impl AsyncWrite for Conn {
    fn poll_write(self: StdPin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        let conn = self.get_mut();
        conn.check_direct(cx, false)?;
        match conn {
            Conn::Tunnel(s) => StdPin::new(s).poll_write(cx, data),
            Conn::Direct(s) => {
                s.counted(cx, 1, data.len() as u64, |socket, cx| {
                    let r = StdPin::new(socket).poll_write(cx, data);
                    let n = if let Poll::Ready(Ok(n)) = &r { *n as u64 } else { 0 };
                    (r, n)
                })
            }
        }
    }
    fn poll_flush(self: StdPin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let conn = self.get_mut();
        conn.check_direct(cx, false)?;
        match conn {
            Conn::Tunnel(s) => StdPin::new(s).poll_flush(cx),
            Conn::Direct(s) => StdPin::new(s.socket.as_mut().unwrap()).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: StdPin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let conn = self.get_mut();
        conn.check_direct(cx, false)?;
        match conn {
            Conn::Tunnel(s) => StdPin::new(s).poll_shutdown(cx),
            Conn::Direct(s) => StdPin::new(s.socket.as_mut().unwrap()).poll_shutdown(cx),
        }
    }
}

/// A connection the app itself uses (downloads, torrent peers), with the bookkeeping the SOCKS
/// relay does for outside apps: per-network byte counts, the data limit, the speed caps and the
/// open-connection count. Using it directly saves a loopback connection and a copy per byte.
pub struct Metered {
    conn: Conn,
    link: Arc<Link>,
    read_wait: Option<StdPin<Box<dyn Future<Output = ()> + Send>>>,
    write_wait: Option<StdPin<Box<dyn Future<Output = ()> + Send>>>,
    on_close: Option<Box<dyn FnOnce() + Send>>,
}

impl Metered {
    pub fn new(conn: Conn, link: Arc<Link>, on_close: Option<Box<dyn FnOnce() + Send>>) -> Metered {
        link.active.fetch_add(1, Ordering::Relaxed);
        link.total.fetch_add(1, Ordering::Relaxed);
        Metered { conn, link, read_wait: None, write_wait: None, on_close }
    }

    pub fn link(&self) -> &Arc<Link> {
        &self.link
    }
}

impl Drop for Metered {
    fn drop(&mut self) {
        self.link.active.fetch_sub(1, Ordering::Relaxed);
        if let Some(f) = self.on_close.take() {
            f();
        }
    }
}

/// Waits out a pacing delay set by an earlier read or write.
fn waited(w: &mut Option<StdPin<Box<dyn Future<Output = ()> + Send>>>, cx: &mut Context<'_>) -> bool {
    if let Some(s) = w {
        if s.as_mut().poll(cx).is_pending() {
            return false;
        }
        *w = None;
    }
    true
}

impl AsyncRead for Metered {
    fn poll_read(self: StdPin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let me = self.get_mut();
        if me.link.capped() {
            return Poll::Ready(Err(limit_reached()));
        }
        if me.read_wait.is_some() {
            me.conn.check_open(cx, true)?;
            if !waited(&mut me.read_wait, cx) {
                return Poll::Pending;
            }
        }
        let before = buf.filled().len();
        let r = StdPin::new(&mut me.conn).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = r {
            let n = buf.filled().len() - before;
            me.link.rx.fetch_add(n as u64, Ordering::Relaxed);
            // waiting before the next read is what slows the sender down
            me.read_wait = me.link.shaper.down.charge(n);
        }
        r
    }
}

impl AsyncWrite for Metered {
    fn poll_write(self: StdPin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        let me = self.get_mut();
        if me.link.capped() {
            return Poll::Ready(Err(limit_reached()));
        }
        if me.write_wait.is_some() {
            me.conn.check_open(cx, false)?;
            if !waited(&mut me.write_wait, cx) {
                return Poll::Pending;
            }
        }
        let r = StdPin::new(&mut me.conn).poll_write(cx, data);
        if let Poll::Ready(Ok(n)) = r {
            me.link.tx.fetch_add(n as u64, Ordering::Relaxed);
            me.write_wait = me.link.shaper.up.charge(n);
        }
        r
    }
    fn poll_flush(self: StdPin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        StdPin::new(&mut self.get_mut().conn).poll_flush(cx)
    }
    fn poll_shutdown(self: StdPin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        StdPin::new(&mut self.get_mut().conn).poll_shutdown(cx)
    }
}

/// A UDP socket over some link.
pub enum Datagram {
    Tunnel(Tunnel, wg::UdpSocket),
    Direct(tokio::net::UdpSocket, Option<Arc<Allowance>>, CancellationToken),
}

impl Datagram {
    /// Whether the network is still the one this was opened on: a tunnel that was started again, or
    /// a new address, needs a new socket.
    pub(crate) fn current(&self, l: &Link) -> bool {
        match self {
            Datagram::Tunnel(t, _) => !t.is_closed() && l.tunnel.read().unwrap().as_ref().is_some_and(|now| Arc::ptr_eq(&now.inner, &t.inner)),
            Datagram::Direct(s, _, stop) => {
                let now = l.adapter.read().unwrap().as_ref().map(|a| IpAddr::V4(a.ipv4));
                !stop.is_cancelled() && now.is_some() && s.local_addr().ok().map(|a| a.ip()) == now
            }
        }
    }

    pub fn direct_token(&self) -> Option<&CancellationToken> {
        match self {
            Self::Direct(_, _, token) => Some(token),
            Self::Tunnel(..) => None,
        }
    }

    pub async fn send_to(&self, data: &[u8], to: SocketAddr) -> Result<()> {
        match self {
            Datagram::Tunnel(_, s) => s.send_to(data, to).await,
            Datagram::Direct(s, a, token) => {
                tokio::select! {
                    biased;
                    _ = token.cancelled() => return Err(direct_blocked().into()),
                    r = async {
                        loop {
                            s.writable().await?;
                            if token.is_cancelled() {
                                return Err(direct_blocked());
                            }
                            let max = data.len() as u64 + crate::quota::UDP_OVERHEAD;
                            let r = Allowance::account(a.as_deref(), max, || {
                                let r = s.try_send_to(data, to);
                                let n = r.as_ref().map_or(0, |n| *n as u64 + crate::quota::UDP_OVERHEAD);
                                (r, n)
                            }).ok_or_else(limit_reached)?;
                            match r {
                                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {},
                                other => return other,
                            }
                        }
                    } => { r?; }
                }
                Ok(())
            }
        }
    }
    pub async fn recv_from(&self, buf: &mut [u8]) -> Result<(usize, SocketAddr)> {
        match self {
            Datagram::Tunnel(_, s) => s.recv_from(buf).await,
            Datagram::Direct(s, a, token) => {
                let r = tokio::select! {
                    biased;
                    _ = token.cancelled() => return Err(direct_blocked().into()),
                    r = async {
                        loop {
                            s.readable().await?;
                            let max = buf.len() as u64 + crate::quota::UDP_OVERHEAD;
                            let r = Allowance::account(a.as_deref(), max, || {
                                let r = s.try_recv_from(buf);
                                let n = r.as_ref().map_or(0, |(n, _)| *n as u64 + crate::quota::UDP_OVERHEAD);
                                (r, n)
                            }).ok_or_else(limit_reached)?;
                            match r {
                                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {},
                                other => return other,
                            }
                        }
                    } => r?,
                };
                Ok(r)
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    async fn pair(link: &Arc<Link>, listener: &TcpListener) -> (Metered, TcpStream) {
        let (socket, peer) = tokio::join!(TcpStream::connect(listener.local_addr().unwrap()), listener.accept());
        let token = CancellationToken::new();
        let conn = Conn::Direct(DirectTcp {
            socket: Some(socket.unwrap()), allowance: None,
            read_cancel: Box::pin(token.clone().cancelled_owned()),
            write_cancel: Box::pin(token.clone().cancelled_owned()),
            margin: [None, None],
            token,
        });
        (Metered::new(conn, link.clone(), None), peer.unwrap().0)
    }

    #[tokio::test]
    async fn idle_readers_and_an_abandoned_wait_leave_handshakes_unblocked() {
        let link = Link::new(serde_json::from_str(r#"{
            "id":"loopback","name":"Loopback","adapter":"loopback","weight":1,"color":"","enabled":true
        }"#).unwrap());
        link.shaper.down.set_rate(1);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut idle = vec![];
        let mut buf = [0; 32 << 10];
        for _ in 0..40 {
            let (mut client, peer) = pair(&link, &listener).await;
            {
                let read = client.read(&mut buf);
                tokio::pin!(read);
                assert!(futures_util::poll!(&mut read).is_pending());
            }
            idle.push((client, peer));
        }
        assert!(link.shaper.down.try_take(16_384));
        let (mut first, mut first_peer) = pair(&link, &listener).await;
        first_peer.write_all(&[1; 68]).await.unwrap();
        assert!(first.read(&mut buf).await.unwrap() > 0);
        first_peer.write_all(&[2]).await.unwrap();
        {
            let read = first.read(&mut buf);
            tokio::pin!(read);
            assert!(futures_util::poll!(&mut read).is_pending());
        }
        let (mut next, mut next_peer) = pair(&link, &listener).await;
        next_peer.write_all(&[3; 68]).await.unwrap();
        let n = tokio::time::timeout(Duration::from_secs(1), next.read(&mut buf)).await.unwrap().unwrap();
        assert!(n > 0);
        assert!(buf[..n].iter().all(|b| *b == 3));
        link.shaper.down.set_rate(0);
        first.read_exact(&mut buf[..1]).await.unwrap();
        assert!(buf[0] == 1 || buf[0] == 2);
    }

    #[tokio::test]
    async fn a_metered_connection_waits_for_the_usage_file_instead_of_failing() {
        let dir = std::env::temp_dir().join(format!("tt-metered-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let q = crate::quota::Quotas::load(&dir, [("phone".to_string(), crate::quota::BudgetConfig { limit_bytes: Some(1 << 30), reset_day: 1 })].into());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let link = Link::new(serde_json::from_str(r#"{"id":"m","name":"m","adapter":"lo","weight":1.0,"color":"","enabled":true}"#).unwrap());
        let (mut metered, mut peer) = pair(&link, &listener).await;
        let Conn::Direct(direct) = &mut metered.conn else { unreachable!() };
        direct.allowance = Some(q.get("phone"));
        let saver = { let q = q.clone(); tokio::spawn(async move { loop { tokio::time::sleep(Duration::from_millis(50)).await; q.tick(); } }) };
        const TOTAL: usize = 48 << 20;
        let send = async { let b = vec![1u8; 1 << 16]; for _ in 0..TOTAL >> 16 { metered.write_all(&b).await.unwrap(); } };
        let recv = async { let mut b = vec![0u8; 1 << 16]; let mut n = 0; while n < TOTAL { n += peer.read(&mut b).await.unwrap(); } };
        tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(send, recv) }).await.unwrap();
        saver.abort();
        assert_eq!(q.get("phone").used(), TOTAL as u64);
        let _ = std::fs::remove_dir_all(dir);
    }
}
