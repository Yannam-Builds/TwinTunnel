//! UDP tracker announces (BEP 15), sent through a link, so a torrent's trackers only ever see a
//! VPN address. librqbit's own UDP tracker client would announce outside the proxy.

use crate::link::Link;
use anyhow::{anyhow, bail, Result};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

pub struct Announce {
    pub info_hash: [u8; 20],
    pub peer_id: [u8; 20],
    pub downloaded: u64,
    pub left: u64,
    pub uploaded: u64,
}

/// Returns the peers the tracker gave and how long until the next announce.
pub async fn announce(link: &Link, tracker: &url::Url, a: &Announce) -> Result<(Vec<SocketAddr>, Duration)> {
    let host = tracker.host_str().ok_or_else(|| anyhow!("tracker has no host"))?;
    let port = tracker.port().ok_or_else(|| anyhow!("udp tracker needs a port"))?;
    let ip = link.resolve(host).await?;
    if !ip.is_ipv4() {
        bail!("IPv6 tracker");
    }
    let to = SocketAddr::new(ip, port);
    let sock = link.udp()?;
    let mut buf = vec![0u8; 4096];

    async fn exchange(sock: &crate::link::Datagram, to: SocketAddr, req: &[u8], tx: u32, buf: &mut [u8]) -> Result<usize> {
        for attempt in 0..2 {
            sock.send_to(req, to).await?;
            let wait = Duration::from_secs(4 << attempt);
            let deadline = tokio::time::Instant::now() + wait;
            loop {
                match tokio::time::timeout_at(deadline, sock.recv_from(buf)).await {
                    Ok(Ok((n, from))) if from == to && n >= 8 && buf[4..8] == tx.to_be_bytes() => return Ok(n),
                    Ok(Ok(_)) => continue,
                    Ok(Err(e)) => return Err(e),
                    Err(_) => break,
                }
            }
        }
        bail!("tracker did not answer")
    }

    // connect
    let tx: u32 = rand::random();
    let mut req = Vec::with_capacity(98);
    req.extend_from_slice(&0x41727101980u64.to_be_bytes());
    req.extend_from_slice(&0u32.to_be_bytes());
    req.extend_from_slice(&tx.to_be_bytes());
    let n = exchange(&sock, to, &req, tx, &mut buf).await?;
    if n < 16 || buf[0..4] != 0u32.to_be_bytes() {
        bail!("bad connect reply");
    }
    let conn_id = &buf[8..16].to_vec();

    // announce
    let tx: u32 = rand::random();
    req.clear();
    req.extend_from_slice(conn_id);
    req.extend_from_slice(&1u32.to_be_bytes());
    req.extend_from_slice(&tx.to_be_bytes());
    req.extend_from_slice(&a.info_hash);
    req.extend_from_slice(&a.peer_id);
    req.extend_from_slice(&a.downloaded.to_be_bytes());
    req.extend_from_slice(&a.left.to_be_bytes());
    req.extend_from_slice(&a.uploaded.to_be_bytes());
    req.extend_from_slice(&0u32.to_be_bytes()); // event: none
    req.extend_from_slice(&0u32.to_be_bytes()); // ip: from the packet (the VPN's)
    req.extend_from_slice(&rand::random::<u32>().to_be_bytes()); // key
    req.extend_from_slice(&(-1i32).to_be_bytes()); // num_want: default
    req.extend_from_slice(&6881u16.to_be_bytes()); // nobody can reach us anyway: no forwarding
    let n = exchange(&sock, to, &req, tx, &mut buf).await?;
    if buf[0..4] == 3u32.to_be_bytes() {
        bail!("tracker error: {}", String::from_utf8_lossy(&buf[8..n]));
    }
    if n < 20 || buf[0..4] != 1u32.to_be_bytes() {
        bail!("bad announce reply");
    }
    let interval = u32::from_be_bytes(buf[8..12].try_into().unwrap()).clamp(300, 3600);
    let peers = buf[20..n]
        .chunks_exact(6)
        .map(|p| SocketAddr::new(IpAddr::V4(Ipv4Addr::new(p[0], p[1], p[2], p[3])), u16::from_be_bytes([p[4], p[5]])))
        .filter(|p| p.port() != 0)
        .collect();
    Ok((peers, Duration::from_secs(interval as u64)))
}
