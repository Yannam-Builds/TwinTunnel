//! SOCKS5 proxy (RFC 1928/1929) in front of the links.
//!
//! - No authentication: each new connection goes to the best link (that's how qBittorrent's
//!   peers spread across the tunnels).
//! - Username "link-<id>": every connection goes through that one link. The downloader uses this
//!   to fetch a file's chunks over chosen networks.
//! - CONNECT and UDP ASSOCIATE (DHT, uTP, UDP trackers).

use crate::engine::{relay, Engine};
use crate::link::Link;
use anyhow::{anyhow, bail, Result};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

pub async fn serve(listener: TcpListener, engine: Weak<Engine>) {
    loop {
        let Ok((c, _)) = listener.accept().await else { continue };
        let Some(e) = engine.upgrade() else { return };
        tokio::spawn(async move {
            let _ = handle(c, e).await;
        });
    }
}

fn reply(code: u8, bind: SocketAddr) -> Vec<u8> {
    let mut r = vec![5, code, 0];
    match bind {
        SocketAddr::V4(a) => {
            r.push(1);
            r.extend_from_slice(&a.ip().octets());
        }
        SocketAddr::V6(a) => {
            r.push(4);
            r.extend_from_slice(&a.ip().octets());
        }
    }
    r.extend_from_slice(&bind.port().to_be_bytes());
    r
}

const ZERO: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);

async fn read_target(c: &mut TcpStream) -> Result<(String, u16)> {
    let host = match c.read_u8().await? {
        1 => {
            let mut b = [0u8; 4];
            c.read_exact(&mut b).await?;
            Ipv4Addr::from(b).to_string()
        }
        4 => {
            let mut b = [0u8; 16];
            c.read_exact(&mut b).await?;
            Ipv6Addr::from(b).to_string()
        }
        3 => {
            let n = c.read_u8().await? as usize;
            let mut b = vec![0u8; n];
            c.read_exact(&mut b).await?;
            String::from_utf8(b)?
        }
        t => bail!("address type {t} not supported"),
    };
    Ok((host, c.read_u16().await?))
}

/// A second door that sends everything through one network, for clients that can't send a SOCKS
/// username (Android's WebView). Lives until the app quits.
pub async fn serve_pinned(listener: TcpListener, engine: Weak<Engine>, link_id: String) {
    loop {
        let Ok((c, _)) = listener.accept().await else { continue };
        let Some(e) = engine.upgrade() else { return };
        let id = link_id.clone();
        tokio::spawn(async move {
            if let Err(err) = handle_as(c, e, Some(id)).await {
                tracing::debug!("socks (pinned): {err:#}");
            }
        });
    }
}

async fn handle(c: TcpStream, e: Arc<Engine>) -> Result<()> {
    handle_as(c, e, None).await
}

async fn handle_as(mut c: TcpStream, e: Arc<Engine>, pin_to: Option<String>) -> Result<()> {
    c.set_nodelay(true).ok();
    let setup = async {
        if c.read_u8().await? != 5 {
            bail!("not SOCKS5");
        }
        let n = c.read_u8().await? as usize;
        let mut methods = vec![0u8; n];
        c.read_exact(&mut methods).await?;
        let mut pinned: Option<Arc<Link>> = None;
        if let Some(id) = &pin_to {
            pinned = Some(e.link(id).ok_or_else(|| anyhow!("that network was removed"))?);
            if !methods.contains(&0) {
                c.write_all(&[5, 0xff]).await?;
                bail!("no acceptable auth method");
            }
            c.write_all(&[5, 0]).await?;
        } else if methods.contains(&2) {
            c.write_all(&[5, 2]).await?;
            // RFC 1929: ver, ulen, user, plen, pass
            c.read_u8().await?;
            let ul = c.read_u8().await? as usize;
            let mut user = vec![0u8; ul];
            c.read_exact(&mut user).await?;
            let pl = c.read_u8().await? as usize;
            let mut pass = vec![0u8; pl];
            c.read_exact(&mut pass).await?;
            let user = String::from_utf8_lossy(&user).to_string();
            // "link-<id>" (URL-safe, used in proxy URLs) or "link:<id>"
            match user.strip_prefix("link-").or_else(|| user.strip_prefix("link:")) {
                Some(id) => match e.link(id) {
                    Some(l) => pinned = Some(l),
                    None => {
                        c.write_all(&[1, 1]).await?;
                        bail!("unknown network {id}");
                    }
                },
                None => {}
            }
            c.write_all(&[1, 0]).await?;
        } else if methods.contains(&0) {
            c.write_all(&[5, 0]).await?;
        } else {
            c.write_all(&[5, 0xff]).await?;
            bail!("no acceptable auth method");
        }
        let mut head = [0u8; 3];
        c.read_exact(&mut head).await?;
        let target = read_target(&mut c).await?;
        Ok::<_, anyhow::Error>((head[1], target, pinned))
    };
    let (cmd, (host, port), pinned) = tokio::time::timeout(Duration::from_secs(20), setup).await.map_err(|_| anyhow!("handshake timeout"))??;

    match cmd {
        1 => match e.dial(pinned.as_ref(), &host, port).await {
            Ok((link, up)) => {
                c.write_all(&reply(0, ZERO)).await?;
                // remembered so the torrent peer list can say which network each peer is on
                let key = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
                e.routes.lock().unwrap().insert(key.clone(), link.name());
                relay(c, up, &link).await;
                e.routes.lock().unwrap().remove(&key);
                Ok(())
            }
            Err(err) => {
                let code = if err.to_string().contains("refused") { 5 } else { 4 };
                c.write_all(&reply(code, ZERO)).await?;
                Err(err)
            }
        },
        3 => udp_associate(c, e, pinned).await,
        _ => {
            c.write_all(&reply(7, ZERO)).await?;
            Ok(())
        }
    }
}

/// One UDP association = one link for its lifetime; it ends when the control connection closes.
async fn udp_associate(mut c: TcpStream, e: Arc<Engine>, pinned: Option<Arc<Link>>) -> Result<()> {
    let link = match pinned.or_else(|| e.pick(&[])) {
        Some(l) => l,
        None => {
            c.write_all(&reply(1, ZERO)).await?;
            bail!("no network is up");
        }
    };
    let remote = Arc::new(link.udp()?);
    let local = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?);
    c.write_all(&reply(0, local.local_addr()?)).await?;
    link.active.fetch_add(1, Ordering::Relaxed);
    link.total.fetch_add(1, Ordering::Relaxed);
    let client: Arc<std::sync::Mutex<Option<SocketAddr>>> = Default::default();

    let outbound = {
        let (local, remote, link, client) = (local.clone(), remote.clone(), link.clone(), client.clone());
        async move {
            let mut buf = vec![0u8; 65535];
            loop {
                let Ok((n, from)) = local.recv_from(&mut buf).await else { return };
                {
                    let mut cl = client.lock().unwrap();
                    if cl.is_none() {
                        *cl = Some(from);
                    }
                    if *cl != Some(from) || n < 4 || buf[2] != 0 {
                        continue; // other senders and fragments are dropped
                    }
                }
                let Some((host, port, off)) = parse_udp_header(&buf[..n]) else { continue };
                let Ok(ip) = link.resolve(&host).await else { continue };
                if ip.is_ipv6() {
                    continue; // tunnels carry the UDP relay over IPv4
                }
                if remote.send_to(&buf[off..n], SocketAddr::new(ip, port)).await.is_ok() {
                    link.tx.fetch_add((n - off) as u64, Ordering::Relaxed);
                }
            }
        }
    };
    let inbound = {
        let (local, remote, link, client) = (local.clone(), remote.clone(), link.clone(), client.clone());
        async move {
            let mut buf = vec![0u8; 65535];
            loop {
                let Ok((n, from)) = remote.recv_from(&mut buf).await else { return };
                let Some(to) = *client.lock().unwrap() else { continue };
                let mut pkt = reply(0, from);
                pkt[0] = 0; // UDP header: RSV RSV FRAG ATYP...
                pkt[1] = 0;
                pkt.extend_from_slice(&buf[..n]);
                let _ = local.send_to(&pkt, to).await;
                link.rx.fetch_add(n as u64, Ordering::Relaxed);
            }
        }
    };
    let control = async {
        let mut sink = [0u8; 64];
        while matches!(c.read(&mut sink).await, Ok(n) if n > 0) {}
    };
    tokio::select! {
        _ = outbound => {}
        _ = inbound => {}
        _ = control => {}
    }
    link.active.fetch_sub(1, Ordering::Relaxed);
    Ok(())
}

fn parse_udp_header(b: &[u8]) -> Option<(String, u16, usize)> {
    let (host, i) = match *b.get(3)? {
        1 => (Ipv4Addr::from(<[u8; 4]>::try_from(b.get(4..8)?).ok()?).to_string(), 8),
        4 => (Ipv6Addr::from(<[u8; 16]>::try_from(b.get(4..20)?).ok()?).to_string(), 20),
        3 => {
            let n = *b.get(4)? as usize;
            (String::from_utf8(b.get(5..5 + n)?.to_vec()).ok()?, 5 + n)
        }
        _ => return None,
    };
    let port = u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]);
    Some((host, port, i + 2))
}
