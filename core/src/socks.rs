//! SOCKS5 proxy (RFC 1928/1929) in front of the links.
//!
//! - No authentication: each new connection goes to the best link (that's how qBittorrent's
//!   peers spread across the tunnels).
//! - Username "link-<id>": every connection goes through that one link. The downloader uses this
//!   to fetch a file's chunks over chosen networks.
//! - CONNECT and UDP ASSOCIATE (DHT, uTP, UDP trackers).

use crate::engine::{relay_counted, Engine, TorrentRoute};
use crate::link::Link;
use anyhow::{anyhow, bail, Result};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

/// Which local door a connection came in through.
#[derive(Debug, Clone)]
pub enum Door {
    /// the main proxy (settings.listen)
    Main,
    /// App-only loopback proxy, including authenticated torrent tracker routes.
    Internal,
    /// a door pinned to one network (Android's WebView can't send a username)
    Pinned(String),
    /// an app profile's door
    Profile(String),
}

pub async fn serve(listener: TcpListener, engine: Weak<Engine>) {
    serve_door(listener, engine, Door::Main).await
}

pub async fn serve_door(listener: TcpListener, engine: Weak<Engine>, door: Door) {
    loop {
        let (c, _) = match listener.accept().await {
            Ok(client) => client,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Some(e) = engine.upgrade() else { return };
        let door = door.clone();
        tokio::spawn(async move {
            if let Err(err) = handle_as(c, e.clone(), door.clone()).await {
                tracing::debug!("socks ({door:?}): {err:#}");
                if let Door::Profile(id) = &door {
                    e.note_profile_error(id, format!("{err:#}"));
                }
            }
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
/// username (Android's WebView). Lives until its network is removed.
pub async fn serve_pinned(listener: TcpListener, engine: Weak<Engine>, link_id: String) {
    serve_door(listener, engine, Door::Pinned(link_id)).await
}

async fn handle_as(mut c: TcpStream, e: Arc<Engine>, door: Door) -> Result<()> {
    let pin_to = match &door {
        Door::Pinned(id) => Some(id.clone()),
        _ => None,
    };
    c.set_nodelay(true).ok();
    let setup = async {
        if c.read_u8().await? != 5 {
            bail!("not SOCKS5");
        }
        let n = c.read_u8().await? as usize;
        let mut methods = vec![0u8; n];
        c.read_exact(&mut methods).await?;
        let mut pinned: Option<Arc<Link>> = None;
        let mut bulk = false;
        let mut upload = None;
        let mut trace_check_auth = false;
        let mut torrent = None;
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
            if c.read_u8().await? != 1 {
                c.write_all(&[1, 1]).await?;
                bail!("Invalid SOCKS authentication");
            }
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
                    Some(l) => {
                        trace_check_auth = pass == crate::route_location::TRACE_SOCKS_PASSWORD.as_bytes();
                        upload = e.upload_test.lock().unwrap().as_ref()
                            .filter(|(nonce, _)| nonce.as_bytes() == pass.as_slice())
                            .and_then(|(_, counters)| counters.get(id))
                            .and_then(Weak::upgrade);
                        pinned = Some(l);
                    },
                    None => {
                        c.write_all(&[1, 1]).await?;
                        bail!("unknown network {id}");
                    }
                },
                None if user == "torrent" => {
                    if matches!(door, Door::Internal) {
                        torrent = e.torrent_tracker_route(&pass);
                    }
                    if torrent.is_none() {
                        c.write_all(&[1, 1]).await?;
                        bail!("The torrent tracker route is unavailable");
                    }
                }
                // "bulk": background transfers, steered around calls and games
                None => bulk = user == "bulk",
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
        if head[0] != 5 || head[2] != 0 {
            c.write_all(&reply(1, ZERO)).await?;
            bail!("Invalid SOCKS request");
        }
        let target = read_target(&mut c).await?;
        let trace_check = trace_check_auth && target.0 == crate::route_location::TRACE_HOST && target.1 == 443;
        Ok::<_, anyhow::Error>((head[1], target, pinned, bulk, upload, trace_check, torrent))
    };
    let (cmd, (host, port), pinned, bulk, upload, trace_check, torrent) = tokio::time::timeout(Duration::from_secs(20), setup).await.map_err(|_| anyhow!("handshake timeout"))??;
    if let Some(route) = torrent {
        if cmd != 1 {
            c.write_all(&reply(7, ZERO)).await?;
            return Ok(());
        }
        return relay_tracker(c, &e, &route, &host, port).await;
    }

    match cmd {
        // a network named outright (username or pinned door) beats profiles and rules
        1 => {
            let Some(_room) = crate::wg::buffer_room_for(2 * crate::engine::RELAY_BUF, bulk) else {
                c.write_all(&reply(1, ZERO)).await?;
                bail!("Proxy connection buffers are full");
            };
            let dialled = match &pinned {
                // a download's range requests name their network: one fast stream each
                Some(l) => crate::wg::WINDOW.scope(crate::wg::Window::Wide, e.dial(Some(l), &host, port)).await,
                None => crate::wg::WINDOW.scope(if bulk { crate::wg::Window::Narrow } else { crate::wg::Window::Normal }, e.dial_routed(&door, &host, port, bulk)).await,
            };
            match dialled {
                Ok((link, up)) => {
                    c.write_all(&reply(0, ZERO)).await?;
                    if let Door::Profile(id) = &door {
                        e.door_errors.lock().unwrap().remove(id);
                    }
                    let forget = bulk.then(|| e.track_peer(&host, port, link.name()));
                    relay_counted(c, up, &link, upload.as_deref()).await;
                    if let Some(forget) = forget {
                        forget();
                    }
                    Ok(())
                }
                Err(err) => {
                    let code = if err.to_string().contains("refused") { 5 } else { 4 };
                    c.write_all(&reply(code, ZERO)).await?;
                    // Location checks publish only a country. Their network failures are private too.
                    if trace_check {
                        return Ok(());
                    }
                    Err(err)
                }
            }
        }
        3 => {
            let (mut pinned, mut fallback) = (pinned, false);
            if pinned.is_none() {
                if let Door::Profile(pid) = &door {
                    let Some(profile) = e.settings().profiles.into_iter().find(|p| &p.id == pid) else {
                        c.write_all(&reply(1, ZERO)).await?;
                        bail!("The proxy profile was removed");
                    };
                    if let crate::routing::Route::Link { id, fallback: other } = profile.route {
                        pinned = e.link(&id);
                        fallback = other;
                        if pinned.is_none() && !fallback {
                            c.write_all(&reply(1, ZERO)).await?;
                            bail!("the network this profile requires was removed");
                        }
                    }
                }
            }
            let window = if bulk { crate::wg::Window::Narrow } else { crate::wg::Window::Normal };
            crate::wg::WINDOW.scope(window, udp_associate(c, e, pinned, fallback, &door, bulk)).await
        }
        _ => {
            c.write_all(&reply(7, ZERO)).await?;
            Ok(())
        }
    }
}

async fn relay_tracker(mut client: TcpStream, engine: &Arc<Engine>, route: &TorrentRoute, host: &str, port: u16) -> Result<()> {
    tokio::select! {
        biased;
        _ = route.cancel.cancelled() => Ok(()),
        result = async {
            let Some(_room) = crate::wg::buffer_room_for(2 * crate::engine::RELAY_BUF, true) else {
                client.write_all(&reply(1, ZERO)).await?;
                bail!("Proxy connection buffers are full");
            };
            let mut upstream = match engine.open_torrent_tracker(&route.networks, host, port).await {
                Ok(upstream) => upstream,
                Err(err) => {
                    client.write_all(&reply(4, ZERO)).await?;
                    return Err(err);
                }
            };
            client.write_all(&reply(0, ZERO)).await?;
            tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
            Ok(())
        } => result,
    }
}

/// One UDP association = one link for its lifetime; it ends when the control connection closes.
async fn udp_associate(mut c: TcpStream, e: Arc<Engine>, pinned: Option<Arc<Link>>, fallback: bool, door: &Door, bulk: bool) -> Result<()> {
    let Some(_room) = crate::wg::buffer_room_for(3 * 65_536, bulk) else {
        c.write_all(&reply(1, ZERO)).await?;
        bail!("Proxy datagram buffers are full");
    };
    let open = || {
        let mut excluded = vec![];
        if let Some(link) = pinned {
            let usable = if fallback { e.usable().iter().any(|l| Arc::ptr_eq(l, &link)) } else { e.is_eligible(&link) };
            let preferred = if usable {
                link.udp().map(|remote| (link.clone(), remote))
            } else {
                Err(anyhow!("the requested network can't carry UDP right now"))
            };
            if preferred.is_ok() || !fallback {
                return preferred;
            }
            excluded.push(link.id());
        }
        let link = e.pick(&excluded).ok_or_else(|| anyhow!("no network is up"))?;
        let remote = link.udp()?;
        Ok((link, remote))
    };
    let (link, remote) = match open() {
        Ok((link, remote)) => (link, Arc::new(remote)),
        Err(err) => {
            c.write_all(&reply(1, ZERO)).await?;
            return Err(err);
        }
    };
    let local = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?);
    c.write_all(&reply(0, local.local_addr()?)).await?;
    if let Door::Profile(id) = door {
        e.door_errors.lock().unwrap().remove(id);
    }
    link.active.fetch_add(1, Ordering::Relaxed);
    link.total.fetch_add(1, Ordering::Relaxed);
    let client: Arc<std::sync::Mutex<Option<SocketAddr>>> = Default::default();
    // call and game protection: packet counts and sizes only, never contents
    let meter = e.settings().protect_realtime.then(|| e.realtime.track(&link.id()));

    let outbound = {
        let (local, remote, link, client, meter) = (local.clone(), remote.clone(), link.clone(), client.clone(), meter.clone());
        async move {
            let mut buf = vec![0u8; 65535];
            loop {
                let Ok((n, from)) = local.recv_from(&mut buf).await else { return };
                if n < 4 || buf[0..3] != [0, 0, 0] {
                    continue;
                }
                let Some((host, port, off)) = parse_udp_header(&buf[..n]) else { continue };
                {
                    let mut cl = client.lock().unwrap();
                    if cl.is_none() {
                        *cl = Some(from);
                    }
                    if *cl != Some(from) {
                        continue;
                    }
                }
                if link.capped() {
                    return;
                }
                let Ok(ip) = link.resolve(&host).await else { continue };
                if ip.is_ipv6() {
                    continue; // tunnels carry the UDP relay over IPv4
                }
                let credit = link.shaper.up.reserve(n - off).await;
                if remote.send_to(&buf[off..n], SocketAddr::new(ip, port)).await.is_ok() {
                    credit.spend();
                    link.tx.fetch_add((n - off) as u64, Ordering::Relaxed);
                    if let Some(m) = &meter {
                        m.note(true, n - off);
                    }
                }
            }
        }
    };
    let inbound = {
        let (local, remote, link, client, meter) = (local.clone(), remote.clone(), link.clone(), client.clone(), meter.clone());
        async move {
            let mut buf = vec![0u8; 65535];
            loop {
                let Ok((n, from)) = remote.recv_from(&mut buf).await else { return };
                if link.capped() {
                    return;
                }
                // over the speed limit: dropped (a datagram that arrived can't be slowed down)
                if !link.shaper.down.try_take(n) {
                    continue;
                }
                let Some(to) = *client.lock().unwrap() else { continue };
                let mut pkt = reply(0, from);
                pkt[0] = 0; // UDP header: RSV RSV FRAG ATYP...
                pkt[1] = 0;
                pkt.extend_from_slice(&buf[..n]);
                let _ = local.send_to(&pkt, to).await;
                link.rx.fetch_add(n as u64, Ordering::Relaxed);
                if let Some(m) = &meter {
                    m.note(false, n);
                }
            }
        }
    };
    let control = async {
        let mut sink = [0u8; 64];
        while matches!(c.read(&mut sink).await, Ok(n) if n > 0) {}
    };
    let stale = async {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            if !link.enabled() || link.capped() || !remote.current(&link) {
                return;
            }
        }
    };
    tokio::select! {
        biased;
        _ = crate::link::direct_cancelled(remote.direct_token()) => {}
        _ = stale => {}
        _ = async {
            tokio::select! {
                _ = control => {}
                _ = outbound => {}
                _ = inbound => {}
            }
        } => {}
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
