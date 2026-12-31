//! Call and game protection through two tunnels: a voice-like UDP flow on network A is noticed,
//! downloads and torrent-style ("bulk") connections move to B, browsing-shaped UDP isn't mistaken
//! for a call, and the protection lifts after the call ends. Also measures the voice flow's echo
//! time under a download with protection off and on. The difference only shows on a congested
//! line: run it with tunnel A's path shaped, e.g. on Linux
//!   tc qdisc add dev lo root handle 1: htb default 10
//!   tc class add dev lo parent 1: classid 1:10 htb rate 20gbit
//!   tc class add dev lo parent 1: classid 1:20 htb rate 40mbit ceil 40mbit
//!   tc qdisc add dev lo parent 1:20 handle 20: pfifo limit 800
//!   tc filter add dev lo parent 1: protocol ip prio 1 u32 match ip sport 51820 0xffff flowid 1:20
//! (a 40 Mbit/s downlink with a deep buffer, like a typical home router or phone hotspot).
use serde_json::json;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use ttcore::api::App;

const PROXY: &str = "127.0.0.1:18161";

async fn auth(s: &mut TcpStream, user: &str) {
    s.write_all(&[5, 1, 2]).await.unwrap();
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.unwrap();
    let mut a = vec![1, user.len() as u8];
    a.extend_from_slice(user.as_bytes());
    a.extend_from_slice(&[1, b'x']);
    s.write_all(&a).await.unwrap();
    s.read_exact(&mut r).await.unwrap();
}

/// A UDP flow through `user`'s network: `pps` packets a second of `size` bytes for `secs`, to the
/// rig's echo server. Returns the median echo time in ms.
async fn flow(user: &str, pps: u32, size: usize, secs: f64) -> f64 {
    let mut c = TcpStream::connect(PROXY).await.unwrap();
    auth(&mut c, user).await;
    c.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
    let mut rep = [0u8; 10];
    c.read_exact(&mut rep).await.unwrap();
    assert_eq!(rep[1], 0);
    let relay = std::net::SocketAddr::from(([127, 0, 0, 1], u16::from_be_bytes([rep[8], rep[9]])));
    let u = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let sent = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::<u32, Instant>::new()));
    let rtts = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let rx = {
        let (u, sent, rtts) = (u.clone(), sent.clone(), rtts.clone());
        tokio::spawn(async move {
            let mut b = [0u8; 2048];
            while let Ok((n, _)) = u.recv_from(&mut b).await {
                // header 10 + "echo-tunnelX:" + our payload, whose first 4 bytes are the sequence
                if let Some(p) = b[10..n].iter().position(|c| *c == b':') {
                    let at = 10 + p + 1;
                    if n >= at + 4 {
                        let seq = u32::from_be_bytes(b[at..at + 4].try_into().unwrap());
                        if let Some(t) = sent.lock().unwrap().remove(&seq) {
                            rtts.lock().unwrap().push(t.elapsed().as_secs_f64() * 1000.0);
                        }
                    }
                }
            }
        })
    };
    let mut tick = tokio::time::interval(Duration::from_secs_f64(1.0 / pps as f64));
    let end = Instant::now() + Duration::from_secs_f64(secs);
    let mut seq = 0u32;
    while Instant::now() < end {
        tick.tick().await;
        let mut pkt = vec![0, 0, 0, 1, 10, 9, 9, 9];
        pkt.extend_from_slice(&53000u16.to_be_bytes());
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.resize(10 + size, 7);
        sent.lock().unwrap().insert(seq, Instant::now());
        let _ = u.send_to(&pkt, relay).await;
        seq += 1;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    rx.abort();
    let mut v = rtts.lock().unwrap().clone();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if v.is_empty() { f64::NAN } else { v[v.len() / 2] }
}

async fn hello_as(user: &str) -> Option<String> {
    let mut s = TcpStream::connect(PROXY).await.ok()?;
    auth(&mut s, user).await;
    s.write_all(&[5, 1, 0, 1, 10, 9, 9, 9, 0, 80]).await.ok()?;
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep).await.ok()?;
    s.write_all(b"GET / HTTP/1.0\r\nHost: x\r\n\r\n").await.ok()?;
    let mut b = String::new();
    tokio::time::timeout(Duration::from_secs(5), s.read_to_string(&mut b)).await.ok()?.ok()?;
    b.split("hello via ").nth(1).map(|t| t.split(' ').next().unwrap().to_string())
}

async fn flagged(app: &App) -> Vec<bool> {
    app.engine.links().iter().map(|l| app.engine.realtime_on(l)).collect()
}

/// Echo time of a voice-like flow on A while a 64 MB download runs.
async fn voice_under_load(app: &App, ua: &str) -> (f64, serde_json::Value) {
    // a 64 MB file split across the networks (one at a time, so it runs during the call)
    let _ = app.call("add_download", json!({"source": "http://10.9.9.9/file.bin"})).await.unwrap();
    let v = flow(ua, 50, 160, 6.0).await;
    let s = app.call("state", json!({})).await.unwrap();
    let per = s["downloads"][0]["per_link"].clone();
    for d in s["downloads"].as_array().unwrap() {
        app.call("remove_download", json!({"id": d["id"], "deleteFiles": true})).await.unwrap();
    }
    (v, per)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn calls_are_noticed_and_bulk_moves_away() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped: set WG_TEST_CONF0/1");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-rt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("out")).unwrap();
    std::fs::write(dir.join("settings.json"), json!({"listen": PROXY, "download_dir": dir.join("out")}).to_string()).unwrap();
    let app = App::start(&dir).await.unwrap();
    let mut ids = vec![];
    for (n, c) in [("A", &c0), ("B", &c1)] {
        ids.push(app.call("add_network", json!({"name": n, "adapter": "eth0", "conf": std::fs::read_to_string(c).unwrap()})).await.unwrap()["id"].as_str().unwrap().to_string());
    }
    for _ in 0..900 {
        if app.call("state", json!({})).await.unwrap()["links"].as_array().unwrap().iter().all(|l| l["usable"] == true) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let ua = format!("link-{}", ids[0]);

    // off (the default): nothing is watched
    let calm = flow(&ua, 50, 160, 6.0).await;
    assert_eq!(flagged(&app).await, vec![false, false]);
    eprintln!("voice echo, idle: {calm:.2} ms");

    app.call("set_protect_realtime", json!({"on": true})).await.unwrap();
    // browsing- and DNS-shaped UDP isn't a call
    flow(&ua, 3, 60, 6.0).await;
    assert_eq!(flagged(&app).await, vec![false, false], "a trickle isn't a call");
    flow(&ua, 120, 1200, 6.0).await;
    assert_eq!(flagged(&app).await, vec![false, false], "big packets aren't a call");

    // a call on A: noticed within the window, while it runs
    let call = tokio::spawn({
        let ua = ua.clone();
        async move { flow(&ua, 50, 160, 9.0).await }
    });
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert_eq!(flagged(&app).await, vec![true, false], "the call on A is noticed");
    // bulk connections go to B now; normal ones still balance
    for _ in 0..6 {
        assert_eq!(hello_as("bulk").await.as_deref(), Some("tunnel1"));
    }
    call.await.unwrap();
    // it lifts ten seconds after the call ends
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert_eq!(flagged(&app).await, vec![false, false]);

    // the measurement: a voice flow on A with a download running, protection off and on
    app.call("set_protect_realtime", json!({"on": false})).await.unwrap();
    let mut off = vec![];
    let mut on = vec![];
    for _ in 0..3 {
        off.push(voice_under_load(&app, &ua).await);
    }
    app.call("set_protect_realtime", json!({"on": true})).await.unwrap();
    // the call must be noticed before the download starts for the download to avoid A
    let warm = tokio::spawn({
        let ua = ua.clone();
        async move { flow(&ua, 50, 160, 6.0).await }
    });
    warm.await.unwrap();
    for _ in 0..3 {
        on.push(voice_under_load(&app, &ua).await);
    }
    for (name, runs) in [("off", &off), ("on", &on)] {
        for (ms, per) in runs.iter() {
            eprintln!("protection {name}: voice echo {ms:.2} ms, download per network {per}");
        }
    }
    // with protection on the download never lands on A while the call runs
    for (_, per) in &on {
        assert!(per.get(&ids[0]).is_none_or(|b| b.as_u64() == Some(0)), "{per}");
    }
    app.shutdown().await;
}
