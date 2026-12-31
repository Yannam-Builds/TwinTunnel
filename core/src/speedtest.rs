//! Speed test: latency, download and upload of every usable network at the same time, each through
//! its own tunnel, against Cloudflare's speed-test servers. The UI polls `status()`.
//!
//! Each network gets its own HTTP client whose proxy is the engine's SOCKS door with the username
//! "link-<id>", so every byte goes through that network only.

use crate::engine::Engine;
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
    /// Couldn't test at all (no answer to the latency check).
    pub error: Option<String>,
    /// A direction that failed, as opposed to one that measured 0.
    pub down_error: Option<String>,
    pub up_error: Option<String>,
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
    /// Elapsed milliseconds from the start of the phase, paired with `samples`.
    pub sample_times_ms: Vec<u64>,
    /// Download samples retained once the upload phase begins.
    pub download_samples: Vec<u64>,
    pub download_times_ms: Vec<u64>,
    pub sample_phase: Option<Phase>,
    pub finished_at: Option<i64>,
    pub error: Option<String>,
    /// Stopped by the user before the end.
    pub cancelled: bool,
}

impl Status {
    fn begin_phase(&mut self, phase: Phase) {
        self.phase = phase;
        if phase == Phase::Upload {
            self.download_samples = std::mem::take(&mut self.samples);
            self.download_times_ms = std::mem::take(&mut self.sample_times_ms);
        } else {
            self.samples.clear();
            self.sample_times_ms.clear();
        }
        self.sample_phase = Some(phase);
    }
}

#[derive(Default)]
pub struct SpeedTest {
    status: Mutex<Status>,
    cancel: Mutex<Option<tokio_util::sync::CancellationToken>>,
}

impl SpeedTest {
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Stops a running test: its streams end right away; what was measured so far stays.
    pub fn stop(&self) {
        if let Some(t) = self.cancel.lock().unwrap().take() {
            t.cancel();
        }
    }

    /// Weights from the last finished test's download speeds: each network's speed against the
    /// middle one, between 0.25x and 4x in quarter steps. Networks whose test failed are left out.
    pub fn proposed_weights(&self, exists: impl Fn(&str) -> bool) -> Vec<(String, f64)> {
        let s = self.status();
        if s.running || s.cancelled || s.finished_at.is_none() {
            return vec![];
        }
        let ok: Vec<&LinkResult> = s.links.iter().filter(|l| exists(&l.id) && l.error.is_none() && l.down_error.is_none() && l.down > 0).collect();
        if ok.len() < 2 {
            return vec![];
        }
        let mut speeds: Vec<u64> = ok.iter().map(|l| l.down).collect();
        speeds.sort();
        let mid = speeds[speeds.len() / 2].max(1) as f64;
        ok.iter().map(|l| (l.id.clone(), ((l.down as f64 / mid) * 4.0).round().clamp(1.0, 16.0) / 4.0)).collect()
    }

    /// Starts a test of every usable network (or only `only`). Errors if one is already running.
    pub fn start(self: &Arc<Self>, engine: Arc<Engine>, only: Option<String>) -> Result<()> {
        // every usable network except backups on standby, or just the one asked for
        let links: Vec<_> = match &only {
            Some(id) => engine.usable().into_iter().filter(|l| l.id() == *id).collect(),
            None => engine.usable().into_iter().filter(|l| l.priority() == crate::link::Priority::Balanced || engine.backup_in_use()).collect(),
        };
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
        let token = tokio_util::sync::CancellationToken::new();
        *self.cancel.lock().unwrap() = Some(token.clone());
        tokio::spawn(async move {
            let ids: Vec<String> = links.iter().map(|l| l.id()).collect();
            let r = tokio::select! {
                r = me.run(&engine, &ids) => r,
                _ = token.cancelled() => Ok(()),
            };
            *me.cancel.lock().unwrap() = None;
            let mut s = me.status.lock().unwrap();
            s.running = false;
            s.phase = Phase::Done;
            s.progress = 1.0;
            s.cancelled = token.is_cancelled();
            s.finished_at = Some(chrono::Utc::now().timestamp_millis());
            if let Err(e) = r {
                s.error = Some(format!("{e:#}"));
            }
        });
        Ok(())
    }

    async fn run(&self, engine: &Engine, ids: &[String]) -> Result<()> {
        let listen = engine.proxy_addr();
        let clients = |password: &str| {
            ids.iter()
                .map(|id| {
                    reqwest::Client::builder()
                        .proxy(reqwest::Proxy::all(format!("socks5h://link-{id}:{password}@{listen}"))?)
                        .user_agent("TwinTunnel speed test")
                        .connect_timeout(Duration::from_secs(10))
                        .build()
                        .map_err(Into::into)
                })
                .collect::<Result<Vec<_>>>()
        };
        let download_clients = clients("x")?;

        // latency: the quickest of a few tiny requests on a warm connection
        let pings = futures_util::future::join_all(download_clients.iter().map(ping)).await;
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
        let counters = || ids.iter().map(|_| Arc::new(AtomicU64::new(0))).collect::<Vec<_>>();
        self.phase(Phase::Download, &download_clients, &ok, &counters()).await;
        let password = uuid::Uuid::new_v4().simple().to_string();
        let upload = counters();
        let upload_clients = clients(&password)?;
        *engine.upload_test.lock().unwrap() = Some((password,
            ids.iter().cloned().zip(upload.iter().map(Arc::downgrade)).collect()));
        self.phase(Phase::Upload, &upload_clients, &ok, &upload).await;
        Ok(())
    }

    /// Runs one direction on every network at once and keeps the live numbers up to date.
    async fn phase(&self, phase: Phase, clients: &[reqwest::Client], ok: &[bool], counters: &[Arc<AtomicU64>]) {
        self.status.lock().unwrap().begin_phase(phase);
        let errors: Vec<Arc<Mutex<Option<String>>>> = clients.iter().map(|_| Arc::new(Mutex::new(None))).collect();
        let start = Instant::now();
        let deadline = start + PHASE;
        let mut workers = vec![];
        for (i, c) in clients.iter().enumerate() {
            if !ok[i] {
                continue;
            }
            for _ in 0..STREAMS {
                let (c, n, err) = (c.clone(), counters[i].clone(), errors[i].clone());
                workers.push(AbortOnDrop(tokio::spawn(async move {
                    let r = match phase {
                        Phase::Download => download(&c, &n, deadline).await,
                        _ => upload(&c, deadline).await,
                    };
                    if let Err(e) = r {
                        tracing::debug!("speed test stream: {e:#}");
                        err.lock().unwrap().get_or_insert(format!("{e:#}"));
                    }
                })));
            }
        }
        let base_progress = if phase == Phase::Download { 0.08 } else { 0.54 };
        let mut at_warmup = None;
        let mut window: Vec<(Instant, Vec<u64>)> = vec![];
        let mut tick = tokio::time::interval_at(start.into(), Duration::from_millis(250));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let (end, final_bytes) = loop {
            tick.tick().await;
            let now = Instant::now();
            let bytes: Vec<u64> = counters.iter().map(|c| c.load(Ordering::Relaxed)).collect();
            if now - start >= WARMUP && at_warmup.is_none() {
                at_warmup = Some((now, bytes.clone()));
            }
            window.push((now, bytes.clone()));
            window.retain(|(t, _)| now - *t <= Duration::from_millis(1250));
            let (t0, b0) = &window[0];
            let dt = (now - *t0).max(Duration::from_millis(250));
            let mut s = self.status.lock().unwrap();
            let mut total = 0u64;
            for (i, l) in s.links.iter_mut().enumerate() {
                let rate = average(bytes[i] - b0[i], dt);
                total += rate;
                match phase {
                    Phase::Download => (l.down, l.down_bytes) = (rate, bytes[i]),
                    _ => (l.up, l.up_bytes) = (rate, bytes[i]),
                }
            }
            s.samples.push(total);
            s.sample_times_ms.push((now - start).as_millis() as u64);
            s.progress = base_progress + 0.46 * ((now - start).as_secs_f64() / PHASE.as_secs_f64()).min(1.0);
            if now >= deadline {
                break (now, bytes);
            }
        };
        drop(workers);
        let interval = at_warmup.as_ref().and_then(|(t, _)| measured_interval(*t, end, deadline));
        let mut s = self.status.lock().unwrap();
        for (i, l) in s.links.iter_mut().enumerate() {
            let b = final_bytes[i];
            let avg = interval.zip(at_warmup.as_ref()).map_or(0, |(span, (_, bytes))| average(b.saturating_sub(bytes[i]), span));
            let failure = errors[i].lock().unwrap().clone();
            let err = if !ok[i] {
                None
            } else if interval.is_none() {
                Some("The test was interrupted".into())
            } else if b == 0 || avg == 0 && failure.is_some() {
                failure.or_else(|| Some("No data got through".into()))
            } else {
                None
            };
            match phase {
                Phase::Download => (l.down, l.down_bytes, l.down_error) = (avg, b, err),
                _ => (l.up, l.up_bytes, l.up_error) = (avg, b, err),
            }
        }
    }
}

fn measured_interval(warm: Instant, end: Instant, deadline: Instant) -> Option<Duration> {
    (end > warm && end.saturating_duration_since(deadline) <= Duration::from_secs(1)).then(|| end - warm)
}

fn average(bytes: u64, elapsed: Duration) -> u64 {
    if elapsed.is_zero() { 0 } else { (bytes as f64 / elapsed.as_secs_f64()) as u64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_uses_the_elapsed_time_between_actual_samples() {
        assert_eq!(average(6_750_000, Duration::from_millis(6750)), 1_000_000);
        assert_eq!(average(6_490_000, Duration::from_millis(6490)), 1_000_000);
        let end = Instant::now();
        assert_eq!(measured_interval(end, end, end), None);
        assert_eq!(measured_interval(end, end + Duration::from_secs(2), end), None);
    }

    #[test]
    fn upload_samples_keep_the_download_series_and_its_timestamps() {
        let mut status = Status::default();
        status.begin_phase(Phase::Download);
        status.samples.extend([0, 100, 200]);
        status.sample_times_ms.extend([0, 252, 501]);

        status.begin_phase(Phase::Upload);
        assert!(status.samples.is_empty());
        assert!(status.sample_times_ms.is_empty());
        assert_eq!(status.sample_phase, Some(Phase::Upload));
        status.samples.push(50);
        status.sample_times_ms.push(254);
        status.phase = Phase::Done;

        let value = serde_json::to_value(status).unwrap();
        assert_eq!(value["downloadSamples"], serde_json::json!([0, 100, 200]));
        assert_eq!(value["downloadTimesMs"], serde_json::json!([0, 252, 501]));
        assert_eq!(value["samples"], serde_json::json!([50]));
        assert_eq!(value["sampleTimesMs"], serde_json::json!([254]));
        assert_eq!(value["samplePhase"], "upload");
    }

    #[test]
    fn weights_use_only_surviving_measurements() {
        let test = SpeedTest::default();
        *test.status.lock().unwrap() = Status {
            finished_at: Some(1),
            links: [("a", 100), ("b", 200), ("removed", 300), ("failed", 400)]
                .into_iter()
                .map(|(id, down)| LinkResult {
                    id: id.into(), down, down_error: (id == "failed").then(|| "failed".into()), ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(test.proposed_weights(|id| id != "removed"), vec![("a".into(), 0.5), ("b".into(), 1.0)]);
        assert!(test.proposed_weights(|id| id == "a" || id == "failed").is_empty());
    }
}

/// A spawned stream that ends when the test does, cancelled or not.
struct AbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn ping(c: &reqwest::Client) -> Result<u64> {
    let mut best = u64::MAX;
    for i in 0..4 {
        let t = Instant::now();
        tokio::time::timeout(Duration::from_secs(10), async {
            c.get(format!("{}/__down?bytes=0", base())).send().await?.error_for_status()?.bytes().await
        }).await.map_err(|_| anyhow!("The speed-test server didn't answer"))??;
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

async fn upload(c: &reqwest::Client, deadline: Instant) -> Result<()> {
    const CHUNK: usize = 64 << 10;
    // one request at a time, its body fed until the deadline (or 25 MB, then a new request)
    while Instant::now() < deadline {
        let zeros = bytes::Bytes::from(vec![0u8; CHUNK]);
        let body = futures_util::stream::unfold(0usize, move |sent| {
            let zeros = zeros.clone();
            async move {
                if Instant::now() >= deadline || sent >= 25_000_000 {
                    return None;
                }
                let len = CHUNK.min(25_000_000 - sent);
                Some((Ok::<_, std::io::Error>(zeros.slice(..len)), sent + len))
            }
        });
        match tokio::time::timeout_at(deadline.into(), c.post(format!("{}/__up", base())).body(reqwest::Body::wrap_stream(body)).send()).await {
            Ok(Ok(r)) => {
                r.error_for_status()?;
            }
            Ok(Err(e)) => return Err(e.into()),
            Err(_) => {} // the deadline ended it mid-request: expected
        }
    }
    Ok(())
}
