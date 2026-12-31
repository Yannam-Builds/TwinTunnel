//! Runs against a real WireGuard server: WG_TEST_CONF=path WG_TEST_IFACE=eth0 cargo test --test tunnel
//! The server (tttest/fakevpn) serves HTTP on 10.9.9.9:80 (/big = 200 MB) and UDP echo on :53000.
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use ttcore::{pin::Pin, wg::Tunnel, wgconf::WgConf};

async fn tunnel() -> Option<Tunnel> {
    let path = std::env::var("WG_TEST_CONF").ok()?;
    let iface = std::env::var("WG_TEST_IFACE").unwrap_or("eth0".into());
    let index = std::fs::read_to_string(format!("/sys/class/net/{iface}/ifindex")).unwrap().trim().parse().unwrap();
    let conf = WgConf::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    let pin = Pin { index, name: iface };
    let ep = ttcore::wg::resolve_endpoint(&conf.endpoint, &pin).await.unwrap();
    let t = Tunnel::start("test", &conf, ep, &pin, None).await.unwrap();
    t.wait_ready(Duration::from_secs(5)).await.unwrap();
    Some(t)
}

async fn get(t: &Tunnel, path: &str) -> Vec<u8> {
    let mut s = t.connect("10.9.9.9:80".parse().unwrap()).await.unwrap();
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
    s.shutdown().await.unwrap(); // half-close, as relays do
    let mut body = vec![];
    s.read_to_end(&mut body).await.unwrap();
    body
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_end_to_end() {
    let Some(t) = tunnel().await else { eprintln!("skipped: set WG_TEST_CONF"); return };
    eprintln!("ready");
    let body = get(&t, "/").await;
    eprintln!("get ok");
    assert!(String::from_utf8_lossy(&body).contains("hello via tunnel"), "{:?}", String::from_utf8_lossy(&body));

    // UDP through the tunnel
    let u = t.udp(false).unwrap();
    u.send_to(b"ping", "10.9.9.9:53000".parse().unwrap()).await.unwrap();
    let mut buf = [0u8; 100];
    let (n, _) = tokio::time::timeout(Duration::from_secs(3), u.recv_from(&mut buf)).await.unwrap().unwrap();
    assert_eq!(&buf[..n], b"echo-tunnel1:ping");
    eprintln!("udp ok");

    // many connections at once, like a torrent swarm
    let mut tasks = vec![];
    for _ in 0..40 {
        let t = t.clone();
        tasks.push(tokio::spawn(async move { get(&t, "/").await.len() }));
    }
    for task in tasks {
        assert!(task.await.unwrap() > 20);
    }

    eprintln!("parallel ok");
    // throughput: read 30 MB from one stream
    let mut s = t.connect("10.9.9.9:80".parse().unwrap()).await.unwrap();
    s.write_all(b"GET /big HTTP/1.0\r\nHost: x\r\n\r\n").await.unwrap();
    let start = Instant::now();
    let mut got = 0usize;
    let mut buf = vec![0u8; 64 << 10];
    while got < 30 << 20 {
        let n = s.read(&mut buf).await.unwrap();
        assert!(n > 0);
        got += n;
    }
    let secs = start.elapsed().as_secs_f64();
    eprintln!("single stream: {:.1} MB/s", got as f64 / secs / 1e6);
    assert!(t.healthy());
}
