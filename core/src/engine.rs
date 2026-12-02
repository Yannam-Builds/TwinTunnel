//! The engine: keeps every link's tunnel running, picks a link for each new connection, serves
//! the SOCKS5 proxy, and records what happened for the UI.

use crate::adapters::{self, Adapter};
use crate::link::{Conn, Link, LinkConfig, LinkState};
use crate::wg::{self, Tunnel};
use crate::wgconf::WgConf;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Where the SOCKS5 proxy listens. 127.0.0.1 keeps it private to this PC.
    pub listen: String,
    /// Also use networks that have no VPN while some do. Off (the default) means traffic only
    /// ever leaves through a tunnel once any tunnel is set up.
    pub allow_direct: bool,
    pub links: Vec<LinkConfig>,
    pub download_dir: Option<String>,
    /// Route every app on the PC (needs admin). Remembered so it can be turned back on at start.
    pub system_wide: bool,
    /// Torrent speed limits for all torrents together, bytes per second (0 = no limit).
    pub torrent_down_limit: u64,
    pub torrent_up_limit: u64,
    /// How many torrents download at once; the rest wait in line (0 = no limit).
    pub max_active_torrents: u32,
    /// Stop sharing a finished torrent once uploaded / size reaches this (None = keep sharing).
    pub seed_ratio: Option<f64>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            listen: "127.0.0.1:1080".into(),
            allow_direct: false,
            links: vec![],
            download_dir: None,
            system_wide: false,
            torrent_down_limit: 0,
            torrent_up_limit: 0,
            max_active_torrents: 3,
            seed_ratio: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub id: u64,
    pub kind: &'static str, // up | down | error | info
    pub msg: String,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Sample {
    pub t: i64,
    pub down: HashMap<String, u64>,
    pub up: HashMap<String, u64>,
}

pub struct Engine {
    pub dir: PathBuf,
    settings: RwLock<Settings>,
    links: RwLock<Vec<Arc<Link>>>,
    events: Mutex<VecDeque<Event>>,
    next_event: AtomicU64,
    history: Mutex<VecDeque<Sample>>,
    proxy: Mutex<Option<tokio::task::JoinHandle<()>>>,
    proxy_error: RwLock<Option<String>>,
    rotate: AtomicU64,
    /// Open proxy connections: "host:port" -> name of the network carrying it.
    pub routes: Mutex<HashMap<String, String>>,
    /// Set after importing a backup: saving stops until the app restarts.
    pub frozen: std::sync::atomic::AtomicBool,
}

pub const COLORS: [&str; 6] = ["#60a5fa", "#f472b6", "#34d399", "#fbbf24", "#a78bfa", "#fb923c"];

impl Engine {
    /// Loads settings from `dir` (created if missing) and starts everything.
    pub async fn start(dir: &Path) -> Result<Arc<Engine>> {
        std::fs::create_dir_all(dir.join("tunnels"))?;
        let settings: Settings = crate::store::read_json(&dir.join("settings.json")).unwrap_or_default();
        let links = settings.links.iter().cloned().map(Link::new).collect();
        let e = Arc::new(Engine {
            dir: dir.to_path_buf(),
            settings: RwLock::new(settings),
            links: RwLock::new(links),
            events: Mutex::new(VecDeque::new()),
            next_event: AtomicU64::new(1),
            history: Mutex::new(VecDeque::new()),
            proxy: Mutex::new(None),
            proxy_error: RwLock::new(None),
            rotate: AtomicU64::new(0),
            routes: Mutex::new(HashMap::new()),
            frozen: std::sync::atomic::AtomicBool::new(false),
        });
        e.supervise_once().await;
        e.restart_proxy().await;
        tokio::spawn(supervisor(Arc::downgrade(&e)));
        tokio::spawn(sampler(Arc::downgrade(&e)));
        Ok(e)
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    fn save(&self) -> Result<()> {
        if self.frozen.load(Ordering::SeqCst) {
            bail!("Settings were just restored from a backup; TwinTunnel is restarting");
        }
        let mut s = self.settings.write().unwrap();
        s.links = self.links.read().unwrap().iter().map(|l| l.cfg.read().unwrap().clone()).collect();
        crate::store::write_atomic(&self.dir.join("settings.json"), &serde_json::to_vec_pretty(&*s)?).map_err(|e| {
            tracing::error!("settings not saved: {e:#}");
            e
        })
    }

    pub fn emit(&self, kind: &'static str, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::info!("{kind}: {msg}");
        let mut ev = self.events.lock().unwrap();
        ev.push_back(Event { id: self.next_event.fetch_add(1, Ordering::Relaxed), kind, msg, at: chrono::Utc::now().timestamp_millis() });
        while ev.len() > 100 {
            ev.pop_front();
        }
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().iter().cloned().collect()
    }

    pub fn history(&self) -> Vec<Sample> {
        self.history.lock().unwrap().iter().cloned().collect()
    }

    pub fn links(&self) -> Vec<Arc<Link>> {
        self.links.read().unwrap().clone()
    }

    pub fn link(&self, id: &str) -> Option<Arc<Link>> {
        self.links.read().unwrap().iter().find(|l| l.id() == id).cloned()
    }

    pub fn proxy_error(&self) -> Option<String> {
        self.proxy_error.read().unwrap().clone()
    }

    // ---- link management ----

    /// Adds a network. `conf` is WireGuard config text, or None for a direct (no VPN) network.
    pub async fn add_link(&self, name: &str, adapter: &str, conf: Option<&str>) -> Result<String> {
        let name = name.trim();
        if name.is_empty() || adapter.is_empty() {
            bail!("Give the network a name and pick an adapter");
        }
        if self.links().iter().any(|l| l.name().eq_ignore_ascii_case(name)) {
            bail!("A network called \"{name}\" already exists");
        }
        let id = uuid::Uuid::new_v4().to_string();
        let vpn = match conf {
            Some(text) => {
                let parsed = WgConf::parse(text)?;
                // One key used from two places knocks both tunnels offline.
                for l in self.links() {
                    if let Some(other) = self.read_conf(&l) {
                        if other.private_key == parsed.private_key {
                            bail!("{} already uses this config. Each network needs its own (its own key)", l.name());
                        }
                    }
                }
                let file = format!("{id}.conf");
                write_private(&self.dir.join("tunnels").join(&file), &parsed.to_text())?;
                Some(file)
            }
            None => None,
        };
        let used: Vec<String> = self.links().iter().map(|l| l.cfg.read().unwrap().color.clone()).collect();
        let color = COLORS.iter().find(|c| !used.contains(&c.to_string())).unwrap_or(&COLORS[0]).to_string();
        let cfg = LinkConfig { id: id.clone(), name: name.into(), adapter: adapter.into(), vpn, weight: 1.0, color, enabled: true };
        self.links.write().unwrap().push(Link::new(cfg));
        self.save()?;
        self.emit("info", format!("Added {name}"));
        self.supervise_once().await;
        Ok(id)
    }

    pub fn remove_link(&self, id: &str) -> Result<()> {
        let link = self.link(id).ok_or_else(|| anyhow!("no such network"))?;
        if let Some(t) = link.tunnel.write().unwrap().take() {
            t.shutdown();
        }
        if let Some(f) = &link.cfg.read().unwrap().vpn {
            let _ = std::fs::remove_file(self.dir.join("tunnels").join(f));
        }
        self.links.write().unwrap().retain(|l| l.id() != id);
        self.save()?;
        self.emit("info", format!("Removed {}", link.name()));
        Ok(())
    }

    /// Changes that apply live without dropping connections.
    pub fn update_link(&self, id: &str, name: Option<String>, enabled: Option<bool>, weight: Option<f64>, color: Option<String>) -> Result<()> {
        let link = self.link(id).ok_or_else(|| anyhow!("no such network"))?;
        {
            let mut c = link.cfg.write().unwrap();
            if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
                c.name = n.trim().into();
            }
            if let Some(e) = enabled {
                c.enabled = e;
            }
            if let Some(w) = weight.filter(|w| *w > 0.0) {
                c.weight = w;
            }
            if let Some(col) = color {
                c.color = col;
            }
        }
        if enabled == Some(false) {
            link.set_state(LinkState::Paused);
        } else if enabled == Some(true) && link.state() == LinkState::Paused {
            link.set_state(LinkState::Connecting);
        }
        self.save()
    }

    pub async fn set_allow_direct(&self, on: bool) -> Result<()> {
        self.settings.write().unwrap().allow_direct = on;
        self.save()
    }

    pub async fn set_listen(self: &Arc<Self>, listen: &str) -> Result<()> {
        listen.parse::<std::net::SocketAddr>().context("Use the form 127.0.0.1:1080")?;
        self.settings.write().unwrap().listen = listen.into();
        self.save()?;
        self.restart_proxy().await;
        match self.proxy_error() {
            Some(e) => Err(anyhow!(e)),
            None => Ok(()),
        }
    }

    pub fn set_download_dir(&self, dir: Option<String>) -> Result<()> {
        self.settings.write().unwrap().download_dir = dir;
        self.save()
    }

    /// Changes settings that need nothing restarted.
    pub fn update_settings(&self, f: impl FnOnce(&mut Settings)) -> Result<()> {
        f(&mut self.settings.write().unwrap());
        self.save()
    }

    pub fn set_system_wide_pref(&self, on: bool) -> Result<()> {
        self.settings.write().unwrap().system_wide = on;
        self.save()
    }

    fn read_conf(&self, l: &Link) -> Option<WgConf> {
        let f = l.cfg.read().unwrap().vpn.clone()?;
        WgConf::parse(&std::fs::read_to_string(self.dir.join("tunnels").join(f)).ok()?).ok()
    }

    /// The config text of a VPN network (for "export").
    pub fn link_conf_text(&self, id: &str) -> Option<String> {
        let l = self.link(id)?;
        self.read_conf(&l).map(|c| c.to_text())
    }

    // ---- choosing a link ----

    /// Links allowed to carry traffic right now, by the no-leak rule.
    fn eligible(&self) -> Vec<Arc<Link>> {
        let links = self.links();
        // Counted whether paused or not: pausing your tunnels must not quietly switch you to
        // your real address.
        let any_vpn = links.iter().any(|l| l.is_vpn());
        let allow_direct = self.settings.read().unwrap().allow_direct;
        links.into_iter().filter(|l| l.enabled() && (l.is_vpn() || !any_vpn || allow_direct)).collect()
    }

    /// Networks that can carry traffic now: allowed by the no-leak rule and up.
    pub fn usable(&self) -> Vec<Arc<Link>> {
        self.eligible().into_iter().filter(|l| matches!(l.state(), LinkState::Up | LinkState::NoInternet)).collect()
    }

    /// The healthy link with the fewest connections for its weight. Links whose internet check
    /// failed are only used when nothing else is up (a check can be wrong; a dead link can't).
    pub fn pick(&self, skip: &[String]) -> Option<Arc<Link>> {
        let pool: Vec<Arc<Link>> = self.eligible().into_iter().filter(|l| !skip.contains(&l.id())).collect();
        // Ties rotate, so short back-to-back connections spread too instead of all landing on
        // whichever network happens to be listed first.
        let start = self.rotate.fetch_add(1, Ordering::Relaxed) as usize;
        for tier in [LinkState::Up, LinkState::NoInternet] {
            let tiered: Vec<&Arc<Link>> = pool.iter().filter(|l| l.state() == tier).collect();
            let mut best: Option<(&Arc<Link>, f64)> = None;
            for i in 0..tiered.len() {
                let l = tiered[(start + i) % tiered.len()];
                let score = (l.active.load(Ordering::Relaxed) + 1) as f64 / l.weight();
                if best.is_none_or(|(_, b)| score < b) {
                    best = Some((l, score));
                }
            }
            if let Some((l, _)) = best {
                return Some(l.clone());
            }
        }
        None
    }

    /// Dials through `only`, or through the best link with one failover.
    pub async fn dial(&self, only: Option<&Arc<Link>>, host: &str, port: u16) -> Result<(Arc<Link>, Conn)> {
        if let Some(l) = only {
            if !self.eligible().iter().any(|e| Arc::ptr_eq(e, l)) {
                bail!("{} can't be used right now", l.name());
            }
            let c = tokio::time::timeout(Duration::from_secs(10), l.dial(host, port)).await.map_err(|_| anyhow!("timed out"))??;
            return Ok((l.clone(), c));
        }
        let mut skip = vec![];
        let mut last = anyhow!("no network is up");
        for _ in 0..2 {
            let Some(l) = self.pick(&skip) else { break };
            skip.push(l.id());
            match tokio::time::timeout(Duration::from_secs(10), l.dial(host, port)).await {
                Ok(Ok(c)) => return Ok((l, c)),
                Ok(Err(e)) => last = e,
                Err(_) => last = anyhow!("timed out"),
            }
            l.failures.fetch_add(1, Ordering::Relaxed);
            if last.to_string().contains("refused") {
                break; // the far end answered: another link won't change that
            }
        }
        Err(last)
    }

    // ---- keeping links running ----

    async fn supervise_once(&self) {
        let found = adapters::list();
        for link in self.links() {
            let cfg = link.cfg.read().unwrap().clone();
            let adapter = found.iter().find(|a| a.name.eq_ignore_ascii_case(&cfg.adapter)).cloned();
            let previous = link.adapter.read().unwrap().clone();
            *link.adapter.write().unwrap() = adapter.clone();

            if !cfg.enabled {
                if let Some(t) = link.tunnel.write().unwrap().take() {
                    t.shutdown();
                }
                link.set_state(LinkState::Paused);
                continue;
            }
            let Some(adapter) = adapter else {
                if let Some(t) = link.tunnel.write().unwrap().take() {
                    t.shutdown();
                }
                if link.state() != LinkState::NoAdapter {
                    self.emit("down", format!("{}: {} is not connected", cfg.name, cfg.adapter));
                    link.set_state(LinkState::NoAdapter);
                }
                continue;
            };
            // Windows renumbers an adapter when a phone is unplugged and plugged back in: the
            // tunnel's socket is pinned by number, so it has to be rebuilt.
            let moved = previous.as_ref().is_some_and(|p| p.index != adapter.index || p.ipv4 != adapter.ipv4);
            if moved {
                if let Some(t) = link.tunnel.write().unwrap().take() {
                    t.shutdown();
                }
            }
            if cfg.vpn.is_some() {
                let running = link.tunnel.read().unwrap().clone();
                match running {
                    None => {
                        link.set_state(LinkState::Connecting);
                        match self.start_tunnel(&link, &adapter).await {
                            Ok(t) => *link.tunnel.write().unwrap() = Some(t),
                            Err(e) => {
                                let msg = format!("{}: {e:#}", cfg.name);
                                if link.state() != LinkState::Error(msg.clone()) {
                                    self.emit("error", msg.clone());
                                }
                                link.set_state(LinkState::Error(format!("{e:#}")));
                                continue;
                            }
                        }
                    }
                    Some(t) if !t.healthy() => {
                        if link.state() == LinkState::Up {
                            self.emit("down", format!("{}: tunnel lost its connection", cfg.name));
                        }
                        link.set_state(LinkState::Connecting);
                        continue;
                    }
                    Some(_) => {}
                }
            }
            self.check_internet(&link).await;
        }
    }

    async fn start_tunnel(&self, link: &Link, adapter: &Adapter) -> Result<Tunnel> {
        let conf = self.read_conf(link).ok_or_else(|| anyhow!("its WireGuard config is missing"))?;
        *link.provider.write().unwrap() = conf.provider().into();
        let pin = adapter.pin();
        let ep = wg::resolve_endpoint(&conf.endpoint, &pin).await?;
        Tunnel::start(&link.name(), &conf, ep, &pin).await
    }

    /// Marks a link Up once something gets out through it, re-checking every 15 s.
    async fn check_internet(&self, link: &Arc<Link>) {
        let due = match *link.probed_at.read().unwrap() {
            None => true,
            Some(at) => at.elapsed() > Duration::from_secs(if link.state() == LinkState::Up { UP_RECHECK_SECS } else { 4 }),
        };
        if !due {
            return;
        }
        *link.probed_at.write().unwrap() = Some(Instant::now());
        // Data arrived through it since the last check: it works, no need to send a probe. A probe
        // on a quiet link isn't free: its last packet gets no answer, which makes WireGuard start a
        // new handshake 15 s later, and on mobile data each one wakes the radio.
        let rx = link.rx.load(Ordering::Relaxed);
        if link.state() == LinkState::Up && rx > link.probed_rx.swap(rx, Ordering::Relaxed) {
            return;
        }
        let ok = link.probe().await;
        link.probed_rx.store(link.rx.load(Ordering::Relaxed), Ordering::Relaxed);
        let was = link.state();
        let now = if ok { LinkState::Up } else { LinkState::NoInternet };
        if was != now {
            match (&now, &was) {
                (LinkState::Up, _) => self.emit("up", format!("{} is up{}", link.name(), if link.is_vpn() { " (tunnel connected)" } else { "" })),
                (LinkState::NoInternet, _) => self.emit("down", format!("{}: connected, but nothing gets through", link.name())),
                _ => {}
            }
            link.set_state(now);
        }
    }

    // ---- SOCKS5 proxy ----

    pub async fn restart_proxy(self: &Arc<Engine>) {
        if let Some(h) = self.proxy.lock().unwrap().take() {
            h.abort();
        }
        let listen = self.settings().listen;
        match tokio::net::TcpListener::bind(&listen).await {
            Ok(l) => {
                *self.proxy_error.write().unwrap() = None;
                *self.proxy.lock().unwrap() = Some(tokio::spawn(crate::socks::serve(l, Arc::downgrade(self))));
            }
            Err(e) => {
                let msg = format!("Proxy can't listen on {listen}: {e}");
                self.emit("error", msg.clone());
                *self.proxy_error.write().unwrap() = Some(msg);
            }
        }
    }
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

async fn supervisor(e: std::sync::Weak<Engine>) {
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let Some(e) = e.upgrade() else { return };
        e.supervise_once().await;
    }
}

async fn sampler(e: std::sync::Weak<Engine>) {
    let mut last: HashMap<String, (u64, u64)> = HashMap::new();
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let Some(e) = e.upgrade() else { return };
        let mut s = Sample { t: chrono::Utc::now().timestamp_millis(), down: HashMap::new(), up: HashMap::new() };
        for l in e.links() {
            let (rx, tx) = (l.rx.load(Ordering::Relaxed), l.tx.load(Ordering::Relaxed));
            let (prx, ptx) = last.insert(l.id(), (rx, tx)).unwrap_or((rx, tx));
            let (dr, dt) = (rx.saturating_sub(prx), tx.saturating_sub(ptx));
            l.rx_rate.store(dr, Ordering::Relaxed);
            l.tx_rate.store(dt, Ordering::Relaxed);
            s.down.insert(l.id(), dr);
            s.up.insert(l.id(), dt);
        }
        let mut h = e.history.lock().unwrap();
        h.push_back(s);
        while h.len() > 120 {
            h.pop_front();
        }
    }
}

/// Copies both directions, counting bytes on the link, honouring half-close.
pub async fn relay<A>(client: A, upstream: Conn, link: &Arc<Link>)
where
    A: AsyncRead + AsyncWrite + Unpin,
{
    link.active.fetch_add(1, Ordering::Relaxed);
    link.total.fetch_add(1, Ordering::Relaxed);
    let (mut cr, mut cw) = tokio::io::split(client);
    let (mut ur, mut uw) = tokio::io::split(upstream);
    let up = async {
        let mut buf = vec![0u8; 64 << 10];
        loop {
            match cr.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if uw.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    link.tx.fetch_add(n as u64, Ordering::Relaxed);
                }
            }
        }
        let _ = uw.shutdown().await;
    };
    let down = async {
        let mut buf = vec![0u8; 64 << 10];
        loop {
            match ur.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if cw.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    link.rx.fetch_add(n as u64, Ordering::Relaxed);
                }
            }
        }
        let _ = cw.shutdown().await;
    };
    tokio::join!(up, down);
    link.active.fetch_sub(1, Ordering::Relaxed);
}

/// How often a working link is re-checked when nothing else shows it still works. Longer on
/// Android, where every probe on mobile data wakes the radio.
#[cfg(target_os = "android")]
const UP_RECHECK_SECS: u64 = 60;
#[cfg(not(target_os = "android"))]
const UP_RECHECK_SECS: u64 = 15;
