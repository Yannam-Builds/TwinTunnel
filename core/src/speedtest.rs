//! Speed test: latency, download and upload of every usable network at the same time, each through
//! its own tunnel, against Cloudflare's speed-test servers. The UI polls `status()`.
//!
//! Each network gets its own HTTP client whose proxy is the engine's SOCKS door with the username
//! "link-<id>", so every byte goes through that network only.

use crate::engine::Engine;
use crate::link::LinkState;
use anyhow::{anyhow, Result};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The test server. TT_SPEEDTEST_BASE replaces it in tests (rig/fakevpn serves the same paths).
fn base() -> String {
    std::env::var("TT_SPEEDTEST_BASE").unwrap_or_else(|_| "https://speed.cloudflare.com".into())
}
/// Parallel connections per network: one stream rarely fills a fast line.
const STREAMS: usize = 4;
const PHASE: Duration = Duration::from_secs(8);
/// Bytes from the first stretch don't count: TCP is still speeding up.
const WARMUP: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Idle,
    Ping,
    Download,
    Upload,
    Done,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LinkResult {
    pub id: String,
    pub name: String,
    pub color: String,
    pub vpn: bool,
    pub provider: String,
    pub ping_ms: Option<u64>,
    /// bytes per second: live while its phase runs, the average once it's over
    pub down: u64,
    pub up: u64,
    pub down_bytes: u64,
    pub up_bytes: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: Phase,
    pub running: bool,
    /// 0..1 through the whole test
    pub progress: f64,
    pub links: Vec<LinkResult>,
    /// combined speed, one sample every 250 ms of the running phase (for the chart)
    pub samples: Vec<u64>,
    pub finished_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct SpeedTest {
    status: Mutex<Status>,
}

impl SpeedTest {
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Starts a test of every usable network (or only `only`). Errors if one is already running.
    pub fn start(self: &Arc<Self>, engine: Arc<Engine>, only: Option<String>) -> Result<()> {
        let links: Vec<_> = engine
            .links()
            .into_iter()
            .filter(|l| matches!(l.state(), LinkState::Up | LinkState::NoInternet))
            .filter(|l| only.as_ref().is_none_or(|o| *o == l.id()))
            .collect();
        if links.is_empty() {
            return Err(anyhow!("no network is up to test"));
        }
        {
            let mut s = self.status.lock().unwrap();
            if s.running {
                return Err(anyhow!("a speed test is already running"));
            }
            *s = Status {
                phase: Phase::Ping,
                running: true,
                links: links
                    .iter()
                    .map(|l| {
                        let cfg = l.cfg.read().unwrap();
                        LinkResult {
                            id: cfg.id.clone(),
                            name: cfg.name.clone(),
                            color: cfg.color.clone(),
                            vpn: cfg.vpn.is_some(),
                            provider: l.provider.read().unwrap().clone(),
                            ..Default::default()
                        }
                    })
                    .collect(),
                ..Default::default()
            };
        }
        let me = self.clone();
        let listen = engine.settings().listen;
        tokio::spawn(async move {
            let ids: Vec<String> = links.iter().map(|l| l.id()).collect();
            let r = me.run(&listen, &ids).await;
            let mut s = me.status.lock().unwrap();
            s.running = false;
            s.phase = Phase::Done;
            s.progress = 1.0;
            s.finished_at = Some(chrono::Utc::now().timestamp_millis());
            if let Err(e) = r {
                s.error = Some(format!("{e:#}"));
            }
        });
        Ok(())
    }

    async fn run(&self, listen: &str, ids: &[String]) -> Result<()> {
        let clients: Vec<reqwest::Client> = ids
            .iter()
            .map(|id| {
                reqwest::Client::builder()
                    .proxy(reqwest::Proxy::all(format!("socks5h://link-{id}:x@{listen}"))?)
                    .user_agent("TwinTunnel speed test")
                    .connect_timeout(Duration::from_secs(10))
                    .build()
                    .map_err(Into::into)
            })
            .collect::<Result<_>>()?;

        // latency: the quickest of a few tiny requests on a warm connection
        let pings = futures_util::future::join_all(clients.iter().map(ping)).await;
        {
            let mut s = self.status.lock().unwrap();
            for (l, p) in s.links.iter_mut().zip(pings) {
                match p {
                    Ok(ms) => l.ping_ms = Some(ms),
                    Err(e) => l.error = Some(format!("{e:#}")),
                }
            }
            s.progress = 0.08;
        }
        let ok: Vec<bool> = self.status.lock().unwrap().links.iter().map(|l| l.error.is_none()).collect();
        if !ok.iter().any(|x| *x) {
            return Err(anyhow!("none of the networks reached the speed-test server"));
        }
        self.phase(Phase::Download, &clients, &ok).await;
        self.phase(Phase::Upload, &clients, &ok).await;
        Ok(())
    }

    /// Runs one direction on every network at once and keeps the live numbers up to date.
    async fn phase(&self, phase: Phase, clients: &[reqwest::Client], ok: &[bool]) {
        {
            let mut s = self.status.lock().unwrap();
            s.phase = phase;
            s.samples.clear();
        }
        let counters: Vec<Arc<AtomicU64>> = clients.iter().map(|_| Arc::new(AtomicU64::new(0))).collect();
        let start = Instant::now();
        let deadline = start + PHASE;
        let mut workers = vec![];
        for (i, c) in clients.iter().enumerate() {
            if !ok[i] {
                continue;
            }
            for _ in 0..STREAMS {
                let (c, n) = (c.clone(), counters[i].clone());
                workers.push(tokio::spawn(async move {
                    let r = match phase {
                        Phase::Download => download(&c, &n, deadline).await,
                        _ => upload(&c, &n, deadline).await,
                    };
                    if let Err(e) = r {
                        tracing::debug!("speed test stream: {e:#}");
                    }
                }));
            }
        }
        let base_progress = if phase == Phase::Download { 0.08 } else { 0.54 };
        let mut at_warmup: Vec<u64> = vec![0; clients.len()];
        let mut window: Vec<(Instant, Vec<u64>)> = vec![];
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        while Instant::now() < deadline {
            tick.tick().await;
            let now = Instant::now();
            let bytes: Vec<u64> = counters.iter().map(|c| c.load(Ordering::Relaxed)).collect();
            if now - start < WARMUP {
                at_warmup = bytes.clone();
            }
            window.push((now, bytes.clone()));
            window.retain(|(t, _)| now - *t <= Duration::from_millis(1250));
            let (t0, b0) = &window[0];
            let dt = (now - *t0).as_secs_f64().max(0.25);
            let mut s = self.status.lock().unwrap();
            let mut total = 0u64;
            for (i, l) in s.links.iter_mut().enumerate() {
                let rate = ((bytes[i] - b0[i]) as f64 / dt) as u64;
                total += rate;
                match phase {
                    Phase::Download => (l.down, l.down_bytes) = (rate, bytes[i]),
                    _ => (l.up, l.up_bytes) = (rate, bytes[i]),
                }
            }
            s.samples.push(total);
            s.progress = base_progress + 0.46 * ((now - start).as_secs_f64() / PHASE.as_secs_f64()).min(1.0);
        }
        for w in workers {
            w.abort();
        }
        // the result is the average after the warm-up, not the last second
        let span = (PHASE - WARMUP).as_secs_f64();
        let mut s = self.status.lock().unwrap();
        for (i, l) in s.links.iter_mut().enumerate() {
            let b = counters[i].load(Ordering::Relaxed);
            let avg = (b.saturating_sub(at_warmup[i]) as f64 / span) as u64;
            match phase {
                Phase::Download => (l.down, l.down_bytes) = (avg, b),
                _ => (l.up, l.up_bytes) = (avg, b),
            }
        }
    }
}

async fn ping(c: &reqwest::Client) -> Result<u64> {
    let mut best = u64::MAX;
    for i in 0..4 {
        let t = Instant::now();
        tokio::time::timeout(Duration::from_secs(10), c.get(format!("{}/__down?bytes=0", base())).send())
            .await
            .map_err(|_| anyhow!("the speed-test server didn't answer"))??
            .error_for_status()?
            .bytes()
            .await?;
        // the first one also sets up the connection and TLS: not latency
        if i > 0 {
            best = best.min(t.elapsed().as_millis() as u64);
        }
    }
    Ok(best)
}

async fn download(c: &reqwest::Client, n: &AtomicU64, deadline: Instant) -> Result<()> {
    while Instant::now() < deadline {
        let mut r = c.get(format!("{}/__down?bytes=25000000", base())).send().await?.error_for_status()?;
        while let Some(chunk) = tokio::time::timeout_at(deadline.into(), r.chunk()).await.ok().transpose()?.flatten() {
            n.fetch_add(chunk.len() as u64, Ordering::Relaxed);
        }
    }
    Ok(())
}

async fn upload(c: &reqwest::Client, n: &Arc<AtomicU64>, deadline: Instant) -> Result<()> {
    const CHUNK: usize = 64 << 10;
    // one request at a time, its body fed until the deadline (or 25 MB, then a new request)
    while Instant::now() < deadline {
        let n2 = n.clone();
        let zeros = bytes::Bytes::from(vec![0u8; CHUNK]);
        let body = futures_util::stream::unfold(0usize, move |sent| {
            let (n2, zeros) = (n2.clone(), zeros.clone());
            async move {
                if Instant::now() >= deadline || sent >= 25_000_000 {
                    return None;
                }
                n2.fetch_add(CHUNK as u64, Ordering::Relaxed);
                Some((Ok::<_, std::io::Error>(zeros), sent + CHUNK))
            }
        });
        let _ = tokio::time::timeout_at(deadline.into(), c.post(format!("{}/__up", base())).body(reqwest::Body::wrap_stream(body)).send()).await;
    }
    Ok(())
}
