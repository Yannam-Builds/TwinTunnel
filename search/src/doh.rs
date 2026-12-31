//! DNS over HTTPS for searches: names are looked up with an encrypted query to the chosen
//! resolver (sent through the same proxy), so a network's own DNS can't block or see them.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use base64::Engine as _;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct DohServer {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
}

/// Optional DNS-over-HTTPS resolvers.
pub const SERVERS: &[DohServer] = &[
    DohServer { id: "cloudflare", name: "Cloudflare", url: "https://cloudflare-dns.com/dns-query" },
    DohServer { id: "google", name: "Google", url: "https://dns.google/dns-query" },
    DohServer { id: "adguard", name: "AdGuard (unfiltered)", url: "https://dns-unfiltered.adguard.com/dns-query" },
    DohServer { id: "quad9", name: "Quad9", url: "https://dns.quad9.net/dns-query" },
    DohServer { id: "nextdns", name: "NextDNS", url: "https://dns.nextdns.io/dns-query" },
    DohServer { id: "alidns", name: "AliDNS", url: "https://dns.alidns.com/dns-query" },
];

pub fn server(id: &str) -> Option<DohServer> {
    SERVERS.iter().copied().find(|s| s.id == id)
}

/// A reqwest resolver that asks a DoH server. `http` is the client the DoH queries go out on.
#[derive(Clone)]
pub struct Doh {
    url: &'static str,
    http: reqwest::Client,
    cache: Arc<Mutex<HashMap<String, (Instant, Vec<IpAddr>)>>>,
}

impl Doh {
    pub fn new(server: DohServer, http: reqwest::Client) -> Doh {
        Doh { url: server.url, http, cache: Default::default() }
    }

    pub async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>> {
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(vec![ip]);
        }
        if let Some((until, ips)) = self.cache.lock().unwrap().get(host) {
            if *until > Instant::now() {
                return Ok(ips.clone());
            }
        }
        let (a, aaaa) = tokio::join!(self.query(host, 1), self.query(host, 28));
        let mut ips = Vec::new();
        let mut ttl = u32::MAX;
        for r in [a, aaaa].into_iter().flatten() {
            ips.extend(r.0);
            ttl = ttl.min(r.1);
        }
        if ips.is_empty() {
            bail!("{host} has no address (asked over DNS-over-HTTPS)");
        }
        // IPv4 first: the tunnels carry it everywhere
        ips.sort_by_key(|i| i.is_ipv6());
        let keep = Duration::from_secs(ttl.clamp(60, 3600) as u64);
        self.cache.lock().unwrap().insert(host.to_string(), (Instant::now() + keep, ips.clone()));
        Ok(ips)
    }

    async fn query(&self, host: &str, qtype: u16) -> Result<(Vec<IpAddr>, u32)> {
        let msg = build_query(host, qtype)?;
        let q = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&msg);
        let res = self.http.get(format!("{}?dns={q}", self.url)).header("Accept", "application/dns-message").send().await?;
        if !res.status().is_success() {
            bail!("the DNS server answered {}", res.status());
        }
        parse_answer(&crate::read_body(res, u16::MAX as usize, false).await?, qtype)
    }
}

impl Resolve for Doh {
    fn resolve(&self, name: Name) -> Resolving {
        let me = self.clone();
        Box::pin(async move {
            let ips = me.lookup(name.as_str()).await.map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
            let addrs: Addrs = Box::new(ips.into_iter().map(|ip| SocketAddr::new(ip, 0)).collect::<Vec<_>>().into_iter());
            Ok(addrs)
        })
    }
}

pub fn build_query(host: &str, qtype: u16) -> Result<Vec<u8>> {
    let mut m = vec![0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0]; // id 0 (as RFC 8484 asks), recursion desired, one question
    for label in host.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            bail!("bad host name {host}");
        }
        m.push(label.len() as u8);
        m.extend_from_slice(label.as_bytes());
    }
    m.push(0);
    m.extend_from_slice(&qtype.to_be_bytes());
    m.extend_from_slice(&[0, 1]); // class IN
    Ok(m)
}

fn skip_name(b: &[u8], mut i: usize) -> Result<usize> {
    loop {
        let len = *b.get(i).ok_or_else(|| anyhow!("short DNS answer"))? as usize;
        if len == 0 {
            return Ok(i + 1);
        }
        if len & 0xc0 == 0xc0 {
            return Ok(i + 2); // compression pointer
        }
        i += 1 + len;
    }
}

/// The addresses of type `qtype` in a DNS answer, and the smallest TTL among them.
pub fn parse_answer(b: &[u8], qtype: u16) -> Result<(Vec<IpAddr>, u32)> {
    if b.len() < 12 {
        bail!("short DNS answer");
    }
    let rcode = b[3] & 0x0f;
    if rcode != 0 && rcode != 3 {
        bail!("the DNS server refused (code {rcode})");
    }
    let qd = u16::from_be_bytes([b[4], b[5]]) as usize;
    let an = u16::from_be_bytes([b[6], b[7]]) as usize;
    let mut i = 12;
    for _ in 0..qd {
        i = skip_name(b, i)? + 4;
    }
    let mut ips = Vec::new();
    let mut ttl = u32::MAX;
    for _ in 0..an {
        i = skip_name(b, i)?;
        let h = b.get(i..i + 10).ok_or_else(|| anyhow!("short DNS answer"))?;
        let t = u16::from_be_bytes([h[0], h[1]]);
        let rttl = u32::from_be_bytes([h[4], h[5], h[6], h[7]]);
        let len = u16::from_be_bytes([h[8], h[9]]) as usize;
        let data = b.get(i + 10..i + 10 + len).ok_or_else(|| anyhow!("short DNS answer"))?;
        if t == qtype && qtype == 1 && len == 4 {
            ips.push(IpAddr::V4(Ipv4Addr::new(data[0], data[1], data[2], data[3])));
            ttl = ttl.min(rttl);
        } else if t == qtype && qtype == 28 && len == 16 {
            let a: [u8; 16] = data.try_into().unwrap();
            ips.push(IpAddr::V6(Ipv6Addr::from(a)));
            ttl = ttl.min(rttl);
        }
        i += 10 + len;
    }
    Ok((ips, ttl))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_and_answer() {
        let q = build_query("example.test", 1).unwrap();
        assert_eq!(&q[12..], b"\x07example\x04test\x00\x00\x01\x00\x01");
        // an answer: the question, a CNAME, then an A record pointing at 1.2.3.4
        let mut a = vec![0, 0, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0];
        a.extend_from_slice(&q[12..]);
        a.extend_from_slice(&[0xc0, 12, 0, 5, 0, 1, 0, 0, 1, 44, 0, 2, 0xc0, 12]);
        a.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 120, 0, 4, 1, 2, 3, 4]);
        let (ips, ttl) = parse_answer(&a, 1).unwrap();
        assert_eq!(ips, vec![IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4))]);
        assert_eq!(ttl, 120);
        assert!(build_query("bad..name", 1).is_err());
    }
}
