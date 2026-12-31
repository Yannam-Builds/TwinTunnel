//! Resource check under heavy downloads, not a pass/fail test. Reports CPU time per GiB moved
//! (lower is lighter), average CPU, peak and settled memory for:
//!   http    the download manager pulling a 1 GiB file over both tunnels
//!   torrent eight seeders behind the tunnels (start `--example seeders` first, TT_SEED=<dir>)
//!   conns   100 parallel streams through the SOCKS proxy, like a busy torrent or browser
//! `cargo test --release -p ttcore --test heavy -- --ignored --nocapture --test-threads 1`
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use ttcore::download::{Downloads, Status};
use ttcore::engine::Engine;

fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()))
        .unwrap_or(0)
}

fn cpu_ticks() -> u64 {
    let s = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let after = s.rsplit(')').next().unwrap_or("");
    let f: Vec<&str> = after.split_whitespace().collect();
    f.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) + f.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
}

struct Meter {
    t0: Instant,
    c0: u64,
    peak: Arc<AtomicU64>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Meter {
    fn start() -> Meter {
        let peak = Arc::new(AtomicU64::new(rss_kib()));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (p, s) = (peak.clone(), stop.clone());
        std::thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                p.fetch_max(rss_kib(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        Meter { t0: Instant::now(), c0: cpu_ticks(), peak, stop }
    }

    fn report(self, what: &str, bytes: u64) {
        self.stop.store(true, Ordering::Relaxed);
        let secs = self.t0.elapsed().as_secs_f64();
        let cpu_s = (cpu_ticks() - self.c0) as f64 / 100.0;
        let gib = bytes as f64 / (1u64 << 30) as f64;
        eprintln!(
            "{what:8} {:6.0} Mbit/s | cpu {:5.1} s/GiB, avg {:4.0}% | rss peak {:4} MiB, now {:4} MiB",
            bytes as f64 * 8.0 / secs / 1e6,
            cpu_s / gib.max(1e-9),
            cpu_s / secs * 100.0,
            self.peak.load(Ordering::Relaxed) / 1024,
            rss_kib() / 1024
        );
    }
}

async fn engine(port: u16, dl: &std::path::Path) -> (Arc<Engine>, PathBuf) {
    let (c0, c1) = (std::env::var("WG_TEST_CONF0").unwrap(), std::env::var("WG_TEST_CONF1").unwrap());
    let dir = std::env::temp_dir().join(format!("tt-heavy-{}-{port}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), format!(r#"{{"listen":"127.0.0.1:{port}","download_dir":{:?}}}"#, dl.to_str().unwrap())).unwrap();
    let e = Engine::start(&dir).await.unwrap();
    e.add_link("A", "eth0", Some(&std::fs::read_to_string(&c0).unwrap())).await.unwrap();
    e.add_link("B", "eth0", Some(&std::fs::read_to_string(&c1).unwrap())).await.unwrap();
    for _ in 0..200 {
        if e.usable().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    (e, dir)
}

async fn finish(d: &Downloads, id: &str, limit: Duration) -> u64 {
    let t0 = Instant::now();
    loop {
        let v = d.list().into_iter().find(|v| v.id == id).unwrap();
        if matches!(v.status, Status::Done | Status::Seeding) {
            return v.done;
        }
        assert!(v.status != Status::Failed, "{:?}", v.error);
        assert!(t0.elapsed() < limit, "stuck: {v:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn skip() -> bool {
    std::env::var("WG_TEST_CONF0").is_err()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn http() {
    if skip() {
        return;
    }
    let out = std::env::temp_dir().join(format!("tt-heavy-out-{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    let (e, dir) = engine(18301, &out).await;
    let d = Downloads::start(e.clone()).await.unwrap();
    eprintln!("idle     rss {} MiB", rss_kib() / 1024);
    let m = Meter::start();
    let id = d.add("http://10.9.9.9/huge.bin", vec![], None, false).await.unwrap();
    let got = finish(&d, &id, Duration::from_secs(300)).await;
    m.report("http", got);
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn torrent() {
    if skip() {
        return;
    }
    let Ok(seed) = std::env::var("TT_SEED") else {
        eprintln!("torrent: set TT_SEED to the seeders' folder");
        return;
    };
    let torrent = std::fs::read(PathBuf::from(&seed).join("payload.torrent")).unwrap();
    let out = std::env::temp_dir().join(format!("tt-heavy-tor-{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    let (e, dir) = engine(18302, &out).await;
    let d = Downloads::start(e.clone()).await.unwrap();
    let m = Meter::start();
    let id = d.add_torrent_file("payload.torrent", torrent, None, false).await.unwrap();
    let got = finish(&d, &id, Duration::from_secs(300)).await;
    m.report("torrent", got);
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(&dir);
}

async fn pull(proxy: &str, user: &str, bytes: u64) -> u64 {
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
    s.write_all(format!("GET /__down?bytes={bytes} HTTP/1.0\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
    let mut buf = vec![0u8; 16 << 10];
    let mut got = 0u64;
    loop {
        match tokio::time::timeout(Duration::from_secs(20), s.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => got += n as u64,
            _ => break,
        }
    }
    got
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn conns() {
    if skip() {
        return;
    }
    let out = std::env::temp_dir();
    let (e, dir) = engine(18303, &out).await;
    let base = rss_kib();
    let m = Meter::start();
    let jobs: Vec<_> = (0..100).map(|_| tokio::spawn(pull("127.0.0.1:18303", "bulk", 6 << 20))).collect();
    let mut got = 0;
    for j in jobs {
        got += j.await.unwrap();
    }
    let peak = m.peak.load(Ordering::Relaxed);
    m.report("conns", got);
    eprintln!("conns    {:.2} MiB more per open stream at the peak", (peak.saturating_sub(base)) as f64 / 1024.0 / 100.0);
    drop(e);
    let _ = std::fs::remove_dir_all(&dir);
}
