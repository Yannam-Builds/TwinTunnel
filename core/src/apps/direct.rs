//! The way out for traffic that isn't being routed: exactly the one the OS would have used if our
//! adapter weren't there, found by reading its routing table and leaving our own routes out.

use anyhow::{Context, Result};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Way {
    pub index: u32,
    pub name: String,
}

#[derive(Clone, Debug)]
struct Route {
    net: IpAddr,
    bits: u8,
    metric: u32,
    way: Way,
}

fn covers(net: IpAddr, bits: u8, ip: IpAddr) -> bool {
    match (net, ip) {
        (IpAddr::V4(n), IpAddr::V4(i)) => bits == 0 || (u32::from(n) ^ u32::from(i)) >> (32 - bits.min(32) as u32) == 0,
        (IpAddr::V6(n), IpAddr::V6(i)) => bits == 0 || (u128::from(n) ^ u128::from(i)) >> (128 - bits.min(128) as u32) == 0,
        _ => false,
    }
}

/// The most specific route wins, then the cheapest: how the OS chooses.
fn best(table: &[Route], ip: IpAddr) -> Option<Way> {
    table.iter().filter(|r| covers(r.net, r.bits, ip)).min_by_key(|r| (std::cmp::Reverse(r.bits), r.metric)).map(|r| r.way.clone())
}

fn reaches_public_v6(r: &Route) -> bool {
    let global = IpAddr::V6(Ipv6Addr::new(0x2000, 0, 0, 0, 0, 0, 0, 0));
    covers(r.net, r.bits, global) || covers(global, 3, r.net)
}

/// Ports of our own sockets that are on their way out. If one of them ever shows up inside the
/// adapter (its network just disappeared), it's refused there instead of going round in circles.
#[derive(Default)]
pub struct OwnPorts(Mutex<HashMap<PortKey, u32>>);

/// (UDP, IPv6, port): each of these is a separate set of ports.
type PortKey = (bool, bool, u16);

pub struct OwnPort {
    all: Arc<OwnPorts>,
    key: PortKey,
}

impl OwnPorts {
    pub fn has(&self, udp: bool, from: SocketAddr) -> bool {
        self.0.lock().unwrap().contains_key(&(udp, from.is_ipv6(), from.port()))
    }
    fn add(self: &Arc<Self>, key: PortKey) -> OwnPort {
        *self.0.lock().unwrap().entry(key).or_default() += 1;
        OwnPort { all: self.clone(), key }
    }
}

impl Drop for OwnPort {
    fn drop(&mut self) {
        let mut m = self.all.0.lock().unwrap();
        if let Some(n) = m.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.key);
            }
        }
    }
}

#[derive(Default)]
pub struct Direct {
    table: Mutex<Option<(Instant, Arc<Vec<Route>>)>>,
    pub own: Arc<OwnPorts>,
    /// The virtual adapter's own number: its routes are the ones to leave out.
    ours: u32,
}

impl Direct {
    pub fn new(ours: u32) -> Direct {
        Direct { ours, ..Default::default() }
    }

    /// The virtual adapter's lasting id (its number can change), if it's still there and on.
    pub fn adapter(&self) -> Option<u64> {
        os::luid(self.ours)
    }

    /// How many of the adapter's own capture routes are in place (IPv4, IPv6).
    pub fn caught(&self) -> Option<(usize, bool)> {
        os::caught(self.ours)
    }

    pub fn way(&self, ip: IpAddr) -> Option<Way> {
        best(&self.routes(), ip)
    }

    fn routes(&self) -> Arc<Vec<Route>> {
        let mut t = self.table.lock().unwrap();
        match &*t {
            Some((at, v)) if at.elapsed() < Duration::from_secs(1) => v.clone(),
            _ => {
                let v = Arc::new(os::routes(self.ours));
                *t = Some((Instant::now(), v.clone()));
                v
            }
        }
    }

    /// Whether this PC reaches the IPv6 internet by itself.
    pub fn has_v6(&self) -> bool {
        self.routes().iter().any(reaches_public_v6)
    }

    fn socket(&self, udp: bool, way: &Way, v6: bool) -> Result<(Socket, OwnPort)> {
        let (t, p) = if udp { (Type::DGRAM, Protocol::UDP) } else { (Type::STREAM, Protocol::TCP) };
        let s = Socket::new(if v6 { Domain::IPV6 } else { Domain::IPV4 }, t, Some(p))?;
        os::pin(&s, way, v6)?;
        s.set_nonblocking(true)?;
        let any: SocketAddr = if v6 { (Ipv6Addr::UNSPECIFIED, 0).into() } else { (Ipv4Addr::UNSPECIFIED, 0).into() };
        s.bind(&any.into())?;
        let port = s.local_addr()?.as_socket().context("no local address")?.port();
        Ok((s, self.own.add((udp, v6, port))))
    }

    pub async fn tcp(&self, to: SocketAddr) -> std::io::Result<(tokio::net::TcpStream, OwnPort)> {
        let way = self.way(to.ip()).ok_or(std::io::ErrorKind::NetworkUnreachable)?;
        let (s, port) = self.socket(false, &way, to.is_ipv6()).map_err(std::io::Error::other)?;
        s.set_tcp_nodelay(true)?;
        let c = tokio::net::TcpSocket::from_std_stream(s.into()).connect(to).await?;
        Ok((c, port))
    }

    pub fn udp(&self, way: &Way, v6: bool) -> Result<(tokio::net::UdpSocket, OwnPort)> {
        let (s, port) = self.socket(true, way, v6)?;
        let _ = s.set_recv_buffer_size(1 << 20);
        let _ = s.set_send_buffer_size(1 << 20);
        Ok((tokio::net::UdpSocket::from_std(s.into())?, port))
    }
}

#[cfg(windows)]
mod os {
    use super::{Route, Way};
    use anyhow::Result;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use windows_sys::Win32::NetworkManagement::IpHelper::*;
    use windows_sys::Win32::Networking::WinSock::*;

    pub fn routes(ours: u32) -> Vec<Route> {
        let mut out = vec![];
        let mut cost: std::collections::HashMap<(u32, u16), Option<(u32, bool)>> = Default::default();
        let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
        // SAFETY: the API allocates the table; it's read within its count and freed once
        unsafe {
            if GetIpForwardTable2(AF_UNSPEC, &mut table) != 0 || table.is_null() {
                return out;
            }
            let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
            for r in rows {
                if r.Loopback != 0 || r.InterfaceIndex == ours {
                    continue;
                }
                let family = r.DestinationPrefix.Prefix.si_family;
                let net = match family {
                    AF_INET => IpAddr::V4(Ipv4Addr::from(u32::from_be(r.DestinationPrefix.Prefix.Ipv4.sin_addr.S_un.S_addr))),
                    AF_INET6 => IpAddr::V6(Ipv6Addr::from(r.DestinationPrefix.Prefix.Ipv6.sin6_addr.u.Byte)),
                    _ => continue,
                };
                // the interface's own cost adds to the route's; a disconnected one doesn't count
                let base = *cost.entry((r.InterfaceIndex, family)).or_insert_with(|| {
                    let mut i: MIB_IPINTERFACE_ROW = std::mem::zeroed();
                    InitializeIpInterfaceEntry(&mut i);
                    i.Family = family;
                    i.InterfaceIndex = r.InterfaceIndex;
                    (GetIpInterfaceEntry(&mut i) == 0 && i.Connected != 0).then_some((i.Metric, i.DisableDefaultRoutes != 0))
                });
                let Some((base, no_default)) = base else { continue };
                if no_default && r.DestinationPrefix.PrefixLength == 0 {
                    continue; // that adapter is told not to be a way out
                }
                out.push(Route { net, bits: r.DestinationPrefix.PrefixLength, metric: base.saturating_add(r.Metric), way: Way { index: r.InterfaceIndex, name: format!("#{}", r.InterfaceIndex) } });
            }
            FreeMibTable(table as *const _);
        }
        out
    }

    pub fn luid(index: u32) -> Option<u64> {
        // SAFETY: valid out-pointers, and a row that names the interface by its index
        unsafe {
            let mut row: MIB_IF_ROW2 = std::mem::zeroed();
            row.InterfaceIndex = index;
            // 1 = up; a disabled adapter keeps its number for a while
            (GetIfEntry2(&mut row) == 0 && row.OperStatus == 1).then(|| row.InterfaceLuid.Value)
        }
    }

    pub fn caught(ours: u32) -> Option<(usize, bool)> {
        let (mut four, mut six) = (0, false);
        let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
        // SAFETY: as in `routes`
        unsafe {
            if GetIpForwardTable2(AF_UNSPEC, &mut table) != 0 || table.is_null() {
                return None;
            }
            for r in std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize) {
                if r.InterfaceIndex == ours {
                    match (r.DestinationPrefix.Prefix.si_family, r.DestinationPrefix.PrefixLength) {
                        (AF_INET, 2) => four += 1,
                        (AF_INET6, 3) if r.DestinationPrefix.Prefix.Ipv6.sin6_addr.u.Byte == Ipv6Addr::new(0x2000, 0, 0, 0, 0, 0, 0, 0).octets() => six = true,
                        _ => {}
                    }
                }
            }
            FreeMibTable(table as *const _);
        }
        Some((four, six))
    }

    pub fn pin(s: &socket2::Socket, way: &Way, v6: bool) -> Result<()> {
        use std::os::windows::io::AsRawSocket;
        // the IPv4 option takes the index in network byte order, the IPv6 one in the PC's own
        let (level, opt, v) = if v6 { (IPPROTO_IPV6, 31, way.index) } else { (IPPROTO_IP, 31, way.index.to_be()) };
        // SAFETY: a valid socket and a plain DWORD option
        let rc = unsafe { setsockopt(s.as_raw_socket() as SOCKET, level, opt, &v as *const u32 as *const u8, 4) };
        anyhow::ensure!(rc == 0, "could not pin a socket: {}", std::io::Error::last_os_error());
        Ok(())
    }
}

#[cfg(not(windows))]
mod os {
    use super::{Route, Way};
    use anyhow::Result;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    pub fn luid(_: u32) -> Option<u64> {
        std::path::Path::new("/sys/class/net").join(crate::apps::ADAPTER).exists().then_some(1)
    }

    pub fn caught(_: u32) -> Option<(usize, bool)> {
        let routes = std::fs::read_to_string("/proc/net/ipv6_route").ok()?;
        let six = routes.lines().any(|line| {
            let mut fields = line.split_whitespace();
            fields.next() == Some("20000000000000000000000000000000")
                && fields.next() == Some("03") && fields.last() == Some(crate::apps::ADAPTER)
        });
        Some((usize::MAX, six))
    }

    pub fn routes(_: u32) -> Vec<Route> {
        let mut out = vec![];
        for l in std::fs::read_to_string("/proc/net/route").unwrap_or_default().lines().skip(1) {
            let c: Vec<&str> = l.split_whitespace().collect();
            if c.len() < 8 || c[0] == crate::apps::ADAPTER {
                continue;
            }
            let ip = |s: &str| u32::from_be(u32::from_str_radix(s, 16).unwrap_or(0));
            let (net, mask) = (ip(c[1]), ip(c[7]));
            out.push(Route { net: IpAddr::V4(Ipv4Addr::from(net)), bits: mask.count_ones() as u8, metric: c[6].parse().unwrap_or(0), way: Way { index: 0, name: c[0].into() } });
        }
        for l in std::fs::read_to_string("/proc/net/ipv6_route").unwrap_or_default().lines() {
            let c: Vec<&str> = l.split_whitespace().collect();
            if c.len() < 10 || c[9] == crate::apps::ADAPTER || c[9] == "lo" {
                continue;
            }
            let (Ok(net), Ok(bits)) = (u128::from_str_radix(c[0], 16), u8::from_str_radix(c[1], 16)) else { continue };
            out.push(Route { net: IpAddr::V6(Ipv6Addr::from(net)), bits, metric: u32::from_str_radix(c[5], 16).unwrap_or(0), way: Way { index: 0, name: c[9].into() } });
        }
        out
    }

    pub fn pin(s: &socket2::Socket, way: &Way, _: bool) -> Result<()> {
        #[cfg(target_os = "linux")]
        s.bind_device(Some(way.name.as_bytes()))?;
        let _ = (s, way);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_like_the_os() {
        let r = |net: &str, bits, metric, name: &str| Route { net: net.parse().unwrap(), bits, metric, way: Way { index: 0, name: name.into() } };
        let t = [r("0.0.0.0", 0, 50, "wifi"), r("0.0.0.0", 0, 25, "ethernet"), r("10.8.0.0", 16, 900, "work"), r("::", 0, 5, "six")];
        let to = |ip: &str| best(&t, ip.parse().unwrap()).map(|w| w.name);
        assert_eq!(to("1.1.1.1").as_deref(), Some("ethernet"), "the cheaper of two defaults");
        assert_eq!(to("10.8.3.4").as_deref(), Some("work"), "the more specific one, whatever it costs");
        assert_eq!(to("2001:db8::1").as_deref(), Some("six"));
        assert_eq!(best(&t[..3], "2001:db8::1".parse().unwrap()), None, "no IPv6 here");
        assert!(reaches_public_v6(&t[3]));
        assert!(reaches_public_v6(&r("2001:db8::", 32, 1, "specific")));
        assert!(!reaches_public_v6(&r("fe80::", 64, 1, "local")));
        assert!(!reaches_public_v6(&t[0]));
    }
}
