//! Reading and writing the raw IP packets the virtual adapter carries.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

/// The adapter's packet size. This hop never leaves the PC, so packets can be big: a sixth of the
/// packets, and much less work, for the same transfer. What goes out for real is sized by the
/// socket or tunnel that carries it.
pub const MTU: usize = 9000;

#[derive(Debug, PartialEq)]
pub enum Kind {
    /// SYN without ACK: a new connection.
    Syn { from: SocketAddr, to: SocketAddr },
    Tcp { from: SocketAddr, to: SocketAddr, reset: bool },
    Udp { from: SocketAddr, to: SocketAddr, at: usize },
    /// An IPv4 ping request; `at` is where the ICMP message starts.
    Ping { from: IpAddr, to: IpAddr, at: usize },
    Fragment,
    Other,
}

fn be16(p: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([p[i], p[i + 1]])
}

/// The packet without trailing bytes that aren't part of it, and what it is.
pub fn read(p: &[u8]) -> Option<(usize, Kind)> {
    let (len, proto, from, to, at): (usize, u8, IpAddr, IpAddr, usize) = match p.first()? >> 4 {
        4 => {
            let head = (p[0] & 15) as usize * 4;
            if p.len() < 20 || head < 20 {
                return None;
            }
            let len = be16(p, 2) as usize;
            if len < head || len > p.len() {
                return None;
            }
            if be16(p, 6) & 0x3fff != 0 {
                return Some((len, Kind::Fragment));
            }
            (len, p[9], <[u8; 4]>::try_from(&p[12..16]).ok()?.into(), <[u8; 4]>::try_from(&p[16..20]).ok()?.into(), head)
        }
        6 => {
            if p.len() < 40 {
                return None;
            }
            let len = 40 + be16(p, 4) as usize;
            if len > p.len() {
                return None;
            }
            (len, p[6], <[u8; 16]>::try_from(&p[8..24]).ok()?.into(), <[u8; 16]>::try_from(&p[24..40]).ok()?.into(), 40)
        }
        _ => return None,
    };
    let b = &p[at..len];
    let ends = || (SocketAddr::new(from, be16(b, 0)), SocketAddr::new(to, be16(b, 2)));
    let kind = match proto {
        6 if b.len() >= 20 => {
            let (from, to) = ends();
            if b[13] & 0x12 == 2 { Kind::Syn { from, to } } else { Kind::Tcp { from, to, reset: b[13] & 4 != 0 } }
        }
        17 if b.len() >= 8 => {
            let n = be16(b, 4) as usize;
            if n < 8 || n > b.len() {
                return None;
            }
            let (from, to) = ends();
            return Some((at + n, Kind::Udp { from, to, at: at + 8 }));
        }
        1 if b.len() >= 8 && b[0] == 8 => Kind::Ping { from, to, at },
        _ => Kind::Other,
    };
    Some((len, kind))
}

fn sum(mut s: u32, b: &[u8]) -> u32 {
    let mut it = b.chunks_exact(2);
    for c in &mut it {
        s += u16::from_be_bytes([c[0], c[1]]) as u32;
    }
    if let [x] = it.remainder() {
        s += (*x as u32) << 8;
    }
    s
}

fn fold(mut s: u32) -> u16 {
    while s > 0xffff {
        s = (s & 0xffff) + (s >> 16);
    }
    !(s as u16)
}

fn v4(proto: u8, from: [u8; 4], to: [u8; 4], id: u16, frag: u16, body: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(20 + body.len());
    p.extend_from_slice(&[0x45, 0]);
    p.extend_from_slice(&((20 + body.len()) as u16).to_be_bytes());
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&frag.to_be_bytes());
    p.extend_from_slice(&[64, proto, 0, 0]);
    p.extend_from_slice(&from);
    p.extend_from_slice(&to);
    let c = fold(sum(0, &p));
    p[10..12].copy_from_slice(&c.to_be_bytes());
    p.extend_from_slice(body);
    p
}

/// A UDP datagram as packets the adapter takes: one, or IPv4 fragments when it's too long.
pub fn udp(from: SocketAddr, to: SocketAddr, data: &[u8], id: u16) -> Vec<Vec<u8>> {
    if data.len() > 65000 {
        return vec![];
    }
    let n = (8 + data.len()) as u16;
    let mut b = Vec::with_capacity(n as usize);
    b.extend_from_slice(&from.port().to_be_bytes());
    b.extend_from_slice(&to.port().to_be_bytes());
    b.extend_from_slice(&n.to_be_bytes());
    b.extend_from_slice(&[0, 0]);
    b.extend_from_slice(data);
    let check = |b: &mut Vec<u8>, a: &[u8], z: &[u8]| {
        let c = match fold(sum(sum(sum(17 + n as u32, a), z), b)) {
            0 => 0xffff,
            c => c,
        };
        b[6..8].copy_from_slice(&c.to_be_bytes());
    };
    match (from.ip().to_canonical(), to.ip().to_canonical()) {
        (IpAddr::V4(f), IpAddr::V4(t)) => {
            let (f, t) = (f.octets(), t.octets());
            check(&mut b, &f, &t);
            let room = (MTU - 20) & !7;
            if b.len() <= MTU - 20 {
                return vec![v4(17, f, t, id, 0, &b)];
            }
            let last = (b.len() - 1) / room;
            b.chunks(room).enumerate().map(|(i, c)| v4(17, f, t, id, (i * room / 8) as u16 | if i < last { 0x2000 } else { 0 }, c)).collect()
        }
        (IpAddr::V6(f), IpAddr::V6(t)) if b.len() <= MTU - 40 => {
            let (f, t) = (f.octets(), t.octets());
            check(&mut b, &f, &t);
            let mut p = Vec::with_capacity(40 + b.len());
            p.extend_from_slice(&[0x60, 0, 0, 0]);
            p.extend_from_slice(&n.to_be_bytes());
            p.extend_from_slice(&[17, 64]);
            p.extend_from_slice(&f);
            p.extend_from_slice(&t);
            p.extend_from_slice(&b);
            vec![p]
        }
        _ => vec![],
    }
}

/// The answer to an IPv4 ping request packet.
pub fn pong(request: &[u8], at: usize) -> Vec<u8> {
    let mut b = request[at..].to_vec();
    b[0] = 0;
    b[2..4].copy_from_slice(&[0, 0]);
    let c = fold(sum(0, &b));
    b[2..4].copy_from_slice(&c.to_be_bytes());
    let ip = |i: usize| [request[i], request[i + 1], request[i + 2], request[i + 3]];
    v4(1, ip(16), ip(12), be16(request, 4), 0, &b)
}

/// Puts IPv4 fragments back together (programs may send datagrams longer than one packet).
#[derive(Default)]
pub struct Reassembly(HashMap<([u8; 8], u16, u8), Parts>);

struct Parts {
    since: Instant,
    head: Vec<u8>,
    got: Vec<(usize, Vec<u8>)>,
    end: Option<usize>,
}

impl Reassembly {
    pub fn add(&mut self, p: &[u8]) -> Option<Vec<u8>> {
        self.0.retain(|_, x| x.since.elapsed() < Duration::from_secs(5));
        let head = (p[0] & 15) as usize * 4;
        let (word, id) = (be16(p, 6), be16(p, 4));
        let (at, more) = ((word & 0x1fff) as usize * 8, word & 0x2000 != 0);
        let body = &p[head..];
        if at + body.len() > 65515 || body.is_empty() {
            return None;
        }
        let key = (<[u8; 8]>::try_from(&p[12..20]).ok()?, id, p[9]);
        if self.0.len() >= 64 && !self.0.contains_key(&key) {
            return None;
        }
        let x = self.0.entry(key).or_insert_with(|| Parts { since: Instant::now(), head: vec![], got: vec![], end: None });
        if at == 0 {
            x.head = p[..head].to_vec();
        }
        if !more {
            x.end = Some(at + body.len());
        }
        if x.got.len() < 64 && !x.got.iter().any(|(a, _)| *a == at) {
            x.got.push((at, body.to_vec()));
        }
        let end = x.end?;
        if x.head.is_empty() || x.got.iter().map(|g| g.1.len()).sum::<usize>() != end {
            return None;
        }
        let mut x = self.0.remove(&key)?;
        x.got.sort_by_key(|g| g.0);
        let mut whole = vec![];
        for (at, b) in x.got {
            if at != whole.len() {
                return None;
            }
            whole.extend(b);
        }
        let ip = |i: usize| [x.head[i], x.head[i + 1], x.head[i + 2], x.head[i + 3]];
        Some(v4(key.2, ip(12), ip(16), id, 0, &whole))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datagrams_survive_the_trip() {
        let (a, b): (SocketAddr, SocketAddr) = ("198.18.0.1:5000".parse().unwrap(), "8.8.8.8:53".parse().unwrap());
        for len in [0, 1, MTU - 28, MTU - 27, MTU, 40000, 65000] {
            let data: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let mut parts = udp(a, b, &data, 7);
            assert!(parts.iter().all(|p| p.len() <= MTU));
            assert_eq!(parts.len() > 1, len > MTU - 28);
            let whole = if parts.len() == 1 {
                parts.remove(0)
            } else {
                parts.reverse(); // order doesn't matter
                let mut r = Reassembly::default();
                parts.iter().filter_map(|p| r.add(p)).next().expect("put back together")
            };
            let Some((end, Kind::Udp { from, to, at })) = read(&whole) else { panic!() };
            assert_eq!((from, to, &whole[at..end]), (a, b, &data[..]));
            assert_eq!(smoltcp::wire::Ipv4Packet::new_checked(&whole[..]).unwrap().verify_checksum(), true);
        }
        let (a, b): (SocketAddr, SocketAddr) = ("[fd00::1]:5000".parse().unwrap(), "[2001:db8::1]:443".parse().unwrap());
        let p = udp(a, b, b"hello", 0).remove(0);
        assert_eq!(read(&p), Some((p.len(), Kind::Udp { from: a, to: b, at: 48 })));
        let u = smoltcp::wire::UdpPacket::new_checked(&p[40..]).unwrap();
        assert!(u.verify_checksum(&"fd00::1".parse::<std::net::Ipv6Addr>().unwrap().into(), &"2001:db8::1".parse::<std::net::Ipv6Addr>().unwrap().into()));
    }

    #[test]
    fn nonsense_is_ignored() {
        for n in 0..80 {
            for v in [0x45u8, 0x4f, 0x60, 0x00, 0xff] {
                let mut p = vec![v; n];
                read(&p);
                p.iter_mut().skip(1).for_each(|b| *b = 0);
                read(&p);
            }
        }
    }
}
