//! The whole engine against two real WireGuard servers (tttest/fakevpn), over the SOCKS5 proxy.
//! WG_TEST_CONF0 / WG_TEST_CONF1 = configs reachable via eth0. The servers answer
//! "hello via tunnelN" on 10.9.9.9:80 and echo UDP on 10.9.9.9:53000.
use std::collections::HashMap;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use ttcore::engine::{Engine, LinkPatch};
use ttcore::link::LinkState;

async fn socks_connect(proxy: &str, user: Option<&str>, port: u16) -> std::io::Result<TcpStream> {
    let mut s = TcpStream::connect(proxy).await?;
    match user {
        Some(u) => {
            s.write_all(&[5, 1, 2]).await?;
            let mut r = [0u8; 2];
            s.read_exact(&mut r).await?;
            let mut a = vec![1, u.len() as u8];
            a.extend_from_slice(u.as_bytes());
            a.extend_from_slice(&[1, b'x']);
            s.write_all(&a).await?;
            s.read_exact(&mut r).await?;
            if r[1] != 0 {
                return Err(std::io::Error::other("auth refused"));
            }
        }
        None => {
            s.write_all(&[5, 1, 0]).await?;
            let mut r = [0u8; 2];
            s.read_exact(&mut r).await?;
        }
    }
    let mut req = vec![5, 1, 0, 1, 10, 9, 9, 9];
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).await?;
    let mut r = [0u8; 10];
    s.read_exact(&mut r).await?;
    if r[1] != 0 {
        return Err(std::io::Error::other(format!("socks reply {}", r[1])));
    }
    Ok(s)
}

async fn hello(proxy: &str, user: Option<&str>) -> Option<String> {
    let mut s = socks_connect(proxy, user, 80).await.ok()?;
    s.write_all(b"GET / HTTP/1.0\r\nHost: x\r\n\r\n").await.ok()?;
    let mut b = String::new();
    tokio::time::timeout(Duration::from_secs(5), s.read_to_string(&mut b)).await.ok()?.ok()?;
    b.split("hello via ").nth(1).map(|t| t.split(' ').next().unwrap().to_string())
}

async fn wait_up(e: &Engine, n: usize) {
    // the rig has no DNS: health checks wait out their timeouts one network after another
    for _ in 0..600 {
        let up = e.links().iter().filter(|l| matches!(l.state(), LinkState::Up | LinkState::NoInternet)).count();
        if up >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("links never came up: {:?}", e.links().iter().map(|l| (l.name(), l.state())).collect::<Vec<_>>());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn engine_end_to_end() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped: set WG_TEST_CONF0/1");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-engine-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), r#"{"listen":"127.0.0.1:18080"}"#).unwrap();
    let e = Engine::start(&dir).await.unwrap();
    let proxy = "127.0.0.1:18080";

    let a = e.add_link("College", "eth0", Some(&std::fs::read_to_string(&c0).unwrap())).await.unwrap();
    let b = e.add_link("Phone", "eth0", Some(&std::fs::read_to_string(&c1).unwrap())).await.unwrap();
    // the same key twice is refused
    assert!(e.add_link("Again", "eth0", Some(&std::fs::read_to_string(&c0).unwrap())).await.is_err());
    wait_up(&e, 2).await;

    // balanced: concurrent connections spread over both tunnels
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut held = vec![];
    for _ in 0..10 {
        let mut s = socks_connect(proxy, None, 80).await.unwrap();
        s.write_all(b"GET /big HTTP/1.0\r\nHost: x\r\n\r\n").await.unwrap();
        held.push(s); // keep them open so the balancer sees the load
    }
    for l in e.links() {
        eprintln!("{} state={:?} active={} failures={} tunnel={}", l.name(), l.state(), l.active.load(std::sync::atomic::Ordering::Relaxed), l.failures.load(std::sync::atomic::Ordering::Relaxed), l.tunnel.read().unwrap().is_some());
    }
    for _ in 0..6 {
        *seen.entry(hello(proxy, None).await.unwrap()).or_default() += 1;
    }
    eprintln!("balanced: {seen:?}");
    assert!(seen.len() == 2, "both tunnels should carry traffic: {seen:?}");
    drop(held);

    // pinned: "link:<id>" always uses that network
    for _ in 0..4 {
        assert_eq!(hello(proxy, Some(&format!("link:{b}"))).await.as_deref(), Some("tunnel1"));
        assert_eq!(hello(proxy, Some(&format!("link:{a}"))).await.as_deref(), Some("tunnel0"));
    }
    assert!(socks_connect(proxy, Some("link:nope"), 80).await.is_err());

    // UDP ASSOCIATE through a tunnel
    let mut ctl = TcpStream::connect(proxy).await.unwrap();
    ctl.write_all(&[5, 1, 0]).await.unwrap();
    let mut r = [0u8; 2];
    ctl.read_exact(&mut r).await.unwrap();
    ctl.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
    let mut rep = [0u8; 10];
    ctl.read_exact(&mut rep).await.unwrap();
    let relay = format!("127.0.0.1:{}", u16::from_be_bytes([rep[8], rep[9]]));
    let u = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut pkt = vec![0, 0, 0, 1, 10, 9, 9, 9];
    pkt.extend_from_slice(&53000u16.to_be_bytes());
    pkt.extend_from_slice(b"dht");
    u.send_to(&pkt, &relay).await.unwrap();
    let mut buf = [0u8; 200];
    let (n, _) = tokio::time::timeout(Duration::from_secs(3), u.recv_from(&mut buf)).await.unwrap().unwrap();
    let body = String::from_utf8_lossy(&buf[10..n]).to_string();
    eprintln!("udp: {body}");
    assert!(body.starts_with("echo-tunnel") && body.ends_with(":dht"));
    drop(ctl);

    // no leak: a direct network next to VPN ones is not used unless allowed
    let d = e.add_link("Direct", "eth0", None).await.unwrap();
    e.update_link(&a, LinkPatch { enabled: Some(false), ..Default::default() }).unwrap();
    e.update_link(&b, LinkPatch { enabled: Some(false), ..Default::default() }).unwrap();
    assert!(socks_connect(proxy, None, 80).await.is_err(), "direct must not be used while VPN networks exist");
    assert!(socks_connect(proxy, Some(&format!("link:{d}")), 80).await.is_err(), "not even when asked for by name");

    // a VPN network whose tunnel is dead never falls back to its adapter
    let dead = std::fs::read_to_string(&c0).unwrap().replace(":51820", ":59999").replace("PrivateKey = ", "PrivateKey = ");
    let dead = {
        // a fresh key, so the duplicate check doesn't refuse it
        let mut c = ttcore::wgconf::WgConf::parse(&dead).unwrap();
        c.private_key = [9u8; 32];
        c.to_text()
    };
    let z = e.add_link("Dead", "eth0", Some(&dead)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(socks_connect(proxy, Some(&format!("link:{z}")), 80).await.is_err());
    assert!(socks_connect(proxy, None, 80).await.is_err());

    e.set_allow_direct(true).await.unwrap();
    // The supervisor can only check the direct network once direct traffic is allowed.
    tokio::time::timeout(Duration::from_secs(30), async {
        while !e.usable().iter().any(|l| l.id() == d) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }).await.expect("direct network was not checked after being allowed");
    eprintln!("no-leak checks passed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_networks_wait_their_turn() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped: set WG_TEST_CONF0/1");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-backup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // settings from 0.1.x: links without the newer fields load as balanced, unlimited
    let id_a = "00000000-0000-4000-8000-00000000000a";
    let id_b = "00000000-0000-4000-8000-00000000000b";
    std::fs::create_dir_all(dir.join("tunnels")).unwrap();
    std::fs::write(dir.join("tunnels").join(format!("{id_a}.conf")), std::fs::read_to_string(&c0).unwrap()).unwrap();
    std::fs::write(dir.join("tunnels").join(format!("{id_b}.conf")), std::fs::read_to_string(&c1).unwrap()).unwrap();
    std::fs::write(
        dir.join("settings.json"),
        format!(
            r##"{{"listen":"127.0.0.1:18104","allow_direct":false,"links":[
            {{"id":"{id_a}","name":"Main","adapter":"eth0","vpn":"{id_a}.conf","weight":1.0,"color":"#60a5fa","enabled":true}},
            {{"id":"{id_b}","name":"Spare","adapter":"eth0","vpn":"{id_b}.conf","weight":1.0,"color":"#f472b6","enabled":true}}],
            "download_dir":null,"system_wide":false,"torrent_down_limit":0,"torrent_up_limit":0,"max_active_torrents":3,"seed_ratio":null}}"##
        ),
    )
    .unwrap();
    let e = Engine::start(&dir).await.unwrap();
    assert_eq!(e.links().len(), 2, "old settings load");
    assert!(e.links().iter().all(|l| l.priority() == ttcore::link::Priority::Balanced));
    wait_up(&e, 2).await;
    let proxy = "127.0.0.1:18104";

    e.update_link(id_b, LinkPatch { priority: Some(ttcore::link::Priority::Backup), ..Default::default() }).unwrap();
    // the main network carries every new connection; the backup stands by
    for _ in 0..6 {
        assert_eq!(hello(proxy, None).await.as_deref(), Some("tunnel0"));
    }
    assert!(!e.backup_in_use());
    assert_eq!(e.auto_links().iter().map(|l| l.id()).collect::<Vec<_>>(), vec![id_a.to_string()]);
    // pinned to the backup by name: allowed (an explicit choice)
    let pinned = hello(proxy, Some(&format!("link:{id_b}"))).await;
    eprintln!("pinned: {pinned:?} {:?}", e.links().iter().map(|l| (l.name(), l.state(), l.tunnel.read().unwrap().is_some())).collect::<Vec<_>>());
    assert_eq!(pinned.as_deref(), Some("tunnel1"));

    // the main network goes away: the backup takes over, and says so
    let main = e.link(id_a).unwrap();
    let spare = e.link(id_b).unwrap();
    main.set_state(LinkState::Up); // it was working (the rig has no internet, so checks say NoInternet)
    e.update_link(id_a, LinkPatch { enabled: Some(false), ..Default::default() }).unwrap();
    for _ in 0..4 {
        assert_eq!(hello(proxy, None).await.as_deref(), Some("tunnel1"));
    }
    assert!(e.backup_in_use());

    // back on: with the backup up, the main network has to stay up a while before traffic returns
    e.update_link(id_a, LinkPatch { enabled: Some(true), ..Default::default() }).unwrap();
    wait_up(&e, 2).await;
    spare.set_state(LinkState::Up);
    main.set_state(LinkState::Up);
    assert!(!main.settled(), "it dropped a moment ago");
    assert_eq!(e.pick(&[]).map(|l| l.id()).as_deref(), Some(id_b), "still on the backup while the main one settles");
    *main.up_since.write().unwrap() = Some(std::time::Instant::now() - ttcore::link::SETTLE);
    assert_eq!(e.pick(&[]).map(|l| l.id()).as_deref(), Some(id_a), "settled: new traffic goes back to the main network");
    assert!(!e.backup_in_use());

    // both down: nothing, and no fallback to a direct network while VPN ones exist
    e.update_link(id_a, LinkPatch { enabled: Some(false), ..Default::default() }).unwrap();
    e.update_link(id_b, LinkPatch { enabled: Some(false), ..Default::default() }).unwrap();
    let d = e.add_link("Direct", "eth0", None).await.unwrap();
    e.update_link(&d, LinkPatch { priority: Some(ttcore::link::Priority::Backup), ..Default::default() }).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(e.pick(&[]).is_none(), "a direct backup stays off while VPN networks exist");
    let saved = std::fs::read_to_string(dir.join("settings.json")).unwrap();
    assert!(saved.contains("\"priority\": \"backup\""));
    let _ = std::fs::remove_dir_all(&dir);
}
