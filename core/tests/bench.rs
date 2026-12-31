//! Resource check for reviews, not a pass/fail test: idle and busy CPU, memory and throughput of
//! the engine with two tunnels on the rig. Run with `cargo test --release -p ttcore --test bench
//! -- --ignored --nocapture` and compare numbers between builds on the same machine.
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use ttcore::engine::Engine;
use ttcore::link::LinkState;

fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()))
        .unwrap_or(0)
}

/// utime + stime of this process, in clock ticks (100 per second).
fn cpu_ticks() -> u64 {
    let s = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let after = s.rsplit(')').next().unwrap_or("");
    let f: Vec<&str> = after.split_whitespace().collect();
    f.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) + f.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
}

async fn pull(proxy: &str, user: &str, secs: u64) -> u64 {
    let Ok(mut s) = TcpStream::connect(proxy).await else { return 0 };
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
    s.write_all(b"GET /__down?bytes=2000000000 HTTP/1.0\r\nHost: x\r\n\r\n").await.unwrap();
    let mut buf = vec![0u8; 64 << 10];
    let mut got = 0u64;
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        match tokio::time::timeout(Duration::from_secs(2), s.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => got += n as u64,
            _ => break,
        }
    }
    got
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn resources() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), r#"{"listen":"127.0.0.1:18097"}"#).unwrap();
    let e = Engine::start(&dir).await.unwrap();
    let a = e.add_link("A", "eth0", Some(&std::fs::read_to_string(&c0).unwrap())).await.unwrap();
    let b = e.add_link("B", "eth0", Some(&std::fs::read_to_string(&c1).unwrap())).await.unwrap();
    for _ in 0..200 {
        if e.links().iter().all(|l| matches!(l.state(), LinkState::Up | LinkState::NoInternet)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    for round in 1..=3 {
        // idle
        let (t0, c0) = (Instant::now(), cpu_ticks());
        let wire0: u64 = e.links().iter().map(|l| l.wire_bytes()).sum();
        tokio::time::sleep(Duration::from_secs(10)).await;
        let idle_cpu = (cpu_ticks() - c0) as f64 / t0.elapsed().as_secs_f64();
        let idle_wire: u64 = e.links().iter().map(|l| l.wire_bytes()).sum::<u64>() - wire0;
        let idle_rss = rss_kib();
        // busy: one stream through each tunnel
        let (t1, c1) = (Instant::now(), cpu_ticks());
        let mut peak = 0;
        let jobs = tokio::spawn({
            let (a, b) = (a.clone(), b.clone());
            async move {
                let (ua, ub) = (format!("link-{a}"), format!("link-{b}"));
                let (x, y) = tokio::join!(pull("127.0.0.1:18097", &ua, 10), pull("127.0.0.1:18097", &ub, 10));
                x + y
            }
        });
        while !jobs.is_finished() {
            peak = peak.max(rss_kib());
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let got = jobs.await.unwrap();
        let secs = t1.elapsed().as_secs_f64();
        let busy_cpu = (cpu_ticks() - c1) as f64 / secs;
        eprintln!(
            "round {round}: idle cpu {idle_cpu:.1}% rss {} MiB wire {idle_wire} B/10s | busy {:.0} Mbit/s cpu {busy_cpu:.0}% peak rss {} MiB",
            idle_rss / 1024,
            got as f64 * 8.0 / secs / 1e6,
            peak / 1024
        );
    }
}
