//! Per-network speed limits and Slow mode through a real tunnel: several flows share one limit,
//! upload and download are separate, a change applies to open connections, and no limit means
//! full speed.
use serde_json::json;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use ttcore::api::App;

const PROXY: &str = "127.0.0.1:18141";

async fn socks(user: &str) -> TcpStream {
    let mut s = TcpStream::connect(PROXY).await.unwrap();
    s.write_all(&[5, 1, 2]).await.unwrap();
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.unwrap();
    let mut a = vec![1, user.len() as u8];
    a.extend_from_slice(user.as_bytes());
    a.extend_from_slice(&[1, b'x']);
    s.write_all(&a).await.unwrap();
    s.read_exact(&mut r).await.unwrap();
    s.write_all(&[5, 1, 0, 1, 10, 9, 9, 9, 0, 80]).await.unwrap();
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep).await.unwrap();
    assert_eq!(rep[1], 0);
    s
}

/// Bytes downloaded through `user` over `secs` seconds with `flows` connections at once.
async fn down(user: &str, flows: usize, secs: f64) -> f64 {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    let jobs: Vec<_> = (0..flows)
        .map(|_| {
            let user = user.to_string();
            tokio::spawn(async move {
                let mut s = socks(&user).await;
                s.write_all(b"GET /__down?bytes=2000000000 HTTP/1.0\r\nHost: x\r\n\r\n").await.unwrap();
                let mut buf = vec![0u8; 64 << 10];
                let mut n = 0u64;
                while Instant::now() < end {
                    match tokio::time::timeout_at(end.into(), s.read(&mut buf)).await {
                        Ok(Ok(k)) if k > 0 => n += k as u64,
                        _ => break,
                    }
                }
                n
            })
        })
        .collect();
    let mut total = 0;
    for j in jobs {
        total += j.await.unwrap();
    }
    total as f64 / secs
}

/// Bytes uploaded through `user` in `secs` seconds.
async fn up(user: &str, secs: f64) -> f64 {
    let mut s = socks(user).await;
    s.write_all(b"POST /__up HTTP/1.1\r\nHost: x\r\nContent-Length: 2000000000\r\n\r\n").await.unwrap();
    let buf = vec![0u8; 64 << 10];
    let end = Instant::now() + Duration::from_secs_f64(secs);
    let mut n = 0u64;
    while Instant::now() < end {
        match tokio::time::timeout_at(end.into(), s.write_all(&buf)).await {
            Ok(Ok(())) => n += buf.len() as u64,
            _ => break,
        }
    }
    n as f64 / secs
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn limits_hold_across_flows() {
    let Ok(c0) = std::env::var("WG_TEST_CONF0") else {
        eprintln!("skipped: set WG_TEST_CONF0");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-rate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("out")).unwrap();
    std::fs::write(dir.join("settings.json"), json!({"listen": PROXY, "download_dir": dir.join("out")}).to_string()).unwrap();
    let app = App::start(&dir).await.unwrap();
    let a = app.call("add_network", json!({"name": "A", "adapter": "eth0", "conf": std::fs::read_to_string(&c0).unwrap()})).await.unwrap()["id"].as_str().unwrap().to_string();
    for _ in 0..900 {
        if app.call("state", json!({})).await.unwrap()["links"][0]["usable"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let user = format!("link-{a}");

    let free = down(&user, 4, 3.0).await;
    eprintln!("no limit: {:.0} Mbit/s", free * 8.0 / 1e6);
    assert!(free > 6e6, "unlimited isn't throttled");

    // 20 Mbit/s down shared by four flows; upload unaffected
    app.call("update_network", json!({"id": a, "downMbps": 20})).await.unwrap();
    let limited = down(&user, 4, 4.0).await;
    let free_up = up(&user, 3.0).await;
    eprintln!("20 Mbit/s down limit: {:.1} Mbit/s over 4 flows; upload {:.0} Mbit/s", limited * 8.0 / 1e6, free_up * 8.0 / 1e6);
    assert!(limited * 8.0 / 1e6 < 23.0 && limited * 8.0 / 1e6 > 14.0, "{limited}");
    assert!(free_up * 8.0 / 1e6 > 40.0, "the download limit doesn't touch upload");

    // 10 Mbit/s up, measured where it leaves for the network (local socket buffers would flatter
    // a measurement at the sending app)
    app.call("update_network", json!({"id": a, "upMbps": 10})).await.unwrap();
    let sent0 = app.call("state", json!({})).await.unwrap()["links"][0]["upTotal"].as_u64().unwrap();
    let t = Instant::now();
    let _ = up(&user, 4.0).await;
    let sent = app.call("state", json!({})).await.unwrap()["links"][0]["upTotal"].as_u64().unwrap() - sent0;
    let limited_up = sent as f64 / t.elapsed().as_secs_f64();
    eprintln!("10 Mbit/s up limit: {:.1} Mbit/s", limited_up * 8.0 / 1e6);
    assert!(limited_up * 8.0 / 1e6 < 11.5 && limited_up * 8.0 / 1e6 > 7.0, "{limited_up}");

    // a change applies to an open connection: raise it mid-stream
    let jobs = tokio::spawn({
        let user = user.clone();
        async move { down(&user, 1, 6.0).await }
    });
    tokio::time::sleep(Duration::from_secs(2)).await;
    app.call("update_network", json!({"id": a, "downMbps": 0, "upMbps": 0})).await.unwrap();
    let mixed = jobs.await.unwrap();
    eprintln!("limit lifted mid-stream: {:.0} Mbit/s average", mixed * 8.0 / 1e6);
    assert!(mixed * 8.0 / 1e6 > 40.0, "lifting the limit sped the open connection up");

    // Slow mode: link downloads stay near its limit (2 MB/s here)
    app.call("set_slow_mode", json!({"on": true, "limit": 2_000_000})).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await; // applied on the downloads' next tick
    let id = app.call("add_download", json!({"source": "http://10.9.9.9/file.bin"})).await.unwrap()["id"].as_str().unwrap().to_string();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let s = app.call("state", json!({})).await.unwrap();
    let d = s["downloads"].as_array().unwrap().iter().find(|d| d["id"] == id).unwrap().clone();
    let got = d["done"].as_u64().unwrap();
    eprintln!("slow mode: {} MB in 5 s", got / 1_000_000);
    assert!(got < 16_000_000 && got > 4_000_000, "{got}");
    app.call("set_slow_mode", json!({"on": false})).await.unwrap();
    for _ in 0..300 {
        let s = app.call("state", json!({})).await.unwrap();
        if s["downloads"][0]["status"] == "done" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(app.call("state", json!({})).await.unwrap()["downloads"][0]["status"], "done", "full speed again once off");
    app.shutdown().await;
}
