//! App profiles and site rules through two tunnels (the rig's DNS answers every name with
//! 10.9.9.9, whose web server says which tunnel it came through).
use serde_json::json;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use ttcore::api::App;

const PROXY: &str = "127.0.0.1:18151";

/// GET / for `host` through a SOCKS door; returns the tunnel that answered, or None if refused.
async fn via(door: &str, host: &str) -> Option<String> {
    let mut s = TcpStream::connect(door).await.ok()?;
    s.write_all(&[5, 1, 0]).await.ok()?;
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.ok()?;
    let mut req = vec![5, 1, 0, 3, host.len() as u8];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&80u16.to_be_bytes());
    s.write_all(&req).await.ok()?;
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep).await.ok()?;
    if rep[1] != 0 {
        return None;
    }
    s.write_all(format!("GET / HTTP/1.0\r\nHost: {host}\r\n\r\n").as_bytes()).await.ok()?;
    let mut b = String::new();
    tokio::time::timeout(Duration::from_secs(5), s.read_to_string(&mut b)).await.ok()?.ok()?;
    b.split("hello via ").nth(1).map(|t| t.split(' ').next().unwrap().to_string())
}

async fn all(door: &str, host: &str, n: usize) -> Vec<Option<String>> {
    let mut out = vec![];
    for _ in 0..n {
        out.push(via(door, host).await);
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn profiles_and_site_rules() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped: set WG_TEST_CONF0/1");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-routing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), json!({"listen": PROXY}).to_string()).unwrap();
    let app = App::start(&dir).await.unwrap();
    let mut ids = vec![];
    for (n, c) in [("A", &c0), ("B", &c1)] {
        ids.push(app.call("add_network", json!({"name": n, "adapter": "eth0", "conf": std::fs::read_to_string(c).unwrap()})).await.unwrap()["id"].as_str().unwrap().to_string());
    }
    let (a, b) = (ids[0].clone(), ids[1].clone());
    for _ in 0..900 {
        if app.call("state", json!({})).await.unwrap()["links"].as_array().unwrap().iter().all(|l| l["usable"] == true) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let t0 = Some("tunnel0".to_string());
    let t1 = Some("tunnel1".to_string());

    // without rules, names spread over both
    let spread = all(PROXY, "anything.test", 8).await;
    assert!(spread.contains(&t0) && spread.contains(&t1), "{spread:?}");

    // a site rule: the site and its subdomains through B, nothing else
    app.call("save_rule", json!({"host": "Video.Example.TEST.", "route": {"kind": "link", "id": b}})).await.unwrap();
    assert!(all(PROXY, "video.example.test", 4).await.iter().all(|r| *r == t1));
    assert!(all(PROXY, "cdn.video.example.test", 4).await.iter().all(|r| *r == t1));
    let other = all(PROXY, "notvideo.example.test", 8).await;
    assert!(other.contains(&t0), "label boundaries: {other:?}");
    // the more specific of two rules wins
    app.call("save_rule", json!({"host": "example.test", "route": {"kind": "link", "id": a}})).await.unwrap();
    assert!(all(PROXY, "www.example.test", 4).await.iter().all(|r| *r == t0));
    assert!(all(PROXY, "video.example.test", 4).await.iter().all(|r| *r == t1));
    // duplicates and nonsense are refused
    assert!(app.call("save_rule", json!({"host": "example.test", "route": {"kind": "link", "id": b}})).await.is_err());
    assert!(app.call("save_rule", json!({"host": "not a host", "route": {"kind": "same"}})).await.is_err());

    // a required network that's paused: refused at once, no other network instead
    app.call("update_network", json!({"id": b, "enabled": false})).await.unwrap();
    let t = std::time::Instant::now();
    assert_eq!(via(PROXY, "video.example.test").await, None);
    assert!(t.elapsed() < Duration::from_secs(2), "fails promptly");
    // ...unless the rule allows falling back
    let s = app.call("state", json!({})).await.unwrap();
    let rule = s["rules"].as_array().unwrap().iter().find(|r| r["host"] == "video.example.test").unwrap()["id"].as_str().unwrap().to_string();
    app.call("save_rule", json!({"id": rule, "host": "video.example.test", "route": {"kind": "link", "id": b, "fallback": true}})).await.unwrap();
    assert_eq!(via(PROXY, "video.example.test").await, t0);
    app.call("update_network", json!({"id": b, "enabled": true})).await.unwrap();
    for _ in 0..900 {
        if app.call("state", json!({})).await.unwrap()["links"][1]["usable"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // same exit: every connection to the site leaves through whichever network it first used
    app.call("save_rule", json!({"host": "bank.test", "route": {"kind": "same"}})).await.unwrap();
    let (first, login) = tokio::join!(via(PROXY, "bank.test"), via(PROXY, "login.bank.test"));
    assert!(first.is_some());
    assert_eq!(first, login, "simultaneous first connections share an exit");
    assert!(all(PROXY, "login.bank.test", 8).await.iter().all(|r| *r == first), "same exit");

    // an app profile: its own door, its own network, rules don't override it
    let p = app.call("save_profile", json!({"name": "Game", "route": {"kind": "link", "id": a}})).await.unwrap()["id"].as_str().unwrap().to_string();
    let s = app.call("state", json!({})).await.unwrap();
    let prof = s["profiles"].as_array().unwrap().iter().find(|x| x["id"] == p).unwrap().clone();
    assert_eq!(prof["listening"], true, "{prof}");
    let door = format!("127.0.0.1:{}", prof["port"]);
    assert!(all(&door, "anything.test", 6).await.iter().all(|r| *r == t0));
    assert!(all(&door, "video.example.test", 3).await.iter().all(|r| *r == t0), "the profile's route wins over site rules");
    // an Auto profile follows the site rules
    let q = app.call("save_profile", json!({"name": "Browser", "route": {"kind": "auto"}})).await.unwrap()["id"].as_str().unwrap().to_string();
    let s = app.call("state", json!({})).await.unwrap();
    let door2 = format!("127.0.0.1:{}", s["profiles"].as_array().unwrap().iter().find(|x| x["id"] == q).unwrap()["port"]);
    assert!(all(&door2, "video.example.test", 3).await.iter().all(|r| *r == t1));
    // the profile's network paused: its door refuses, says why, and nothing leaks elsewhere
    app.call("update_network", json!({"id": a, "enabled": false})).await.unwrap();
    assert_eq!(via(&door, "anything.test").await, None);
    let s = app.call("state", json!({})).await.unwrap();
    let err = s["profiles"].as_array().unwrap().iter().find(|x| x["id"] == p).unwrap()["error"].as_str().unwrap_or("").to_string();
    assert!(err.contains("paused"), "{err}");
    // the door survives a reconnect of its network and keeps its route
    app.call("update_network", json!({"id": a, "enabled": true})).await.unwrap();
    for _ in 0..900 {
        if app.call("state", json!({})).await.unwrap()["links"][0]["usable"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(all(&door, "anything.test", 4).await.iter().all(|r| *r == t0));
    // removed: the door closes
    app.call("remove_profile", json!({"id": p})).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await; // the door's task ends at its next poll
    assert!(TcpStream::connect(&door).await.is_err());
    // a taken port is refused at once
    assert!(app.call("save_profile", json!({"name": "X", "port": 18151, "route": {"kind": "auto"}})).await.is_err());
    app.shutdown().await;
}
