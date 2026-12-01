//! A small DNS client: A/AAAA lookups through a tunnel, or straight out of one adapter.

use super::Tunnel;
use crate::pin::{self, Pin};
use anyhow::{anyhow, bail, Result};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(3);

fn query(id: u16, host: &str, qtype: u16) -> Result<Vec<u8>> {
    let mut q = Vec::with_capacity(32 + host.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]); // recursion desired, 1 question
    for label in host.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            bail!("bad host name {host:?}");
        }
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&qtype.to_be_bytes());
    q.extend_from_slice(&[0, 1]); // class IN
    Ok(q)
}

fn skip_name(m: &[u8], mut i: usize) -> Option<usize> {
    loop {
        let len = *m.get(i)? as usize;
        if len == 0 {
            return Some(i + 1);
        }
        if len & 0xc0 == 0xc0 {
            return Some(i + 2); // compression pointer ends the name
        }
        i += 1 + len;
    }
}

fn answers(m: &[u8], id: u16) -> Option<Vec<IpAddr>> {
    if m.len() < 12 || u16::from_be_bytes([m[0], m[1]]) != id || m[3] & 0x0f != 0 {
        return None;
    }
    let (qd, an) = (u16::from_be_bytes([m[4], m[5]]), u16::from_be_bytes([m[6], m[7]]));
    let mut i = 12;
    for _ in 0..qd {
        i = skip_name(m, i)? + 4;
    }
    let mut out = vec![];
    for _ in 0..an {
        i = skip_name(m, i)?;
        let t = u16::from_be_bytes([*m.get(i)?, *m.get(i + 1)?]);
        let len = u16::from_be_bytes([*m.get(i + 8)?, *m.get(i + 9)?]) as usize;
        let data = m.get(i + 10..i + 10 + len)?;
        match (t, len) {
            (1, 4) => out.push(IpAddr::V4(Ipv4Addr::new(data[0], data[1], data[2], data[3]))),
            (28, 16) => out.push(IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(data).ok()?))),
            _ => {}
        }
        i += 10 + len;
    }
    Some(out)
}

/// Lookup through the tunnel, so the local network's DNS server never sees the name.
pub async fn resolve(t: &Tunnel, host: &str, want_v6: bool) -> Result<IpAddr> {
    let qtype = if want_v6 { 28 } else { 1 };
    let sock = t.udp(false)?;
    let mut buf = vec![0u8; 1500];
    let mut last = anyhow!("no DNS server configured");
    for server in t.inner.dns.iter().filter(|s| s.is_ipv4()).chain(std::iter::once(&IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)))) {
        let id = rand::random::<u16>();
        let srv = SocketAddr::new(*server, 53);
        if let Err(e) = sock.send_to(&query(id, host, qtype)?, srv).await {
            last = e;
            continue;
        }
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            match tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await {
                Ok(Ok((n, from))) if from == srv => match answers(&buf[..n], id) {
                    Some(ips) => match ips.into_iter().find(|ip| ip.is_ipv6() == want_v6) {
                        Some(ip) => return Ok(ip),
                        None => bail!("{host} has no {} address", if want_v6 { "IPv6" } else { "IPv4" }),
                    },
                    None => continue,
                },
                Ok(Ok(_)) => continue,
                Ok(Err(e)) => {
                    last = e;
                    break;
                }
                Err(_) => {
                    last = anyhow!("DNS server {server} did not answer");
                    break;
                }
            }
        }
    }
    Err(last.context(format!("could not resolve {host}")))
}

/// Lookup straight out of one adapter (for VPN server names, before any tunnel exists).
pub async fn resolve_direct(host: &str, pin: &Pin) -> Result<Ipv4Addr> {
    let sock = pin::udp(pin)?;
    let mut buf = vec![0u8; 1500];
    for server in [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)] {
        let id = rand::random::<u16>();
        let srv = SocketAddr::new(IpAddr::V4(server), 53);
        if sock.send_to(&query(id, host, 1)?, srv).await.is_err() {
            continue;
        }
        if let Ok(Ok((n, _))) = tokio::time::timeout(TIMEOUT, sock.recv_from(&mut buf)).await {
            if let Some(ip) = answers(&buf[..n], id).and_then(|v| v.into_iter().find_map(|a| match a {
                IpAddr::V4(v4) => Some(v4),
                _ => None,
            })) {
                return Ok(ip);
            }
        }
    }
    bail!("could not resolve VPN server {host}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_compressed_answer() {
        // reply for example.com A 93.184.216.34, with a compression pointer to the question
        let mut m = query(0x1234, "example.com", 1).unwrap();
        m[2] = 0x81;
        m[3] = 0x80;
        m[7] = 1;
        m.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 93, 184, 216, 34]);
        assert_eq!(answers(&m, 0x1234).unwrap(), vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))]);
        assert!(answers(&m, 0x9999).is_none());
    }
}
