//! A link is one network the app can send traffic over: an adapter used directly, or an adapter
//! with its own WireGuard tunnel. Everything that leaves the app goes through exactly one link.

use crate::adapters::Adapter;
use crate::pin;
use crate::wg::{self, Tunnel};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin as StdPin;
use std::sync::atomic::{AtomicI64, AtomicU64};
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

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
    Error(String),
}

pub struct Link {
    pub cfg: RwLock<LinkConfig>,
    pub adapter: RwLock<Option<Adapter>>,
    pub tunnel: RwLock<Option<Tunnel>>,
    pub provider: RwLock<String>,
    pub state: RwLock<LinkState>,
    pub active: AtomicI64,
    pub total: AtomicU64,
    pub failures: AtomicU64,
    pub rx: AtomicU64,
    pub tx: AtomicU64,
    pub rx_rate: AtomicU64,
    pub tx_rate: AtomicU64,
    pub probed_at: RwLock<Option<Instant>>,
    /// Bytes received when the link was last confirmed working (by a probe or by real traffic).
    pub probed_rx: AtomicU64,
}

impl Link {
    pub fn new(cfg: LinkConfig) -> Arc<Link> {
        let provider = if cfg.vpn.is_some() { "VPN" } else { "Direct (no VPN)" };
        Arc::new(Link {
            state: RwLock::new(if cfg.enabled { LinkState::NoAdapter } else { LinkState::Paused }),
            cfg: RwLock::new(cfg),
            adapter: RwLock::new(None),
            tunnel: RwLock::new(None),
            provider: RwLock::new(provider.into()),
            active: AtomicI64::new(0),
            total: AtomicU64::new(0),
            failures: AtomicU64::new(0),
            rx: AtomicU64::new(0),
            tx: AtomicU64::new(0),
            rx_rate: AtomicU64::new(0),
            tx_rate: AtomicU64::new(0),
            probed_at: RwLock::new(None),
            probed_rx: AtomicU64::new(0),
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
    pub fn weight(&self) -> f64 {
        self.cfg.read().unwrap().weight.max(0.1)
    }
    pub fn enabled(&self) -> bool {
        self.cfg.read().unwrap().enabled
    }
    pub fn state(&self) -> LinkState {
        self.state.read().unwrap().clone()
    }
    pub fn set_state(&self, s: LinkState) {
        *self.state.write().unwrap() = s;
    }

    /// Opens a TCP connection to host:port over this link. A VPN link only ever dials through
    /// its tunnel; if the tunnel is gone the dial fails, it never falls back to the adapter.
    pub async fn dial(&self, host: &str, port: u16) -> Result<Conn> {
        if self.is_vpn() {
            let t = self.tunnel.read().unwrap().clone().ok_or_else(|| anyhow!("{} tunnel is not running", self.name()))?;
            let v6 = host.trim_matches(['[', ']']).parse::<std::net::Ipv6Addr>().is_ok(); // names resolve to IPv4
            let ip = t.resolve(host, v6).await?;
            let s = t.connect(SocketAddr::new(ip, port)).await?;
            return Ok(Conn::Tunnel(s));
        }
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
        Ok(Conn::Direct(pin::tcp(&a.pin(), Some(a.ipv4), addr).await?))
    }

    /// A UDP socket over this link (for the SOCKS5 UDP relay).
    pub fn udp(&self) -> Result<Datagram> {
        if self.is_vpn() {
            let t = self.tunnel.read().unwrap().clone().ok_or_else(|| anyhow!("{} tunnel is not running", self.name()))?;
            return Ok(Datagram::Tunnel(t.clone(), t.udp(false)?));
        }
        let a = self.adapter.read().unwrap().clone().ok_or_else(|| anyhow!("{} is not connected", self.name()))?;
        Ok(Datagram::Direct(pin::udp_direct(&a.pin(), Some(a.ipv4))?))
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
        tokio::net::lookup_host((host, 0))
            .await?
            .find(|a| a.is_ipv4())
            .map(|a| a.ip())
            .ok_or_else(|| anyhow!("{host} has no IPv4 address"))
    }

    /// End-to-end check: can a connection get out over this link?
    pub async fn probe(&self) -> bool {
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
        for target in [("1.1.1.1", 443), ("8.8.8.8", 443)] {
            if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_secs(4), self.dial(target.0, target.1)).await {
                return true;
            }
        }
        false
    }
}

/// A TCP connection over some link.
pub enum Conn {
    Tunnel(wg::TcpStream),
    Direct(tokio::net::TcpStream),
}

impl AsyncRead for Conn {
    fn poll_read(self: StdPin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Conn::Tunnel(s) => StdPin::new(s).poll_read(cx, buf),
            Conn::Direct(s) => StdPin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Conn {
    fn poll_write(self: StdPin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Conn::Tunnel(s) => StdPin::new(s).poll_write(cx, data),
            Conn::Direct(s) => StdPin::new(s).poll_write(cx, data),
        }
    }
    fn poll_flush(self: StdPin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Conn::Tunnel(s) => StdPin::new(s).poll_flush(cx),
            Conn::Direct(s) => StdPin::new(s).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: StdPin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Conn::Tunnel(s) => StdPin::new(s).poll_shutdown(cx),
            Conn::Direct(s) => StdPin::new(s).poll_shutdown(cx),
        }
    }
}

/// A UDP socket over some link.
pub enum Datagram {
    Tunnel(Tunnel, wg::UdpSocket),
    Direct(tokio::net::UdpSocket),
}

impl Datagram {
    pub async fn send_to(&self, data: &[u8], to: SocketAddr) -> Result<()> {
        match self {
            Datagram::Tunnel(_, s) => s.send_to(data, to).await,
            Datagram::Direct(s) => s.send_to(data, to).await.map(|_| ()).map_err(Into::into),
        }
    }
    pub async fn recv_from(&self, buf: &mut [u8]) -> Result<(usize, SocketAddr)> {
        match self {
            Datagram::Tunnel(_, s) => s.recv_from(buf).await,
            Datagram::Direct(s) => s.recv_from(buf).await.map_err(Into::into),
        }
    }
}
