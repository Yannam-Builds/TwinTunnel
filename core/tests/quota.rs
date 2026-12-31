//! Data budgets against two real tunnels on one uplink (both rig profiles go out through eth0, so
//! they share one budget): cut-off, no traffic after it, pinned and automatic routes refused,
//! raising the limit, manual pause surviving a reset, restart, and unreadable usage records.
use serde_json::json;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use ttcore::api::App;

const PROXY: &str = "127.0.0.1:18101";

async fn socks(proxy: &str, user: Option<&str>, port: u16) -> std::io::Result<TcpStream> {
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

/// Downloads through `user`'s network until the connection ends; returns bytes read.
async fn drain(user: &str) -> u64 {
    let Ok(mut s) = socks(PROXY, Some(user), 80).await else { return 0 };
    let _ = s.write_all(b"GET /big HTTP/1.0\r\nHost: x\r\n\r\n").await;
    let mut buf = vec![0u8; 64 << 10];
    let mut n = 0;
    while let Ok(Ok(k)) = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf)).await {
        if k == 0 {
            break;
        }
        n += k as u64;
    }
    n
}

/// UDP echo traffic through an association, for as long as it lasts.
async fn udp_flood(user: &str, stop: Instant) -> u64 {
    let Ok(mut c) = TcpStream::connect(PROXY).await else { return 0 };
    let _ = c.write_all(&[5, 1, 2]).await;
    let mut r = [0u8; 2];
    let _ = c.read_exact(&mut r).await;
    let mut a = vec![1, user.len() as u8];
    a.extend_from_slice(user.as_bytes());
    a.extend_from_slice(&[1, b'x']);
    let _ = c.write_all(&a).await;
    let _ = c.read_exact(&mut r).await;
    let _ = c.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await;
    let mut rep = [0u8; 10];
    if c.read_exact(&mut rep).await.is_err() || rep[1] != 0 {
        return 0;
    }
    let relay = std::net::SocketAddr::from(([127, 0, 0, 1], u16::from_be_bytes([rep[8], rep[9]])));
    let u = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut pkt = vec![0, 0, 0, 1, 10, 9, 9, 9];
    pkt.extend_from_slice(&53000u16.to_be_bytes());
    pkt.extend_from_slice(&[7u8; 1000]);
    let mut got = 0;
    let mut buf = [0u8; 2048];
    while Instant::now() < stop {
        let _ = u.send_to(&pkt, relay).await;
        if let Ok(Ok((n, _))) = tokio::time::timeout(Duration::from_millis(50), u.recv_from(&mut buf)).await {
            got += n as u64;
        }
    }
    got
}

async fn state(app: &App) -> serde_json::Value {
    app.call("state", json!({})).await.unwrap()
}

async fn wait_for(app: &App, what: &str, f: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    // the rig has no DNS: each health check waits out its timeouts, one network after another
    for _ in 0..900 {
        let s = state(app).await;
        if f(&s) {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {what}: {}", state(app).await["links"]);
}

fn kinds(s: &serde_json::Value) -> Vec<String> {
    s["links"].as_array().unwrap().iter().map(|l| l["state"]["kind"].as_str().unwrap().to_string()).collect()
}

async fn stop(app: &App) {
    app.shutdown().await;
    for l in app.engine.links() {
        if let Some(t) = l.tunnel.write().unwrap().take() {
            t.shutdown();
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn budget_cuts_off_and_recovers() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped: set WG_TEST_CONF0/1");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-quota-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), format!(r#"{{"listen":"{PROXY}"}}"#)).unwrap();
    let app = App::start(&dir).await.unwrap();
    let a = app.call("add_network", json!({"name":"A","adapter":"eth0","conf":std::fs::read_to_string(&c0).unwrap()})).await.unwrap()["id"].as_str().unwrap().to_string();
    let b = app.call("add_network", json!({"name":"B","adapter":"eth0","conf":std::fs::read_to_string(&c1).unwrap()})).await.unwrap()["id"].as_str().unwrap().to_string();
    wait_for(&app, "both up", |s| s["links"].as_array().unwrap().iter().all(|l| l["usable"] == true)).await;

    // 40 MB, set through A: B is on the same uplink, so it shares it
    app.call("set_budget", json!({"id": a, "limitGb": 0.04, "resetDay": 1})).await.unwrap();
    let s = state(&app).await;
    assert_eq!(s["links"][0]["budget"]["limit"], 40_000_000u64);
    assert_eq!(s["links"][1]["budget"]["limit"], 40_000_000u64, "profiles on one uplink share the budget");
    assert_eq!(s["links"][0]["budget"]["shared"], 2);

    // TCP on both networks and UDP at once, running into the limit
    let stop_at = Instant::now() + Duration::from_secs(20);
    let (ua, ub) = (format!("link-{a}"), format!("link-{b}"));
    let (n1, n2, nu) = tokio::join!(drain(&ua), drain(&ub), udp_flood(&ua, stop_at.min(Instant::now() + Duration::from_secs(8))));
    eprintln!("read before the cut: {n1} + {n2} bytes TCP, {nu} UDP");
    let s = wait_for(&app, "cut-off", |s| kinds(s).iter().all(|k| k == "capped")).await;
    let used_at_cut = s["links"][0]["budget"]["used"].as_u64().unwrap();
    assert!(s["links"][0]["budget"]["blocked"] == true);
    assert!(n1 + n2 < 40_000_000, "connections were cut at the limit ({} bytes)", n1 + n2);
    eprintln!("used at cut-off: {used_at_cut}");

    // nothing goes out afterwards: only what was already in flight may still arrive
    tokio::time::sleep(Duration::from_secs(2)).await;
    let settled = state(&app).await["links"][0]["budget"]["used"].as_u64().unwrap();
    let wire: Vec<u64> = app.engine.links().iter().map(|l| l.wire_bytes()).collect();
    tokio::time::sleep(Duration::from_secs(6)).await;
    let later = state(&app).await["links"][0]["budget"]["used"].as_u64().unwrap();
    assert_eq!(later, settled, "no traffic after the cut-off");
    assert!(settled - used_at_cut < 4_000_000, "in-flight data after the cut: {} bytes", settled - used_at_cut);
    eprintln!("arrived after the cut: {} bytes", settled - used_at_cut);
    assert!(app.engine.links().iter().all(|l| l.tunnel.read().unwrap().is_none()), "tunnels are down: {wire:?}");

    // pinned and automatic routes are refused, and nothing falls back elsewhere
    assert!(socks(PROXY, Some(&ua), 80).await.is_err());
    assert!(socks(PROXY, None, 80).await.is_err());

    // raising the limit brings both back, with usage kept
    app.call("set_budget", json!({"id": b, "limitGb": 1.0, "resetDay": 1})).await.unwrap();
    let s = wait_for(&app, "back up", |s| s["links"].as_array().unwrap().iter().all(|l| l["usable"] == true)).await;
    assert!(s["links"][0]["budget"]["used"].as_u64().unwrap() >= settled);
    assert!(socks(PROXY, Some(&ua), 80).await.is_ok());

    // cut again, pause B by hand, reset: A comes back, B stays paused
    app.call("set_budget", json!({"id": a, "limitGb": 0.04, "resetDay": 1})).await.unwrap();
    wait_for(&app, "capped again", |s| kinds(s).iter().all(|k| k == "capped")).await;
    app.call("update_network", json!({"id": b, "enabled": false})).await.unwrap();
    app.call("reset_budget", json!({"id": a})).await.unwrap();
    let s = wait_for(&app, "A back", |s| s["links"][0]["usable"] == true).await;
    assert_eq!(s["links"][1]["state"]["kind"], "paused");
    assert!(s["links"][0]["budget"]["used"].as_u64().unwrap() < 1_000_000);

    // usage survives a restart (never less than counted)
    let n = drain(&ua).await;
    assert!(n > 0);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let before = app.engine.quotas.find(app.engine.links()[0].allowance().unwrap().key.as_str()).unwrap().used();
    // a crash: no clean save
    for l in app.engine.links() {
        if let Some(t) = l.tunnel.write().unwrap().take() {
            t.shutdown();
        }
    }
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("usage.json")).unwrap()).unwrap();
    let on_disk = saved["entries"].as_object().unwrap().values().next().unwrap()["used"].as_u64().unwrap();
    assert!(on_disk >= before, "saved usage {on_disk} is ahead of real usage {before}");
    // a clean exit saves the exact number
    stop(&app).await;
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("usage.json")).unwrap()).unwrap();
    let exact = saved["entries"].as_object().unwrap().values().next().unwrap()["used"].as_u64().unwrap();
    eprintln!("before {before}, crash-safe save {on_disk}, exact {exact}");
    assert!(exact >= before && exact < before + 1_000_000);
    drop(app);

    // unreadable usage records: a network with a limit stays blocked until its usage is reset
    std::fs::write(dir.join("usage.json"), b"{ not json").unwrap();
    std::fs::write(dir.join("usage.json.bak"), b"also broken").unwrap();
    let settings = std::fs::read_to_string(dir.join("settings.json")).unwrap().replace(PROXY, "127.0.0.1:18102");
    std::fs::write(dir.join("settings.json"), settings).unwrap();
    let app = App::start(&dir).await.unwrap();
    let s = wait_for(&app, "blocked by unreadable records", |s| s["links"][0]["state"]["kind"] == "capped").await;
    assert_eq!(s["links"][0]["budget"]["broken"], true);
    app.call("reset_budget", json!({"id": a})).await.unwrap();
    wait_for(&app, "unblocked", |s| s["links"][0]["usable"] == true).await;
    stop(&app).await;
}
