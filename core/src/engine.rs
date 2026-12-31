//! The engine: keeps every link's tunnel running, picks a link for each new connection, serves
//! the SOCKS5 proxy, and records what happened for the UI.

use crate::adapters::{self, Adapter};
use crate::link::{Conn, Link, LinkConfig, LinkState, Priority};
use crate::quota::{BudgetConfig, Notice, Quotas};
use crate::wg::{self, Tunnel};
use crate::wgconf::WgConf;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
    pub ask_download_folder: bool,
    pub ui_language: String,
    pub organize_downloads: bool,
    pub download_categories: BTreeMap<String, String>,
    pub use_mpv: bool,
    pub prevent_sleep: bool,
    pub show_tray_rates: bool,
    /// Route every app on the PC (needs admin). Remembered so it can be turned back on at start.
    pub system_wide: bool,
    pub admin_opt_out: bool,
    /// Torrent speed limits for all torrents together, bytes per second (0 = no limit).
    pub torrent_down_limit: u64,
    pub torrent_up_limit: u64,
    /// How many torrents download at once; the rest wait in line (0 = no limit).
    pub max_active_torrents: u32,
    /// Stop sharing a finished torrent once uploaded / size reaches this (None = keep sharing).
    pub seed_ratio: Option<f64>,
    /// Data budgets by uplink key (see quota.rs).
    pub budgets: BTreeMap<String, BudgetConfig>,
    /// How many link downloads run at once; the rest wait in line (0 = no limit).
    pub max_active_http: u32,
    /// When downloads may run.
    pub schedule: crate::schedule::Window,
    /// Slow mode: downloads and torrents together stay under `slow_limit` (bytes per second), so
    /// browsing, calls and games stay quick.
    pub slow_mode: bool,
    pub slow_limit: u64,
    /// Watch for calls and games on each network and ease downloads off it while one runs.
    pub protect_realtime: bool,
    /// Extra local proxy doors with their own route (see routing.rs).
    pub profiles: Vec<crate::routing::Profile>,
    /// Site rules (see routing.rs).
    pub rules: Vec<crate::routing::Rule>,
    /// Programs with networks of their own (see apps/).
    pub apps: Vec<crate::apps::AppRule>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            listen: "127.0.0.1:1080".into(),
            allow_direct: false,
            links: vec![],
            download_dir: None,
            ask_download_folder: false,
            ui_language: "en".into(),
            organize_downloads: false,
            download_categories: BTreeMap::new(),
            use_mpv: false,
            prevent_sleep: false,
            show_tray_rates: false,
            system_wide: false,
            admin_opt_out: false,
            torrent_down_limit: 0,
            torrent_up_limit: 0,
            max_active_torrents: 3,
            seed_ratio: None,
            budgets: BTreeMap::new(),
            max_active_http: 3,
            schedule: Default::default(),
            slow_mode: false,
            slow_limit: 1_000_000,
            protect_realtime: false,
            profiles: vec![],
            rules: vec![],
            apps: vec![],
        }
    }
}

/// What `update_link` may change; missing fields stay as they are. A speed limit of 0 removes it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkPatch {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub weight: Option<f64>,
    pub color: Option<String>,
    pub priority: Option<Priority>,
    pub down_mbps: Option<f64>,
    pub up_mbps: Option<f64>,
    pub hotspot: Option<bool>,
    /// Use the default health checks when given an empty string.
    pub health_target: Option<String>,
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
    /// Networks with usable connectivity at this sample.
    pub online: Vec<String>,
}

/// One start of a torrent's transport. Its password is held only in memory.
pub(crate) struct TorrentRoute {
    pub networks: Vec<String>,
    pub cancel: tokio_util::sync::CancellationToken,
    password: uuid::Uuid,
}

pub struct Engine {
    pub dir: PathBuf,
    settings: RwLock<Settings>,
    links: RwLock<Vec<Arc<Link>>>,
    adapter_inventory: RwLock<(Arc<[Adapter]>, bool)>,
    events: Mutex<VecDeque<Event>>,
    next_event: AtomicU64,
    history: Mutex<VecDeque<Sample>>,
    listener_change: tokio::sync::Mutex<()>,
    proxy: Mutex<Option<tokio::task::JoinHandle<()>>>,
    internal_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    torrent_tracker_routes: Mutex<HashMap<uuid::Uuid, std::sync::Weak<TorrentRoute>>>,
    pinned: Mutex<HashMap<String, (String, tokio::task::JoinHandle<()>)>>,
    stopping: AtomicBool,
    proxy_error: RwLock<Option<String>>,
    /// The app's own way into the proxy (trackers, search, speed test, whole-PC mode): a port
    /// Windows picked, so a taken or reserved `listen` port only affects other programs.
    internal: std::sync::OnceLock<String>,
    rotate: AtomicU64,
    /// Open peer connections, counted by address and network.
    pub(crate) routes: Mutex<HashMap<String, HashMap<String, usize>>>,
    /// A speed test's nonce and per-link counters. Connections keep only their own counter.
    pub(crate) upload_test: Mutex<Option<(String, HashMap<String, std::sync::Weak<AtomicU64>>)>>,
    /// Set after importing a backup: saving stops until the app restarts.
    pub frozen: std::sync::atomic::AtomicBool,
    pub restore_lock: tokio::sync::RwLock<()>,
    pub quotas: Arc<Quotas>,
    affinity: crate::routing::Affinity,
    pub realtime: crate::realtime::Watch,
    /// Running app-profile doors: profile id -> (port, task), and the last problem of each.
    doors: Mutex<HashMap<String, (u16, tokio::task::JoinHandle<()>)>>,
    pub door_errors: Mutex<HashMap<String, String>>,
}

fn proxy_address(listen: &str) -> Result<SocketAddr> {
    let addr: SocketAddr = listen.parse().context("Use the form 127.0.0.1:1080")?;
    if !addr.ip().is_loopback() {
        bail!("Use a loopback address, such as 127.0.0.1, so only this PC can use the proxy");
    }
    if addr.port() == 0 {
        bail!("Use a proxy port from 1 to 65535");
    }
    Ok(addr)
}

fn proxy_bind_error(listen: &str, e: &std::io::Error) -> String {
    // Hyper-V, WSL and Docker reserve blocks of ports that nothing else may open.
    let why = match e.raw_os_error() {
        Some(10013) if cfg!(windows) => "Windows has reserved that port or another program holds it. Choose another port in Settings".to_string(),
        _ => e.to_string(),
    };
    format!("Other programs can't use the proxy on {listen}. {why}")
}

fn parse_health_target(value: &str) -> Result<Option<std::net::SocketAddrV4>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let Ok(target) = value.parse() else {
        bail!("Enter an IPv4 address and TCP port, or leave the check at Default");
    };
    if !crate::link::valid_health_target(target) {
        bail!("Enter a remote unicast IPv4 address and a port from 1 to 65535");
    }
    Ok(Some(target))
}

fn valid_tunnel_filename(file: &str) -> bool {
    file.ends_with(".conf") && crate::download::valid_download_name(file)
}

fn connection_refused(error: &anyhow::Error) -> bool {
    error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
}

pub const COLORS: [&str; 6] = ["#60a5fa", "#f472b6", "#34d399", "#fbbf24", "#a78bfa", "#fb923c"];

impl Engine {
    /// Loads settings from `dir` (created if missing) and starts everything.
    pub async fn start(dir: &Path) -> Result<Arc<Engine>> {
        let e = Self::load(dir)?;
        e.start_networks().await;
        Ok(e)
    }

    pub(crate) async fn start_networks(self: &Arc<Self>) {
        self.open_internal().await;
        let (ready, started) = tokio::sync::oneshot::channel();
        tokio::spawn(supervisor(Arc::downgrade(self), ready));
        tokio::spawn(sampler(Arc::downgrade(self)));
        let _ = started.await;
        self.restart_proxy().await;
        self.sync_doors().await;
    }

    pub(crate) fn load(dir: &Path) -> Result<Arc<Engine>> {
        std::fs::create_dir_all(dir.join("tunnels"))?;
        crate::backup::finish_import(dir);
        let settings: Settings = crate::store::read_json_checked(&dir.join("settings.json"))?.unwrap_or_default();
        let links = settings.links.iter().cloned().map(|cfg| {
            let invalid = cfg.vpn.as_deref().is_some_and(|f| !valid_tunnel_filename(f));
            let link = Link::new(cfg);
            if invalid && link.enabled() {
                link.set_state(LinkState::Error("Invalid VPN config filename".into()));
            }
            link
        }).collect();
        let quotas = Quotas::load(dir, settings.budgets.clone());
        let e = Arc::new(Engine {
            quotas,
            affinity: Default::default(),
            realtime: Default::default(),
            doors: Mutex::new(HashMap::new()),
            door_errors: Mutex::new(HashMap::new()),
            dir: dir.to_path_buf(),
            settings: RwLock::new(settings),
            links: RwLock::new(links),
            adapter_inventory: RwLock::new((Arc::from([]), true)),
            events: Mutex::new(VecDeque::new()),
            next_event: AtomicU64::new(1),
            history: Mutex::new(VecDeque::new()),
            listener_change: Default::default(),
            proxy: Mutex::new(None),
            internal_task: Default::default(),
            torrent_tracker_routes: Default::default(),
            pinned: Default::default(),
            stopping: AtomicBool::new(false),
            proxy_error: RwLock::new(None),
            internal: Default::default(),
            rotate: AtomicU64::new(0),
            routes: Mutex::new(HashMap::new()),
            upload_test: Default::default(),
            frozen: std::sync::atomic::AtomicBool::new(crate::backup::pending(dir)),
            restore_lock: Default::default(),
        });
        e.apply_direct_policy(&e.settings());
        Ok(e)
    }

    /// The last successful inventory and whether the current scan is unavailable.
    pub(crate) fn adapter_inventory(&self) -> (Arc<[Adapter]>, bool) {
        self.adapter_inventory.read().unwrap().clone()
    }

    fn record_adapter_scan(&self, scan: std::io::Result<Vec<Adapter>>) -> std::io::Result<Arc<[Adapter]>> {
        let mut inventory = self.adapter_inventory.write().unwrap();
        match scan {
            Ok(adapters) => {
                let adapters: Arc<[Adapter]> = adapters.into();
                *inventory = (adapters.clone(), false);
                Ok(adapters)
            }
            Err(error) => {
                inventory.1 = true;
                Err(error)
            }
        }
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub(crate) fn save(&self) -> Result<()> {
        self.persist(&self.settings.write().unwrap())
    }

    /// Stops all saving, for a restore, and waits for one that's under way.
    pub fn freeze(&self) {
        self.frozen.store(true, Ordering::SeqCst);
        drop(self.settings.write().unwrap());
    }

    /// Writes the settings; the caller holds their lock, so saves happen one at a time, in order.
    fn persist(&self, s: &Settings) -> Result<()> {
        if self.frozen.load(Ordering::SeqCst) {
            bail!("Settings were just restored from a backup; TwinTunnel is restarting");
        }
        crate::store::write_atomic(&self.dir.join("settings.json"), &serde_json::to_vec_pretty(s)?).map_err(|e| {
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

    fn validate_link_name(s: &Settings, name: &str, adapter: &str) -> Result<()> {
        if name.is_empty() || adapter.is_empty() {
            bail!("Give the network a name and pick an adapter");
        }
        if s.links.iter().any(|l| l.name.eq_ignore_ascii_case(name)) {
            bail!("A network called \"{name}\" already exists");
        }
        Ok(())
    }

    pub fn validate_new_link(&self, name: &str, adapter: &str) -> Result<()> {
        Self::validate_link_name(&self.settings.read().unwrap(), name.trim(), adapter)?;
        let adapters = adapters::list_checked().context("Could not verify the network adapters. Try again in a moment")?;
        if !adapters.iter().any(|a| a.name.eq_ignore_ascii_case(adapter)) {
            bail!("That connection is no longer available. Pick a connected adapter.");
        }
        Ok(())
    }

    /// Adds a network. `conf` is WireGuard config text, or None for a direct (no VPN) network.
    pub async fn add_link(&self, name: &str, adapter: &str, conf: Option<&str>) -> Result<String> {
        let name = name.trim();
        let id = self.save_new_link(name, adapter, conf)?;
        self.emit("info", format!("Added {name}"));
        if let Some(link) = self.link(&id) {
            let adapter = adapters::list().into_iter().find(|a| a.name.eq_ignore_ascii_case(adapter));
            self.supervise_link(link, adapter).await;
        }
        Ok(id)
    }

    fn save_new_link(&self, name: &str, adapter: &str, conf: Option<&str>) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let mut s = self.settings.write().unwrap();
        Self::validate_link_name(&s, name, adapter)?;
        let vpn = match conf {
            Some(text) => {
                let parsed = WgConf::parse(text)?;
                anyhow::ensure!(!parsed.endpoint.parse::<SocketAddr>().is_ok_and(|a| a.is_ipv6()), "WireGuard needs an IPv4 server address");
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
        let cfg = LinkConfig {
            id: id.clone(),
            name: name.into(),
            adapter: adapter.into(),
            vpn,
            weight: 1.0,
            color,
            enabled: true,
            uplink: None,
            priority: Priority::Balanced,
            down_mbps: None,
            up_mbps: None,
            hotspot: false,
            health_target: None,
        };
        let mut next = s.clone();
        next.links.push(cfg.clone());
        if let Err(e) = self.persist(&next) {
            if let Some(file) = cfg.vpn {
                std::fs::remove_file(self.dir.join("tunnels").join(file))
                    .context("The network was not added and its new WireGuard config could not be deleted")?;
            }
            return Err(e);
        }
        let link = Link::new(cfg);
        let allow_direct = Self::direct_allowed(&next);
        link.set_direct_allowed(allow_direct);
        if !allow_direct {
            self.apply_direct_policy(&next);
        }
        self.links.write().unwrap().push(link);
        *s = next;
        Ok(id)
    }

    /// Saves the removal before disposing of the tunnel. A cleanup error is reported separately.
    pub fn remove_link(&self, id: &str) -> Result<Option<String>> {
        let mut s = self.settings.write().unwrap();
        let link = self.link(id).ok_or_else(|| anyhow!("no such network"))?;
        let mut next = s.clone();
        next.links.retain(|l| l.id != id);
        self.persist(&next)?;
        link.stop_transports();
        self.links.write().unwrap().retain(|l| l.id() != id);
        if let Some((_, task)) = self.pinned.lock().unwrap().remove(id) {
            task.abort();
        }
        self.apply_direct_policy(&next);
        *s = next;
        drop(s);
        let vpn = link.cfg.read().unwrap().vpn.clone();
        let warning = vpn.as_ref().and_then(|f| {
            if !valid_tunnel_filename(f) {
                return Some("Network removed. Its VPN config filename was invalid".into());
            }
            let path = self.dir.join("tunnels").join(f);
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Some(format!("Network removed, but its WireGuard config could not be deleted: {} ({e})", path.display()))
                }
                _ => None,
            }
        });
        self.emit("info", format!("Removed {}", link.name()));
        Ok(warning)
    }

    /// Changes that apply live without dropping connections.
    pub fn update_link(&self, id: &str, p: LinkPatch) -> Result<()> {
        self.update_link_and_budget(id, p, None)
    }

    pub fn update_link_and_budget(&self, id: &str, p: LinkPatch, budget: Option<BudgetConfig>) -> Result<()> {
        let mut s = self.settings.write().unwrap();
        let link = self.link(id).ok_or_else(|| anyhow!("no such network"))?;
        let mut next = s.clone();
        let name = p.name.as_ref().map(|n| n.trim().chars().take(40).collect::<String>()).filter(|n| !n.is_empty());
        if let Some(n) = &name {
            if next.links.iter().any(|l| l.id != id && l.name.eq_ignore_ascii_case(n)) {
                bail!("A network called \"{n}\" already exists");
            }
        }
        for m in [p.down_mbps, p.up_mbps].into_iter().flatten() {
            if m != 0.0 && !(0.1..=100_000.0).contains(&m) {
                bail!("Speed limits are in Mbit/s, between 0.1 and 100000 (0 = no limit)");
            }
        }
        let health_target = p.health_target.as_deref().map(parse_health_target).transpose()?;
        let cfg = {
            let c = next.links.iter_mut().find(|l| l.id == id).ok_or_else(|| anyhow!("no such network"))?;
            if let Some(n) = name {
                c.name = n;
            }
            if let Some(e) = p.enabled {
                c.enabled = e;
            }
            if let Some(w) = p.weight.filter(|w| w.is_finite() && *w > 0.0) {
                c.weight = w.clamp(0.1, 10.0);
            }
            if let Some(col) = p.color {
                c.color = col;
            }
            if let Some(pr) = p.priority {
                c.priority = pr;
            }
            if let Some(m) = p.down_mbps {
                c.down_mbps = (m > 0.0).then_some(m);
            }
            if let Some(m) = p.up_mbps {
                c.up_mbps = (m > 0.0).then_some(m);
            }
            if let Some(h) = p.hotspot {
                c.hotspot = h;
            }
            if let Some(target) = health_target {
                c.health_target = target;
            }
            c.clone()
        };
        let budget_changed = budget.is_some();
        if let Some(budget) = budget {
            if !(1..=31).contains(&budget.reset_day) {
                bail!("The reset day must be between 1 and 31");
            }
            if budget.limit_bytes == Some(0) {
                bail!("Set a limit above 0, or turn the limit off");
            }
            let key = self.uplink_of(id)?;
            if budget == BudgetConfig::default() {
                next.budgets.remove(&key);
            } else {
                next.budgets.insert(key, budget);
            }
        }
        self.persist(&next)?;
        if budget_changed {
            self.quotas.set_configs(next.budgets.clone());
        }
        link.shaper.set_mbps(cfg.down_mbps, cfg.up_mbps);
        {
            let mut active = link.cfg.write().unwrap();
            if active.health_target != cfg.health_target {
                link.note_route_change();
                link.idle_checks.store(0, Ordering::Relaxed);
                *link.probed_at.write().unwrap() = None;
            }
            *active = cfg;
        }
        if p.enabled.is_some() {
            *link.pause_until.write().unwrap() = None;
        }
        if p.enabled == Some(false) {
            link.stop_transports();
            link.set_state(LinkState::Paused);
        } else if p.enabled == Some(true) && link.state() == LinkState::Paused {
            link.set_state(LinkState::Connecting);
        }
        *s = next;
        Ok(())
    }

    pub async fn set_allow_direct(&self, on: bool) -> Result<()> {
        self.update_settings(|s| s.allow_direct = on)
    }

    pub fn set_temporary_pause(&self, id: &str, minutes: u64) -> Result<()> {
        let s = self.settings.write().unwrap();
        let cfg = s.links.iter().find(|l| l.id == id).ok_or_else(|| anyhow!("Network no longer exists"))?;
        if minutes > 0 && !cfg.enabled {
            bail!("Switch this network on before pausing it temporarily");
        }
        let link = self.link(id).ok_or_else(|| anyhow!("Network no longer exists"))?;
        *link.pause_until.write().unwrap() = (minutes > 0).then(|| Instant::now() + Duration::from_secs(minutes * 60));
        if minutes > 0 {
            link.stop_transports();
            link.set_state(LinkState::Paused);
        }
        Ok(())
    }

    pub fn apply_speedtest_weights(&self, test: &crate::speedtest::SpeedTest, weights: &HashMap<String, f64>) -> Result<()> {
        let mut s = self.settings.write().unwrap();
        let proposed: HashMap<_, _> = test.proposed_weights(|id| s.links.iter().any(|l| l.id == id)).into_iter().collect();
        if proposed.is_empty() || &proposed != weights {
            bail!("The speed test results changed. Open the preview again.");
        }
        let mut next = s.clone();
        for cfg in &mut next.links {
            if let Some(&weight) = weights.get(&cfg.id) {
                cfg.weight = weight;
            }
        }
        self.persist(&next)?;
        for link in self.links() {
            let mut cfg = link.cfg.write().unwrap();
            if let Some(&weight) = weights.get(&cfg.id) {
                cfg.weight = weight;
            }
        }
        *s = next;
        Ok(())
    }

    pub async fn set_listen(self: &Arc<Self>, listen: &str) -> Result<()> {
        let addr = proxy_address(listen)?;
        let _change = self.listener_change.lock().await;
        let old = self.settings().listen;
        if proxy_address(&old).ok() == Some(addr) && self.proxy.lock().unwrap().is_some() {
            if old != listen {
                self.update_settings(|s| s.listen = listen.into())?;
            }
            return Ok(());
        }
        let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| anyhow!(proxy_bind_error(listen, &e)))?;
        self.update_settings(|s| s.listen = listen.into())?;
        self.use_proxy(listener);
        Ok(())
    }

    pub fn set_download_dir(&self, dir: Option<String>) -> Result<()> {
        self.update_settings(|s| s.download_dir = dir)
    }

    /// Changes settings that need nothing restarted. If they can't be saved, they go back to what
    /// they were, so what's in use is always what's on disk.
    pub fn update_settings(&self, f: impl FnOnce(&mut Settings)) -> Result<()> {
        self.update_settings_checked(|s| {
            f(s);
            Ok(())
        })
    }

    fn update_settings_checked(&self, f: impl FnOnce(&mut Settings) -> Result<()>) -> Result<()> {
        let mut s = self.settings.write().unwrap();
        let mut next = s.clone();
        f(&mut next)?;
        self.persist(&next)?;
        if next.allow_direct != s.allow_direct {
            self.apply_direct_policy(&next);
        }
        for r in &s.rules {
            if !next.rules.contains(r) {
                self.affinity.forget_rule(&r.id);
            }
        }
        *s = next;
        Ok(())
    }

    pub fn set_system_wide_pref(&self, on: bool) -> Result<()> {
        self.update_settings(|s| s.system_wide = on)
    }

    fn read_conf(&self, l: &Link) -> Option<WgConf> {
        let f = l.cfg.read().unwrap().vpn.clone()?;
        if !valid_tunnel_filename(&f) {
            return None;
        }
        WgConf::parse(&std::fs::read_to_string(self.dir.join("tunnels").join(f)).ok()?).ok()
    }

    /// The config text of a VPN network (for "export").
    pub fn link_conf_text(&self, id: &str) -> Option<String> {
        let l = self.link(id)?;
        self.read_conf(&l).map(|c| c.to_text())
    }

    /// Whether downloads should ease off this network for a call or game (protection is opt-in).
    pub fn realtime_on(&self, l: &Link) -> bool {
        self.settings.read().unwrap().protect_realtime && l.realtime.load(Ordering::Relaxed)
    }

    // ---- data budgets ----

    /// Names of the networks on an uplink, for messages ("Phone, Phone WARP").
    fn names_on(&self, key: &str) -> String {
        let names: Vec<String> = self.links().iter().filter(|l| {
            l.allowance().map_or_else(|| l.cfg.read().unwrap().uplink.as_deref() == Some(key), |a| a.key == key)
        }).map(|l| l.name()).collect();
        if names.is_empty() { "A connection".into() } else { names.join(", ") }
    }

    fn uplink_of(&self, id: &str) -> Result<String> {
        let l = self.link(id).ok_or_else(|| anyhow!("no such network"))?;
        let key = l.allowance().map(|a| a.key.clone()).or_else(|| l.cfg.read().unwrap().uplink.clone());
        key.ok_or_else(|| anyhow!("Connect {} once first, so TwinTunnel knows which connection the limit is for", l.name()))
    }

    /// Sets the data limit of the uplink a network is on (shared by every network on it).
    /// Usage so far is kept.
    pub fn set_budget(&self, id: &str, limit_bytes: Option<u64>, reset_day: u8) -> Result<()> {
        self.update_link_and_budget(id, LinkPatch::default(), Some(BudgetConfig { limit_bytes, reset_day }))
    }

    /// Starts this cycle's count over (also how unreadable usage records are cleared).
    pub fn reset_budget(&self, id: &str) -> Result<()> {
        let key = self.uplink_of(id)?;
        self.quotas.reset_usage(&key, 0)?;
        self.emit("info", format!("{}: data usage counter reset", self.names_on(&key)));
        Ok(())
    }

    /// Saves usage numbers: exact on a clean exit, a margin ahead while still running.
    pub fn save_usage(&self, exiting: bool) {
        let mut result = self.quotas.save(exiting);
        if exiting && result.is_err() {
            std::thread::sleep(Duration::from_millis(100));
            result = self.quotas.save(true);
        }
        if let Err(e) = result && exiting {
            self.emit("error", format!("Data usage couldn't be saved: {e:#}"));
            tracing::error!("Data usage couldn't be saved: {e:#}");
        }
    }

    /// Reject new engine routes and stop routing recovery before the adapter is released.
    pub(crate) fn begin_shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }

    pub(crate) fn stop_networks(&self) {
        self.begin_shutdown();
        for route in self.torrent_tracker_routes.lock().unwrap().drain().filter_map(|(_, route)| route.upgrade()) {
            route.cancel.cancel();
        }
        self.quotas.stop_traffic();
        {
            let _settings = self.settings.write().unwrap();
            for l in self.links() {
                l.stop_transports();
            }
        }
        for task in self.proxy.lock().unwrap().take().into_iter().chain(self.internal_task.lock().unwrap().take()) {
            task.abort();
        }
        for (_, (_, task)) in self.doors.lock().unwrap().drain() {
            task.abort();
        }
        for (_, (_, task)) in self.pinned.lock().unwrap().drain() {
            task.abort();
        }
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    // ---- choosing a link ----

    fn direct_allowed(s: &Settings) -> bool {
        // Paused tunnels still count: pausing them must never switch traffic to the real address.
        s.allow_direct || !s.links.iter().any(|l| l.vpn.is_some())
    }

    fn apply_direct_policy(&self, s: &Settings) {
        let allowed = !self.stopping() && Self::direct_allowed(s);
        for l in self.links().iter().filter(|l| !l.is_vpn()) {
            l.set_direct_allowed(allowed && l.enabled());
        }
    }

    /// Links allowed to carry traffic right now, by the no-leak rule.
    fn eligible(&self) -> Vec<Arc<Link>> {
        if self.stopping.load(Ordering::SeqCst) {
            return vec![];
        }
        let s = self.settings.read().unwrap();
        let links = self.links();
        let allow_direct = Self::direct_allowed(&s);
        links.into_iter().filter(|l| Self::can_carry(l, allow_direct)).collect()
    }

    fn can_carry(l: &Link, allow_direct: bool) -> bool {
        l.enabled() && !l.capped() && (l.is_vpn() || allow_direct)
    }

    /// Whether this link may carry traffic at all right now (enabled, within its budget, allowed by
    /// the no-leak rule). Pinned routes are checked against this too.
    pub fn is_eligible(&self, l: &Arc<Link>) -> bool {
        !self.stopping()
            && Self::can_carry(l, l.is_vpn() || Self::direct_allowed(&self.settings.read().unwrap()))
            && self.links.read().unwrap().iter().any(|e| Arc::ptr_eq(e, l))
    }

    /// Networks that can carry traffic now: allowed by the no-leak rule and up.
    pub fn usable(&self) -> Vec<Arc<Link>> {
        self.eligible().into_iter().filter(|l| matches!(l.state(), LinkState::Up | LinkState::NoInternet)).collect()
    }

    /// Networks automatic traffic should use now, best first (see `tier_of`).
    fn tiers(&self, pool: Vec<Arc<Link>>) -> Vec<Vec<Arc<Link>>> {
        let backup_up = pool.iter().any(|l| l.priority() == Priority::Backup && l.state() == LinkState::Up);
        let mut tiers: Vec<Vec<Arc<Link>>> = vec![vec![]; TIERS];
        for l in pool {
            if let Some(t) = tier_of(l.priority(), &l.state(), l.settled(), backup_up) {
                tiers[t].push(l);
            }
        }
        tiers
    }

    /// The links automatic bulk work (downloads, speed tests) spreads over: the first non-empty tier.
    pub fn auto_links(&self) -> Vec<Arc<Link>> {
        self.tiers(self.eligible()).into_iter().find(|t| !t.is_empty()).unwrap_or_default()
    }

    /// Whether automatic traffic is going to backup networks now (no balanced network can carry it).
    pub fn backup_in_use(&self) -> bool {
        self.auto_links().first().is_some_and(|l| l.priority() == Priority::Backup)
    }

    /// The healthy link with the fewest connections for its weight, from the best tier.
    pub fn pick(&self, skip: &[String]) -> Option<Arc<Link>> {
        self.pick_from(self.eligible().into_iter().filter(|l| !skip.contains(&l.id())).collect())
    }

    /// The same, inside a torrent's selection. An empty selection uses automatic routing.
    pub(crate) fn pick_torrent_link(&self, networks: &[String]) -> Option<Arc<Link>> {
        self.pick_from(self.eligible().into_iter()
            .filter(|link| networks.is_empty() || networks.contains(&link.id()))
            .collect())
    }

    /// The same, among these networks.
    pub(crate) fn pick_from(&self, pool: Vec<Arc<Link>>) -> Option<Arc<Link>> {
        // Ties rotate, so short back-to-back connections spread too instead of all landing on
        // whichever network happens to be listed first.
        let start = self.rotate.fetch_add(1, Ordering::Relaxed) as usize;
        for tiered in self.tiers(pool) {
            let mut best: Option<(&Arc<Link>, f64)> = None;
            for i in 0..tiered.len() {
                let l = &tiered[(start + i) % tiered.len()];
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
            if !self.is_eligible(l) {
                if l.capped() {
                    bail!("{} reached its data limit", l.name());
                }
                bail!("{} can't be used right now", l.name());
            }
            let c = tokio::time::timeout(Duration::from_secs(10), l.dial(host, port)).await.map_err(|_| anyhow!("timed out"))??;
            return Ok((l.clone(), c));
        }
        self.dial_other(host, port, None).await
    }

    async fn dial_other(&self, host: &str, port: u16, attempted: Option<String>) -> Result<(Arc<Link>, Conn)> {
        let mut skip: Vec<_> = attempted.into_iter().collect();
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
            if connection_refused(&last) {
                break; // the far end answered: another link won't change that
            }
        }
        Err(last)
    }

    // ---- keeping links running ----

    async fn supervise_once(&self, found: &[Adapter], mut ready: Option<tokio::sync::oneshot::Sender<()>>) {
        use futures_util::StreamExt;
        let mut checks: futures_util::stream::FuturesUnordered<_> = self.links().into_iter().map(|link| {
            let name = link.cfg.read().unwrap().adapter.clone();
            let adapter = found.iter().find(|a| a.name.eq_ignore_ascii_case(&name)).cloned();
            async move {
                self.supervise_link(link.clone(), adapter).await;
                link
            }
        }).collect();
        while let Some(link) = checks.next().await {
            // a backup that answers first must not get the downloads the main networks should carry
            if ready.is_some() && link.priority() != Priority::Backup && link.state() == LinkState::Up && self.is_eligible(&link) {
                let _ = ready.take().unwrap().send(());
            }
        }
        if let Some(ready) = ready {
            let _ = ready.send(());
        }
    }

    async fn supervise_link(&self, link: Arc<Link>, adapter: Option<Adapter>) {
        struct Checking<'a>(&'a AtomicBool);
        impl Drop for Checking<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        if self.stopping() || link.checking.swap(true, Ordering::Acquire) {
            return;
        }
        let _checking = Checking(&link.checking);
        let cfg = link.cfg.read().unwrap().clone();
        let previous = link.adapter.read().unwrap().clone();
        // A newly available adapter needs a fresh check, even if it reconnects with the old IP.
        let changed = match (&previous, &adapter) {
            (Some(p), Some(a)) => p.key != a.key || p.index != a.index || p.ipv4 != a.ipv4 || p.gateway != a.gateway,
            (None, None) => false,
            _ => true,
        };
        if changed {
            link.stop_transports();
            link.idle_checks.store(0, Ordering::Relaxed);
            *link.probed_at.write().unwrap() = None;
        }

        if let Some(a) = &adapter {
            if link.allowance().is_none_or(|al| al.key != a.key) {
                *link.allowance.write().unwrap() = Some(self.quotas.get(&a.key));
            }
            if cfg.uplink.as_deref() != Some(a.key.as_str()) {
                if let Err(e) = self.remember_uplink(&link, &a.key) {
                    tracing::warn!("Couldn't save the connection identity for {}: {e:#}", link.name());
                }
            }
        } else if link.allowance().is_none() {
            // not plugged in: its budget still applies (and shows) from the last time it was
            if let Some(k) = &cfg.uplink {
                *link.allowance.write().unwrap() = Some(self.quotas.get(k));
            }
        }
        *link.adapter.write().unwrap() = adapter.clone();

        if !link.enabled() {
            link.stop_transports();
            link.set_state(LinkState::Paused);
            return;
        }
        if cfg.vpn.as_deref().is_some_and(|f| !valid_tunnel_filename(f)) {
            link.set_state(LinkState::Error("Invalid VPN config filename".into()));
            return;
        }
        if link.capped() {
            // nothing more over this uplink until the budget resets: no tunnel, no probes
            link.stop_transports();
            link.set_state(LinkState::Capped);
            return;
        }
        if link.state() == LinkState::Capped {
            link.set_state(LinkState::Connecting);
        }
        let Some(adapter) = adapter else {
            link.stop_transports();
            if link.state() != LinkState::NoAdapter {
                self.emit("down", format!("{}: {} is not connected", cfg.name, cfg.adapter));
                link.set_state(LinkState::NoAdapter);
            }
            return;
        };
        if cfg.vpn.is_none() {
            let s = self.settings.read().unwrap();
            if self.stopping() || !s.links.iter().any(|l| l.id == cfg.id) || !link.enabled() {
                return;
            }
            link.set_named_direct(true);
            link.set_direct_allowed(Self::direct_allowed(&s));
        }
        if cfg.vpn.is_some() {
            {
                let mut running = link.tunnel.write().unwrap();
                if running.as_ref().is_some_and(Tunnel::is_closed) {
                    running.take();
                    link.note_route_change();
                }
            }
            let running = link.tunnel.read().unwrap().clone();
            match running {
                None => {
                    if !matches!(link.state(), LinkState::Error(_)) {
                        link.set_state(LinkState::Connecting);
                    }
                    match self.start_tunnel(&link, &adapter).await {
                        Ok(t) => {
                            if !self.install_tunnel(&link, &cfg.id, t) {
                                return;
                            }
                        }
                        Err(e) => {
                            let state = LinkState::Error(format!("{e:#}"));
                            if link.state() != state {
                                self.emit("error", format!("{}: {e:#}", cfg.name));
                                link.set_state(state);
                            }
                            return;
                        }
                    }
                }
                Some(t) if !t.healthy() => {
                    if t.endpoint_retry_due()
                        && let Some(conf) = self.read_conf(&link)
                        && conf.endpoint.parse::<SocketAddr>().is_err()
                        && let Ok(ep) = wg::resolve_endpoint(&conf.endpoint, &adapter.pin()).await
                        && ep != t.endpoint()
                        && let Ok(new) = Tunnel::start(&link.name(), &conf, ep, &adapter.pin(), link.allowance()).await
                    {
                        self.install_tunnel(&link, &cfg.id, new);
                    }
                    if self.stopping() || !link.enabled() || link.capped() {
                        return;
                    }
                    if link.state() == LinkState::Up {
                        self.emit("down", format!("{}: tunnel lost its connection", cfg.name));
                    }
                    link.set_state(LinkState::Connecting);
                    return;
                }
                Some(_) => {}
            }
        }
        if self.is_eligible(&link) || self.named_by_app(&link) {
            self.check_internet(&link).await;
        } else if cfg.vpn.is_none() && link.state() == LinkState::NoAdapter {
            link.set_state(LinkState::Connecting);
        }
    }

    fn install_tunnel(&self, link: &Link, id: &str, tunnel: Tunnel) -> bool {
        let s = self.settings.read().unwrap();
        if self.stopping() || !s.links.iter().any(|l| l.id == id) || !link.enabled() || link.capped() {
            tunnel.shutdown();
            return false;
        }
        let mut running = link.tunnel.write().unwrap();
        if let Some(old) = running.replace(tunnel) {
            old.shutdown();
        }
        link.note_route_change();
        true
    }

    /// A program's rule names it, which allows it for that program whatever the others may use.
    fn named_by_app(&self, l: &Link) -> bool {
        let id = l.id();
        l.enabled() && !l.capped() && self.settings.read().unwrap().apps.iter().any(|a| a.enabled && a.networks.contains(&id))
    }

    fn remember_uplink(&self, link: &Link, key: &str) -> Result<()> {
        let mut s = self.settings.write().unwrap();
        let mut next = s.clone();
        let id = link.id();
        let Some(cfg) = next.links.iter_mut().find(|l| l.id == id) else { return Ok(()) };
        cfg.uplink = Some(key.into());
        self.persist(&next)?;
        link.cfg.write().unwrap().uplink = Some(key.into());
        *s = next;
        Ok(())
    }

    async fn start_tunnel(&self, link: &Link, adapter: &Adapter) -> Result<Tunnel> {
        let conf = self.read_conf(link).ok_or_else(|| anyhow!("its WireGuard config is missing"))?;
        *link.provider.write().unwrap() = conf.provider().into();
        let pin = adapter.pin();
        let ep = wg::resolve_endpoint(&conf.endpoint, &pin).await?;
        Tunnel::start(&link.name(), &conf, ep, &pin, link.allowance()).await
    }

    /// Marks a link Up once something gets out through it, re-checking every 15 s. A network
    /// marked as a hotspot is checked less and less often while it sits idle (up to every 5
    /// minutes), so the phone's radio can sleep; any traffic, change or failure resets that.
    async fn check_internet(&self, link: &Arc<Link>) {
        // Keep the configuration and the check timestamp together. Updating the target
        // takes the same locks in the same order and clears the timestamp.
        let (revision, target) = {
            let cfg = link.cfg.read().unwrap();
            let up = link.state() == LinkState::Up;
            let rx = link.rx.load(Ordering::Relaxed);
            let tx = link.tx.load(Ordering::Relaxed);
            let received = rx != link.probed_rx.load(Ordering::Relaxed);
            let sent = tx != link.probed_tx.load(Ordering::Relaxed);
            let mut last_check = link.probed_at.write().unwrap();
            let fresh_check = last_check.is_none();
            if fresh_check || !up || cfg.hotspot && (received || sent) {
                link.idle_checks.store(0, Ordering::Relaxed);
            }
            let every = if !up {
                4
            } else if cfg.hotspot {
                (UP_RECHECK_SECS << link.idle_checks.load(Ordering::Relaxed).min(5)).min(IDLE_RECHECK_MAX_SECS)
            } else {
                UP_RECHECK_SECS
            };
            if last_check.is_some_and(|at| at.elapsed() <= Duration::from_secs(every)) {
                return;
            }
            *last_check = Some(Instant::now());
            link.probed_rx.store(rx, Ordering::Relaxed);
            link.probed_tx.store(tx, Ordering::Relaxed);

            // Traffic can stand in for a periodic check. Following an invalidation, the
            // counters may still include bytes from the old adapter or target.
            if !fresh_check && up && received {
                link.idle_checks.store(0, Ordering::Relaxed);
                return;
            }
            if up && cfg.hotspot && !sent {
                link.idle_checks.fetch_add(1, Ordering::Relaxed);
            }
            (link.route_revision(), cfg.health_target)
        };
        let named = self.named_by_app(link);
        let ok = link.probe(named, target).await;
        self.apply_probe_result(link, revision, named, ok);
    }

    fn apply_probe_result(&self, link: &Link, revision: u64, was_named: bool, ok: bool) {
        let settings = self.settings.read().unwrap();
        if !self.probe_result_current(link, &settings, revision, was_named) {
            *link.probed_at.write().unwrap() = None;
            return;
        }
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

    fn probe_result_current(&self, link: &Link, settings: &Settings, revision: u64, was_named: bool) -> bool {
        if self.stopping() || !link.enabled() || link.capped() || link.route_revision() != revision {
            return false;
        }
        let id = link.id();
        let Some(cfg) = settings.links.iter().find(|cfg| cfg.id == id) else {
            return false;
        };
        cfg.vpn.is_some()
            || Self::direct_allowed(settings)
            || (was_named && settings.apps.iter().any(|rule| rule.enabled && rule.networks.contains(&id)))
    }

    // ---- routes: app profiles and site rules ----

    /// Opens the doors of the profiles there are, closes the ones of removed profiles.
    async fn sync_doors(self: &Arc<Engine>) {
        let _change = self.listener_change.lock().await;
        if self.stopping() {
            return;
        }
        let profiles = self.settings().profiles;
        {
            let mut doors = self.doors.lock().unwrap();
            doors.retain(|id, (port, task)| {
                let keep = profiles.iter().any(|p| &p.id == id && p.port == *port);
                if !keep {
                    task.abort();
                }
                keep
            });
        }
        for p in profiles {
            if self.doors.lock().unwrap().contains_key(&p.id) {
                continue;
            }
            let bound = std::net::TcpListener::bind(("127.0.0.1", p.port)).and_then(|l| {
                l.set_nonblocking(true)?;
                tokio::net::TcpListener::from_std(l)
            });
            match bound {
                Ok(l) => {
                    self.use_profile_door(&p.id, p.port, l);
                }
                Err(err) => {
                    let msg = format!("Port {} is in use by another program: pick another", p.port);
                    tracing::warn!("profile {}: {err}", p.name);
                    self.door_errors.lock().unwrap().insert(p.id.clone(), msg);
                }
            }
        }
    }

    fn use_profile_door(self: &Arc<Self>, id: &str, port: u16, listener: tokio::net::TcpListener) {
        let mut doors = self.doors.lock().unwrap();
        if self.stopping() {
            return;
        }
        let task = tokio::spawn(crate::socks::serve_door(listener, Arc::downgrade(self), crate::socks::Door::Profile(id.into())));
        if let Some((_, old)) = doors.insert(id.into(), (port, task)) {
            old.abort();
        }
        self.door_errors.lock().unwrap().remove(id);
    }

    pub fn door_open(&self, id: &str) -> bool {
        self.doors.lock().unwrap().contains_key(id)
    }

    fn check_route(&self, r: &crate::routing::Route) -> Result<()> {
        if let crate::routing::Route::Link { id, .. } = r {
            if self.link(id).is_none() {
                bail!("That network doesn't exist anymore");
            }
        }
        Ok(())
    }

    /// Adds or changes an app profile. A port of 0 picks the next free one from 1081.
    pub async fn save_profile(self: &Arc<Engine>, id: Option<String>, name: &str, port: u16, route: crate::routing::Route) -> Result<String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 40 {
            bail!("Give the profile a short name");
        }
        self.check_route(&route)?;
        anyhow::ensure!(route != crate::routing::Route::Same, "Same exit is available for site rules");
        let _change = self.listener_change.lock().await;
        let s = self.settings();
        if let Some(id) = &id {
            anyhow::ensure!(s.profiles.iter().any(|p| p.id == *id), "The proxy profile was removed");
        }
        let main_port = s.listen.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()).unwrap_or(0);
        let others: Vec<&crate::routing::Profile> = s.profiles.iter().filter(|p| Some(&p.id) != id.as_ref()).collect();
        if id.is_none() && s.profiles.len() >= crate::routing::MAX_PROFILES {
            bail!("Up to {} profiles", crate::routing::MAX_PROFILES);
        }
        let free = |p| p != main_port && !others.iter().any(|o| o.port == p);
        let id = id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let (port, listener) = if port == 0 {
            let (port, listener) = (1081..=65535).filter(|p| free(*p))
                .find_map(|p| std::net::TcpListener::bind(("127.0.0.1", p)).ok().map(|l| (p, l)))
                .ok_or_else(|| anyhow!("no free port"))?;
            (port, Some(listener))
        } else {
            if port < 1024 {
                bail!("Use a port from 1024 up");
            }
            if !free(port) {
                bail!("Port {port} is already used by TwinTunnel");
            }
            let already_open = self.doors.lock().unwrap().get(&id).is_some_and(|(p, _)| *p == port);
            let listener = if already_open {
                None
            } else {
                Some(std::net::TcpListener::bind(("127.0.0.1", port)).with_context(|| format!("Can't use port {port}. Pick another port"))?)
            };
            (port, listener)
        };
        let listener = listener.map(|l| {
            l.set_nonblocking(true)?;
            tokio::net::TcpListener::from_std(l)
        }).transpose()?;
        let p = crate::routing::Profile { id: id.clone(), name: name.into(), port, route };
        self.update_settings(|s| match s.profiles.iter_mut().find(|x| x.id == id) {
            Some(x) => *x = p,
            None => s.profiles.push(p),
        })?;
        if let Some(listener) = listener {
            self.use_profile_door(&id, port, listener);
        }
        Ok(id)
    }

    pub async fn remove_profile(self: &Arc<Engine>, id: &str) -> Result<()> {
        let _change = self.listener_change.lock().await;
        self.update_settings(|s| s.profiles.retain(|p| p.id != id))?;
        if let Some((_, task)) = self.doors.lock().unwrap().remove(id) {
            task.abort();
        }
        self.door_errors.lock().unwrap().remove(id);
        Ok(())
    }

    pub(crate) fn note_profile_error(&self, id: &str, error: String) {
        let s = self.settings.read().unwrap();
        if s.profiles.iter().any(|p| p.id == id) {
            self.door_errors.lock().unwrap().insert(id.into(), error);
        }
    }

    /// Adds or changes a site rule.
    pub fn save_rule(&self, id: Option<String>, host: &str, route: crate::routing::Route) -> Result<String> {
        let host = crate::routing::normalize(host).ok_or_else(|| anyhow!("Enter a site like example.com"))?;
        self.check_route(&route)?;
        if route == crate::routing::Route::Auto {
            bail!("Pick a network, or Same exit");
        }
        let saved_id = id.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        self.update_settings_checked(|s| {
            let index = if let Some(id) = &id {
                Some(s.rules.iter().position(|r| r.id == *id).context("The site rule was removed")?)
            } else {
                anyhow::ensure!(s.rules.len() < crate::routing::MAX_RULES, "Up to {} site rules", crate::routing::MAX_RULES);
                None
            };
            if s.rules.iter().any(|r| crate::routing::matches(&r.host, &host) && crate::routing::matches(&host, &r.host) && Some(&r.id) != id.as_ref()) {
                bail!("There's already a rule for {host}");
            }
            let r = crate::routing::Rule { id: saved_id.clone(), host, route };
            if let Some(i) = index {
                s.rules[i] = r;
            } else {
                s.rules.push(r);
            }
            Ok(())
        })?;
        Ok(saved_id)
    }

    pub fn remove_rule(&self, id: &str) -> Result<()> {
        self.update_settings(|s| s.rules.retain(|r| r.id != id))?;
        Ok(())
    }

    /// Bulk traffic (torrent peers) on automatic routes: while call and game protection sees one
    /// on a network, new bulk connections go to the other networks if there are any.
    /// A connection for the app's own use (a download, a torrent peer), routed as the SOCKS door
    /// would route it, but without the loopback hop through the proxy.
    pub async fn open(self: &Arc<Self>, pinned: Option<&Arc<Link>>, bulk: bool, host: &str, port: u16) -> Result<crate::link::Metered> {
        use crate::wg::{Window, WINDOW};
        let (link, conn) = match pinned {
            Some(l) => WINDOW.scope(if bulk { Window::Narrow } else { Window::Wide }, self.dial(Some(l), host, port)).await?,
            None => WINDOW.scope(if bulk { Window::Narrow } else { Window::Normal }, self.dial_routed(&crate::socks::Door::Main, host, port, bulk)).await?,
        };
        let forget = bulk.then(|| self.track_peer(host, port, link.name()));
        Ok(crate::link::Metered::new(conn, link, forget))
    }

    pub(crate) async fn open_torrent(
        self: &Arc<Self>,
        networks: &[String],
        host: &str,
        port: u16,
    ) -> Result<crate::link::Metered> {
        let (link, conn) = self.dial_torrent(networks, host, port).await?;
        let forget = self.track_peer(host, port, link.name());
        Ok(crate::link::Metered::new(conn, link, Some(forget)))
    }

    pub(crate) async fn open_torrent_tracker(
        &self,
        networks: &[String],
        host: &str,
        port: u16,
    ) -> Result<crate::link::Metered> {
        let pinned = if networks.is_empty() {
            None
        } else {
            self.site_pin(host, None).filter(|(_, fallback)| !fallback).map(|(id, _)| [id])
        };
        let networks = if let Some(ids) = &pinned {
            anyhow::ensure!(networks.contains(&ids[0]), "The tracker's site rule requires a network outside this selection");
            ids
        } else {
            networks
        };
        let (link, conn) = self.dial_torrent(networks, host, port).await?;
        Ok(crate::link::Metered::new(conn, link, None))
    }

    async fn dial_torrent(&self, networks: &[String], host: &str, port: u16) -> Result<(Arc<Link>, Conn)> {
        let dial = async {
            if networks.is_empty() {
                return self.dial_routed(&crate::socks::Door::Main, host, port, true).await;
            }
            let mut attempted = vec![];
            let mut last = anyhow!("None of this torrent's selected networks can carry traffic");
            for _ in 0..2 {
                let pool: Vec<_> = self.eligible().into_iter().filter(|link| {
                    let id = link.id();
                    networks.contains(&id) && !attempted.contains(&id)
                }).collect();
                let quiet = pool.iter().filter(|link| !self.realtime_on(link)).cloned().collect();
                let Some(link) = self.pick_from(quiet).or_else(|| self.pick_from(pool)) else { break };
                attempted.push(link.id());
                let result = async {
                    if link.is_vpn() {
                        return self.dial(Some(&link), host, port).await;
                    }
                    // Using system DNS for a named direct tracker could leave through another link.
                    let ip = self.resolve_torrent_host(&link, host, true).await?;
                    self.dial(Some(&link), &ip.to_string(), port).await
                }.await;
                match result {
                    Ok(connection) => return Ok(connection),
                    Err(e) if connection_refused(&e) => return Err(e),
                    Err(e) => {
                        link.failures.fetch_add(1, Ordering::Relaxed);
                        last = e;
                    }
                }
            }
            Err(last)
        };
        crate::wg::WINDOW.scope(crate::wg::Window::Narrow, dial).await
    }

    pub(crate) async fn resolve_torrent_host(&self, link: &Arc<Link>, host: &str, selected: bool) -> Result<IpAddr> {
        anyhow::ensure!(self.is_eligible(link), "The tracker network is unavailable");
        if !selected || link.is_vpn() {
            return link.resolve(host).await;
        }
        if let Ok(ip) = host.trim_matches(['[', ']']).parse() {
            return Ok(ip);
        }
        let adapter = link.adapter.read().unwrap().clone().context("The tracker network is disconnected")?;
        let pin = adapter.pin();
        let permitted = link.direct.read().unwrap().clone();
        tokio::select! {
            biased;
            _ = permitted.cancelled() => bail!("The tracker network is unavailable"),
            result = crate::wg::dns::resolve_direct(host, &pin) => result.map(IpAddr::V4),
        }
    }

    pub(crate) fn track_peer(self: &Arc<Self>, host: &str, port: u16, network: String) -> Box<dyn FnOnce() + Send> {
        let key = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
        *self.routes.lock().unwrap().entry(key.clone()).or_default().entry(network.clone()).or_default() += 1;
        let weak = Arc::downgrade(self);
        Box::new(move || {
            if let Some(e) = weak.upgrade() {
                let mut routes = e.routes.lock().unwrap();
                if let Some(networks) = routes.get_mut(&key) {
                    if let Some(n) = networks.get_mut(&network) {
                        *n -= 1;
                        if *n == 0 {
                            networks.remove(&network);
                        }
                    }
                    if networks.is_empty() {
                        routes.remove(&key);
                    }
                }
            }
        })
    }

    pub async fn dial_bulk(&self, host: &str, port: u16) -> Result<(Arc<Link>, Conn)> {
        let busy: Vec<String> = self.links().iter().filter(|l| self.realtime_on(l)).map(|l| l.id()).collect();
        if !busy.is_empty() && let Some(l) = self.pick(&busy) {
            if let Ok(Ok(c)) = tokio::time::timeout(Duration::from_secs(10), l.dial(host, port)).await {
                return Ok((l, c));
            }
        }
        self.dial(None, host, port).await
    }

    pub(crate) fn site_pin(&self, host: &str, origin: Option<&str>) -> Option<(String, bool)> {
        crate::routing::site_pin(&self.settings.read().unwrap().rules, host, origin)
    }

    /// Opens a connection the way the door it came through and the site rules say. A route that
    /// requires a network fails when that network can't carry traffic; it never moves elsewhere.
    pub async fn dial_routed(&self, door: &crate::socks::Door, host: &str, port: u16, bulk: bool) -> Result<(Arc<Link>, Conn)> {
        use crate::routing::Route;
        let (route, slot) = {
            let s = self.settings.read().unwrap();
            let profile_route = match door {
                crate::socks::Door::Profile(pid) => Some(s.profiles.iter().find(|p| &p.id == pid)
                    .ok_or_else(|| anyhow!("The proxy profile was removed"))?.route.clone()),
                _ => None,
            };
            match profile_route {
                Some(r) if r != Route::Auto => (r, None),
                _ => match crate::routing::rule_for(&s.rules, host) {
                    Some(rule) => (rule.route.clone(), (rule.route == Route::Same).then(|| self.affinity.slot(&rule.id))),
                    None => (Route::Auto, None),
                },
            }
        };
        match route {
            Route::Auto if bulk => self.dial_bulk(host, port).await,
            Route::Auto => self.dial(None, host, port).await,
            Route::Link { id, fallback } => match self.link(&id) {
                Some(l) if self.is_eligible(&l) => match self.dial(Some(&l), host, port).await {
                    Err(_) if fallback => self.dial_other(host, port, Some(id)).await,
                    r => r,
                },
                Some(_) | None if fallback => self.dial(None, host, port).await,
                Some(l) => {
                    let why = if l.capped() { "reached its data limit" } else if !l.enabled() { "is paused" } else { "can't be used right now" };
                    bail!("{} {why}, and this route requires it", l.name())
                }
                None => bail!("the network this route requires was removed"),
            },
            Route::Same => {
                let slot = slot.ok_or_else(|| anyhow!("Same exit requires a site rule"))?;
                let mut first = None;
                let first_result = &mut first;
                let exit = slot.get_or_try_init(|| async move {
                    let (l, c) = self.dial(None, host, port).await?;
                    let id = Mutex::new(Arc::<str>::from(l.id()));
                    *first_result = Some((l, c));
                    Ok::<_, anyhow::Error>(id)
                }).await?;
                if let Some(found) = first {
                    return Ok(found);
                }
                let previous = exit.lock().unwrap().clone();
                if let Some(link) = self.link(&previous) {
                    match self.dial(Some(&link), host, port).await {
                        Ok(found) => return Ok(found),
                        Err(e) if connection_refused(&e) => return Err(e),
                        Err(_) => {}
                    }
                }
                let (l, c) = self.dial_other(host, port, Some(previous.to_string())).await?;
                let chosen = {
                    let mut current = exit.lock().unwrap();
                    if Arc::ptr_eq(&current, &previous) {
                        *current = Arc::from(l.id());
                    }
                    current.clone()
                };
                // another connection picked the new exit first: join it there
                match self.link(&chosen).filter(|other| other.id() != l.id()) {
                    Some(other) => {
                        drop(c);
                        self.dial(Some(&other), host, port).await
                    }
                    None => Ok((l, c)),
                }
            }
        }
    }

    // ---- SOCKS5 proxy ----

    pub async fn restart_proxy(self: &Arc<Engine>) {
        let _change = self.listener_change.lock().await;
        if self.stopping.load(Ordering::SeqCst) || self.proxy.lock().unwrap().is_some() {
            return;
        }
        if let Err(e) = self.open_proxy().await {
            let msg = e.to_string();
            self.emit("error", msg.clone());
            *self.proxy_error.write().unwrap() = Some(msg);
        }
    }

    async fn open_proxy(self: &Arc<Engine>) -> Result<()> {
        let listen = self.settings().listen;
        let addr = proxy_address(&listen).map_err(|e| anyhow!("Other programs can't use the proxy. {e}"))?;
        let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| anyhow!(proxy_bind_error(&listen, &e)))?;
        self.use_proxy(listener);
        Ok(())
    }

    fn use_proxy(self: &Arc<Engine>, listener: tokio::net::TcpListener) {
        let mut proxy = self.proxy.lock().unwrap();
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        let old = proxy.replace(tokio::spawn(crate::socks::serve(listener, Arc::downgrade(self))));
        if let Some(h) = old {
            h.abort();
        }
        *self.proxy_error.write().unwrap() = None;
    }

    /// Tries the proxy's port again, quietly, while it couldn't be opened.
    async fn retry_proxy(self: &Arc<Engine>) {
        let _change = self.listener_change.lock().await;
        if !self.stopping.load(Ordering::SeqCst) && self.proxy_error().is_some() && self.open_proxy().await.is_ok() {
            self.emit("info", format!("Other programs can use the proxy again on {}", self.settings().listen));
        }
    }

    async fn open_internal(self: &Arc<Engine>) {
        match tokio::net::TcpListener::bind(("127.0.0.1", 0)).await {
            Ok(l) => {
                if let Ok(a) = l.local_addr() {
                    let _ = self.internal.set(a.to_string());
                    *self.internal_task.lock().unwrap() = Some(tokio::spawn(crate::socks::serve_door(
                        l, Arc::downgrade(self), crate::socks::Door::Internal,
                    )));
                }
            }
            Err(e) => tracing::error!("no internal proxy port: {e}"),
        }
    }

    pub(crate) async fn pinned_proxy(self: &Arc<Self>, id: &str) -> Result<String> {
        let _change = self.listener_change.lock().await;
        if self.stopping() || self.link(id).is_none() {
            bail!("The network is unavailable");
        }
        if let Some((addr, _)) = self.pinned.lock().unwrap().get(id) {
            return Ok(addr.clone());
        }
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?.to_string();
        let mut pinned = self.pinned.lock().unwrap();
        if self.stopping.load(Ordering::SeqCst) || self.link(id).is_none() {
            bail!("The network is unavailable");
        }
        let task = tokio::spawn(crate::socks::serve_pinned(listener, Arc::downgrade(self), id.into()));
        pinned.insert(id.into(), (addr.clone(), task));
        Ok(addr)
    }

    #[cfg(target_os = "android")]
    pub(crate) fn vpn_proxy_addr(&self) -> Option<&str> {
        self.internal_proxy_addr()
    }

    pub(crate) fn internal_proxy_addr(&self) -> Option<&str> {
        self.internal_task.lock().unwrap().as_ref().filter(|task| !task.is_finished())?;
        self.internal.get().map(String::as_str)
    }

    pub(crate) fn new_torrent_route(&self, networks: &[String]) -> Arc<TorrentRoute> {
        let route = Arc::new(TorrentRoute {
            networks: networks.to_vec(),
            cancel: tokio_util::sync::CancellationToken::new(),
            password: uuid::Uuid::new_v4(),
        });
        let mut routes = self.torrent_tracker_routes.lock().unwrap();
        routes.retain(|_, route| route.strong_count() > 0);
        routes.insert(route.password, Arc::downgrade(&route));
        route
    }

    pub(crate) fn torrent_tracker_proxy(&self, route: &TorrentRoute) -> Result<String> {
        anyhow::ensure!(!self.stopping() && !route.cancel.is_cancelled(), "Tracker route expired");
        let listen = self.internal_proxy_addr().context("The torrent tracker proxy is unavailable")?;
        Ok(format!("socks5h://torrent:{}@{listen}", route.password.simple()))
    }

    pub(crate) fn torrent_tracker_route(&self, password: &[u8]) -> Option<Arc<TorrentRoute>> {
        if self.stopping() { return None; }
        let password = uuid::Uuid::try_parse_ascii(password).ok()?;
        self.torrent_tracker_routes.lock().unwrap().get(&password)?.upgrade()
            .filter(|route| !route.cancel.is_cancelled())
    }

    /// Where the app's own parts reach the proxy.
    pub fn proxy_addr(&self) -> String {
        self.internal.get().cloned().unwrap_or_else(|| {
            let serving = self.proxy.lock().unwrap().is_some();
            if serving { self.settings().listen } else { "127.0.0.1:0".into() }
        })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop_networks();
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

async fn supervisor(e: std::sync::Weak<Engine>, ready: tokio::sync::oneshot::Sender<()>) {
    let mut ready = Some(ready);
    let mut scan_after = Instant::now();
    let mut failures = 0u32;
    for round in 0u64.. {
        if round != 0 {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let Some(e) = e.upgrade() else { return };
        if e.stopping() {
            return;
        }
        if Instant::now() >= scan_after {
            match e.record_adapter_scan(adapters::list_checked()) {
                Ok(found) => {
                    failures = 0;
                    e.supervise_once(&found, ready.take()).await;
                }
                Err(error) => {
                    // Early at Windows sign-in the adapter query can fail while DHCP initializes.
                    // Retry the scan instead of treating a system error as physical disconnection.
                    if failures == 0 {
                        tracing::warn!(%error, "Could not enumerate network adapters; will retry");
                    }
                    failures = failures.saturating_add(1);
                    scan_after = Instant::now() + adapter_retry_after(failures);
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(());
                    }
                }
            }
        }
        if round != 0 && round % 15 == 0 {
            e.retry_proxy().await;
            e.sync_doors().await;
        }
    }
}

fn adapter_retry_after(failures: u32) -> Duration {
    Duration::from_secs((2u64 << failures.saturating_sub(1).min(4)).min(30))
}

async fn sampler(e: std::sync::Weak<Engine>) {
    let mut last: HashMap<String, (u64, u64)> = HashMap::new();
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let Some(e) = e.upgrade() else { return };
        if e.stopping.load(Ordering::SeqCst) {
            return;
        }
        let mut s = Sample { t: chrono::Utc::now().timestamp_millis(), down: HashMap::new(), up: HashMap::new(), online: Vec::new() };
        for l in e.links() {
            let (rx, tx) = (l.rx.load(Ordering::Relaxed), l.tx.load(Ordering::Relaxed));
            let (prx, ptx) = last.insert(l.id(), (rx, tx)).unwrap_or((rx, tx));
            let (dr, dt) = (rx.saturating_sub(prx), tx.saturating_sub(ptx));
            l.rx_rate.store(dr, Ordering::Relaxed);
            l.tx_rate.store(dt, Ordering::Relaxed);
            if l.enabled() && !l.capped() && l.state() == LinkState::Up {
                s.online.push(l.id());
            }
            s.down.insert(l.id(), dr);
            s.up.insert(l.id(), dt);
        }
        last.retain(|id, _| s.down.contains_key(id));
        {
            let mut h = e.history.lock().unwrap();
            h.push_back(s);
            while h.len() > 120 {
                h.pop_front();
            }
        }
        // call and game protection
        let protect = e.settings.read().unwrap().protect_realtime;
        let busy = if protect { e.realtime.tick() } else { Default::default() };
        for l in e.links() {
            let on = busy.contains(&l.id());
            if l.realtime.swap(on, Ordering::Relaxed) != on && on {
                e.emit("info", format!("A call or game is running over {}: downloads are easing off it", l.name()));
            }
        }
        let quotas = e.quotas.clone();
        let notices = tokio::task::spawn_blocking(move || quotas.tick()).await.unwrap_or_default();
        for n in notices {
            let (kind, key) = match &n {
                Notice::Warn(k) => ("info", k),
                Notice::Cut(k) => ("down", k),
                Notice::Reset(k) => ("info", k),
            };
            let names = e.names_on(key);
            let msg = match n {
                Notice::Warn(_) => format!("{names} used 80% of its data limit"),
                Notice::Cut(_) => format!("{names} reached its data limit. It's blocked until the limit resets or you raise it"),
                Notice::Reset(_) => format!("{names}: data limit reset for the new month"),
            };
            e.emit(kind, msg);
        }
    }
}

/// Copies both directions, counting bytes on the link, honouring half-close. Paced by the link's
/// speed limits; stops when its uplink reaches its data limit.
/// Each direction of a relayed connection copies through one buffer this big.
pub(crate) const RELAY_BUF: usize = 32 << 10;
pub(crate) const HALF_CLOSED: Duration = Duration::from_secs(600);

pub async fn relay<A>(client: A, upstream: Conn, link: &Arc<Link>)
where
    A: AsyncRead + AsyncWrite + Unpin,
{
    relay_counted(client, upstream, link, None).await;
}

pub(crate) async fn relay_counted<A>(client: A, upstream: Conn, link: &Arc<Link>, upload: Option<&AtomicU64>)
where
    A: AsyncRead + AsyncWrite + Unpin,
{
    link.active.fetch_add(1, Ordering::Relaxed);
    link.total.fetch_add(1, Ordering::Relaxed);
    let (mut cr, mut cw) = tokio::io::split(client);
    let token = upstream.stop_token();
    let (mut ur, mut uw) = tokio::io::split(upstream);
    let moved = AtomicU64::new(0);
    let up = async {
        relay_copy(&mut cr, &mut uw, Some(link), true, |n| {
            moved.fetch_add(n as u64, Ordering::Relaxed);
            link.tx.fetch_add(n as u64, Ordering::Relaxed);
            if let Some(counter) = upload {
                counter.fetch_add(n as u64, Ordering::Relaxed);
            }
        }).await?;
        uw.shutdown().await
    };
    let down = async {
        relay_copy(&mut ur, &mut cw, Some(link), false, |n| {
            moved.fetch_add(n as u64, Ordering::Relaxed);
            link.rx.fetch_add(n as u64, Ordering::Relaxed);
        }).await?;
        cw.shutdown().await
    };
    tokio::select! {
        biased;
        _ = token.cancelled() => {}
        _ = relay_halves(up, down, &moved, HALF_CLOSED) => {}
    }
    link.active.fetch_sub(1, Ordering::Relaxed);
}

pub(crate) async fn relay_copy(
    r: &mut (impl AsyncRead + Unpin),
    w: &mut (impl AsyncWrite + Unpin),
    link: Option<&Link>,
    up: bool,
    mut note: impl FnMut(usize),
) -> std::io::Result<()> {
    let mut buf = vec![0u8; RELAY_BUF];
    loop {
        let n = r.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        let read_wait = if up { None } else { link.and_then(|l| l.shaper.down.charge(n)) };
        let mut data = &buf[..n];
        while !data.is_empty() {
            if link.is_some_and(Link::capped) {
                return Err(std::io::ErrorKind::ConnectionAborted.into());
            }
            let n = w.write(data).await?;
            if n == 0 {
                return Err(std::io::ErrorKind::WriteZero.into());
            }
            note(n);
            data = &data[n..];
            if up && let Some(wait) = link.and_then(|l| l.shaper.up.charge(n)) {
                wait.await;
            }
        }
        if let Some(wait) = read_wait {
            wait.await;
        }
    }
}

async fn relay_halves(
    up: impl Future<Output = std::io::Result<()>>,
    down: impl Future<Output = std::io::Result<()>>,
    moved: &AtomicU64,
    idle: Duration,
) {
    tokio::pin!(up, down);
    let expire = async {
        let mut last = (moved.load(Ordering::Relaxed), tokio::time::Instant::now());
        loop {
            tokio::time::sleep(idle.min(Duration::from_secs(2))).await;
            let now = moved.load(Ordering::Relaxed);
            if now != last.0 {
                last = (now, tokio::time::Instant::now());
            } else if last.1.elapsed() >= idle {
                return;
            }
        }
    };
    tokio::select! {
        r = &mut up => if r.is_ok() { tokio::select! { _ = &mut down => {}, _ = expire => {} } },
        r = &mut down => if r.is_ok() { tokio::select! { _ = &mut up => {}, _ = expire => {} } },
    }
}

const TIERS: usize = 5;

/// Where a network ranks for automatic traffic (lower first; None = not now):
/// 0 balanced and up (a balanced network that came back after a drop waits out SETTLE while a
///   backup is up, so a flaky line doesn't make traffic flip back and forth);
/// 1 backups that are up; 2 balanced, up but still settling; 3 balanced whose internet check
/// failed; 4 backups whose check failed. A failed check is last because a check can be wrong.
pub fn tier_of(p: Priority, s: &LinkState, settled: bool, backup_up: bool) -> Option<usize> {
    match (p, s) {
        (Priority::Balanced, LinkState::Up) if settled || !backup_up => Some(0),
        (Priority::Backup, LinkState::Up) => Some(1),
        (Priority::Balanced, LinkState::Up) => Some(2),
        (Priority::Balanced, LinkState::NoInternet) => Some(3),
        (Priority::Backup, LinkState::NoInternet) => Some(4),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_engine() -> Arc<Engine> {
        Engine::load(&std::env::temp_dir().join(format!("tt-engine-{}", uuid::Uuid::new_v4()))).unwrap()
    }

    fn add_test_vpn(e: &Engine) -> String {
        let conf = WgConf {
            private_key: [1; 32],
            addresses: vec!["10.0.0.2".parse().unwrap()],
            dns: vec!["1.1.1.1".parse().unwrap()],
            mtu: 1280,
            peer_public: [2; 32],
            preshared: None,
            endpoint: "127.0.0.1:51820".into(),
            keepalive: 0,
            allow_ipv6: false,
        };
        e.save_new_link("VPN", "test", Some(&conf.to_text())).unwrap()
    }

    #[tokio::test]
    async fn torrent_allowlist_excludes_healthy_unselected_links_during_outages() {
        let engine = test_engine();
        let selected = engine.save_new_link("Selected", "offline fixture", None).unwrap();
        let unselected = engine.save_new_link("Unselected", "offline fixture", None).unwrap();
        let selected_link = engine.link(&selected).unwrap();
        let unselected_link = engine.link(&unselected).unwrap();
        selected_link.set_state(LinkState::Up);
        unselected_link.set_state(LinkState::Up);
        let selection = [selected.clone()];

        assert_eq!(engine.pick_torrent_link(&selection).unwrap().id(), selected);
        assert!(engine.pick_torrent_link(&["gone".into()]).is_none());

        selected_link.set_state(LinkState::NoAdapter);
        assert!(engine.pick_torrent_link(&selection).is_none());
        assert_eq!(engine.pick_torrent_link(&[]).unwrap().id(), unselected);
        assert!(engine.open_torrent(&selection, "192.0.2.1", 6881).await.is_err());
        assert!(engine.open_torrent_tracker(&selection, "tracker.invalid", 80).await.is_err());
        assert_eq!(unselected_link.failures.load(Ordering::Relaxed), 0);

        selected_link.set_state(LinkState::Up);
        selected_link.cfg.write().unwrap().enabled = false;
        assert!(engine.pick_torrent_link(&selection).is_none());
        selected_link.cfg.write().unwrap().enabled = true;

        engine.remember_uplink(&selected_link, "offline-uplink").unwrap();
        let allowance = engine.quotas.get("offline-uplink");
        *selected_link.allowance.write().unwrap() = Some(allowance.clone());
        assert_eq!(crate::quota::Allowance::account(Some(&allowance), 1024, || ((), 1024)), Some(()));
        engine.set_budget(&selected, Some(1024), 1).unwrap();
        assert!(selected_link.capped());
        assert!(engine.pick_torrent_link(&selection).is_none());
        assert_eq!(engine.pick_torrent_link(&[selected, unselected.clone()]).unwrap().id(), unselected);

        let dir = engine.dir.clone();
        drop(engine);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn health_check_defaults_and_custom_targets_are_compatible() {
        let engine = test_engine();
        let id = engine.save_new_link("Offline", "fixture", None).unwrap();
        let link = engine.link(&id).unwrap();
        let legacy = serde_json::to_value(&*link.cfg.read().unwrap()).unwrap();
        assert!(legacy.get("health_target").is_none());
        assert!(serde_json::from_value::<LinkConfig>(legacy).unwrap().health_target.is_none());
        let target = "192.0.2.2:443";
        engine.update_link(&id, LinkPatch {
            health_target: Some(target.into()),
            ..Default::default()
        }).unwrap();
        assert_eq!(parse_health_target(target).unwrap(), link.cfg.read().unwrap().health_target);
        for invalid in ["fixture.invalid:443", "127.0.0.1:443", "0.0.0.0:443", "192.0.2.2:0", "[::1]:443", "224.0.0.1:443"] {
            assert!(engine.update_link(&id, LinkPatch {
                health_target: Some(invalid.into()),
                ..Default::default()
            }).is_err());
        }
        assert_eq!(parse_health_target(target).unwrap(), engine.settings().links[0].health_target);
        engine.update_link(&id, LinkPatch { health_target: Some(" ".into()), ..Default::default() }).unwrap();
        assert_eq!(link.cfg.read().unwrap().health_target, None);
        let _ = std::fs::remove_dir_all(&engine.dir);
    }

    #[test]
    fn late_health_results_do_not_overwrite_new_routes_or_targets() {
        let engine = test_engine();
        let id = engine.save_new_link("Offline", "fixture", None).unwrap();
        let link = engine.link(&id).unwrap();
        link.set_state(LinkState::Up);
        *link.probed_at.write().unwrap() = Some(Instant::now());
        let old_target = link.route_revision();
        engine.update_link(&id, LinkPatch { health_target: Some("192.0.2.2:443".into()), ..Default::default() }).unwrap();
        assert!(link.probed_at.read().unwrap().is_none());
        engine.apply_probe_result(&link, old_target, false, false);
        assert_eq!(link.state(), LinkState::Up);
        let old_route = link.route_revision();
        link.stop_transports();
        link.set_state(LinkState::Connecting);
        engine.apply_probe_result(&link, old_route, false, true);
        assert_eq!(link.state(), LinkState::Connecting);
        engine.apply_probe_result(&link, link.route_revision(), false, true);
        assert_eq!(link.state(), LinkState::Up);
        let _ = std::fs::remove_dir_all(&engine.dir);
    }

    #[tokio::test]
    async fn fresh_health_check_does_not_reuse_traffic_from_the_previous_target() {
        let engine = test_engine();
        let id = engine.save_new_link("Offline", "fixture", None).unwrap();
        let link = engine.link(&id).unwrap();
        assert!(link.adapter.read().unwrap().is_none());
        link.set_state(LinkState::Up);
        *link.probed_at.write().unwrap() = Some(Instant::now() - Duration::from_secs(UP_RECHECK_SECS + 1));
        link.rx.store(200, Ordering::Relaxed);

        // Recent bytes can still satisfy a scheduled check on the existing route.
        engine.check_internet(&link).await;
        assert_eq!(link.state(), LinkState::Up);
        assert_eq!(link.probed_rx.load(Ordering::Relaxed), 200);

        link.rx.store(400, Ordering::Relaxed);
        engine.update_link(&id, LinkPatch {
            health_target: Some("192.0.2.2:443".into()),
            ..Default::default()
        }).unwrap();
        // Those later bytes also belong to the previous check. A real check fails immediately
        // because no adapter is installed in this fixture, so this test cannot create a socket.
        engine.check_internet(&link).await;
        assert_eq!(link.state(), LinkState::NoInternet);
        let _ = std::fs::remove_dir_all(&engine.dir);
    }

    #[test]
    fn adapter_inventory_keeps_the_last_scan_until_disconnection_is_confirmed() {
        let engine = test_engine();
        let adapter = Adapter {
            name: "Fixture Ethernet".into(),
            description: String::new(),
            index: 1,
            ipv4: "192.0.2.2".parse().unwrap(),
            kind: adapters::Kind::Ethernet,
            gateway: true,
            key: "fixture".into(),
        };
        let found = engine.record_adapter_scan(Ok(vec![adapter])).unwrap();
        assert_eq!(found.len(), 1);
        assert!(!engine.adapter_inventory().1);
        assert!(engine.record_adapter_scan(Err(std::io::ErrorKind::NotConnected.into())).is_err());
        let (cached, stale) = engine.adapter_inventory();
        assert!(stale);
        assert!(Arc::ptr_eq(&cached, &found));
        engine.record_adapter_scan(Ok(vec![])).unwrap();
        let (cached, stale) = engine.adapter_inventory();
        assert!(!stale);
        assert!(cached.is_empty());
        let _ = std::fs::remove_dir_all(&engine.dir);
    }

    #[test]
    fn failed_adapter_scans_retry_with_a_bounded_delay() {
        assert_eq!((1..=6).map(|count| adapter_retry_after(count).as_secs()).collect::<Vec<_>>(), [2, 4, 8, 16, 30, 30]);
    }

    #[test]
    fn direct_connections_stay_cancelled_after_reenabling_direct() {
        let e = test_engine();
        let id = e.save_new_link("Direct", "test", None).unwrap();
        let direct = e.link(&id).unwrap();
        let before_vpn = direct.direct.read().unwrap().clone();
        let vpn = add_test_vpn(&e);
        assert!(before_vpn.is_cancelled());
        assert!(!e.is_eligible(&direct));
        e.update_link(&vpn, LinkPatch { enabled: Some(false), ..Default::default() }).unwrap();
        assert!(!e.is_eligible(&direct));
        e.update_settings(|s| s.allow_direct = true).unwrap();
        let active = direct.direct.read().unwrap().clone();
        assert!(!active.is_cancelled());
        e.update_settings(|s| s.allow_direct = false).unwrap();
        e.update_settings(|s| s.allow_direct = true).unwrap();
        assert!(active.is_cancelled());
        assert!(!direct.direct.read().unwrap().is_cancelled());
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[test]
    fn failed_network_saves_leave_config_and_live_state_intact() {
        let e = test_engine();
        let id = add_test_vpn(&e);
        let link = e.link(&id).unwrap();
        let file = e.dir.join("tunnels").join(link.cfg.read().unwrap().vpn.as_ref().unwrap());
        e.remember_uplink(&link, "test-uplink").unwrap();
        e.set_budget(&id, Some(1000), 1).unwrap();
        e.update_link(&id, LinkPatch { down_mbps: Some(0.1), ..Default::default() }).unwrap();
        let reopened = Engine::load(&e.dir).unwrap();
        assert_eq!(reopened.link(&id).unwrap().shaper.down.rate(), 12_500);
        let allowance = e.quotas.get("test-uplink");
        let pause = Instant::now() + Duration::from_secs(60);
        *link.pause_until.write().unwrap() = Some(pause);
        let before = e.settings();
        let patch = LinkPatch { enabled: Some(false), priority: Some(Priority::Backup), down_mbps: Some(5.0), ..Default::default() };
        assert!(e.update_link_and_budget(&id, patch.clone(), Some(BudgetConfig { limit_bytes: Some(0), reset_day: 1 })).is_err());
        assert!(e.update_link(&id, LinkPatch { down_mbps: Some(0.000001), ..Default::default() }).is_err());
        e.freeze();
        assert!(e.update_link_and_budget(&id, patch, Some(BudgetConfig { limit_bytes: Some(500), reset_day: 2 })).is_err());
        assert!(e.remove_link(&id).is_err());
        assert!(e.save_new_link("Direct", "test", None).is_err());
        assert!(file.is_file());
        assert_eq!(e.settings(), before);
        assert_eq!(*link.cfg.read().unwrap(), before.links[0]);
        assert_eq!(*link.pause_until.read().unwrap(), Some(pause));
        assert_eq!(allowance.limit(), Some(1000));
        assert_eq!(link.shaper.down.rate(), 12_500);
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[test]
    fn removal_reports_when_the_saved_networks_config_cannot_be_deleted() {
        let e = test_engine();
        let id = add_test_vpn(&e);
        let file = e.dir.join("tunnels").join(e.settings().links[0].vpn.as_ref().unwrap());
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(e.remove_link(&id).unwrap().is_some());
        assert!(e.link(&id).is_none());
        assert!(Engine::load(&e.dir).unwrap().link(&id).is_none());
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[test]
    fn admin_opt_out_defaults_off_for_older_settings() {
        let older: Settings = serde_json::from_str("{}").unwrap();
        let opted_out: Settings = serde_json::from_str(r#"{"admin_opt_out":true}"#).unwrap();
        assert!(!older.admin_opt_out);
        assert!(opted_out.admin_opt_out);
    }

    #[test]
    fn proxy_address_must_be_local_with_a_fixed_port() {
        for addr in ["127.0.0.1:1080", "[::1]:1080"] {
            assert!(proxy_address(addr).is_ok());
        }
        for addr in ["0.0.0.0:1080", "[::]:1080", "192.0.2.1:1080", "127.0.0.1:0"] {
            assert!(proxy_address(addr).is_err());
        }
    }

    #[tokio::test]
    async fn startup_opens_the_internal_proxy_even_if_the_public_port_is_taken() {
        let e = test_engine();
        let held = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let public = held.local_addr().unwrap().to_string();
        e.update_settings(|s| s.listen = public.clone()).unwrap();
        e.start_networks().await;
        assert!(e.proxy_error().is_some());
        assert_ne!(e.proxy_addr(), public);
        assert!(tokio::net::TcpStream::connect(e.proxy_addr()).await.is_ok());
        drop(held);
        e.restart_proxy().await;
        assert!(e.proxy_error().is_none());
        assert!(tokio::net::TcpStream::connect(&public).await.is_ok());
        e.stop_networks();
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[test]
    fn unreadable_settings_require_a_valid_recovery_copy() {
        let e = test_engine();
        let path = e.dir.join("settings.json");
        std::fs::write(&path, b"{").unwrap();
        assert!(Engine::load(&e.dir).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{".to_vec());
        std::fs::write(path.with_extension("json.bak"), br#"{"listen":"127.0.0.1:19481"}"#).unwrap();
        assert_eq!(Engine::load(&e.dir).unwrap().settings().listen, "127.0.0.1:19481");
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[tokio::test]
    async fn removing_a_network_closes_its_proxy() {
        let e = test_engine();
        let id = e.save_new_link("Direct", "test", None).unwrap();
        let addr = e.pinned_proxy(&id).await.unwrap();
        assert_eq!(e.pinned_proxy(&id).await.unwrap(), addr);
        assert!(tokio::net::TcpStream::connect(&addr).await.is_ok());
        e.remove_link(&id).unwrap();
        assert!(e.pinned_proxy(&id).await.is_err());
        // Windows can take just over two seconds to refuse a loopback connection.
        let timeout = Duration::from_secs(if cfg!(windows) { 5 } else { 2 });
        tokio::time::timeout(timeout, async {
            while tokio::net::TcpStream::connect(&addr).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[tokio::test]
    async fn relay_only_times_out_after_one_side_closes() {
        let moved = AtomicU64::new(0);
        let idle = Duration::from_millis(5);
        let pending = std::future::pending::<std::io::Result<()>>;
        assert!(tokio::time::timeout(Duration::from_millis(30), relay_halves(pending(), pending(), &moved, idle)).await.is_err());
        tokio::time::timeout(Duration::from_secs(1), relay_halves(std::future::ready(Ok(())), pending(), &moved, idle)).await.unwrap();
        tokio::time::timeout(Duration::from_secs(1), relay_halves(std::future::ready(Err(std::io::ErrorKind::ConnectionReset.into())), pending(), &moved, HALF_CLOSED)).await.unwrap();
    }

    #[test]
    fn live_uplink_owns_the_budget_after_identity_changes() {
        let e = test_engine();
        let id = e.save_new_link("Direct", "test", None).unwrap();
        let link = e.link(&id).unwrap();
        e.remember_uplink(&link, "previous").unwrap();
        *link.allowance.write().unwrap() = Some(e.quotas.get("current"));
        e.set_budget(&id, Some(5_000), 1).unwrap();
        assert_eq!(e.quotas.config("current").limit_bytes, Some(5_000));
        assert_eq!(e.quotas.config("previous").limit_bytes, None);
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[tokio::test]
    async fn same_exit_keeps_the_old_choice_when_no_route_can_replace_it() {
        let e = test_engine();
        let id = e.save_rule(None, "example.test", crate::routing::Route::Same).unwrap();
        let slot = e.affinity.slot(&id);
        slot.set(Mutex::new(Arc::from("previous"))).unwrap();
        assert!(e.dial_routed(&crate::socks::Door::Main, "example.test", 80, false).await.is_err());
        assert_eq!(&**slot.get().unwrap().lock().unwrap(), "previous");
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[test]
    fn malformed_tunnel_filename_is_never_opened_or_removed() {
        let e = test_engine();
        let id = e.save_new_link("Test", "test", None).unwrap();
        let link = e.link(&id).unwrap();
        let outside = e.dir.join("outside.conf");
        std::fs::write(&outside, b"sentinel").unwrap();
        link.cfg.write().unwrap().vpn = Some("../outside.conf".into());
        assert!(e.read_conf(&link).is_none());
        assert!(e.remove_link(&id).unwrap().is_some());
        assert_eq!(std::fs::read(&outside).unwrap(), b"sentinel");
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[tokio::test]
    async fn retries_a_profile_after_its_port_becomes_free() {
        let e = test_engine();
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        e.update_settings(|s| s.profiles.push(crate::routing::Profile {
            id: "profile".into(), name: "Profile".into(), port, route: crate::routing::Route::Auto,
        })).unwrap();
        e.sync_doors().await;
        assert!(!e.door_open("profile"));
        drop(held);
        e.sync_doors().await;
        assert!(e.door_open("profile"));
        assert!(!e.door_errors.lock().unwrap().contains_key("profile"));
        e.stop_networks();
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[tokio::test]
    async fn upload_counts_only_bytes_the_upstream_writer_accepted() {
        let mut input = &b"12345678"[..];
        let (mut tx, _rx) = tokio::io::duplex(4);
        let mut accepted = 0;
        {
            let transfer = relay_copy(&mut input, &mut tx, None, true, |n| accepted += n);
            tokio::pin!(transfer);
            assert!(futures_util::poll!(&mut transfer).is_pending());
        }
        assert_eq!(accepted, 4);
    }

    #[test]
    fn removing_one_peer_preserves_other_routes_to_the_same_address() {
        let e = test_engine();
        let first = e.track_peer("127.0.0.1", 42, "A".into());
        let second = e.track_peer("127.0.0.1", 42, "B".into());
        assert_eq!(e.routes.lock().unwrap()["127.0.0.1:42"].len(), 2);
        first();
        assert!(e.routes.lock().unwrap()["127.0.0.1:42"].contains_key("B"));
        second();
        assert!(e.routes.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[test]
    fn saves_one_rule_and_rejects_stale_ids() {
        let e = test_engine();
        assert!(e.save_rule(Some("deleted".into()), "example.test", crate::routing::Route::Same).is_err());
        let (a, b) = std::thread::scope(|scope| {
            let a = scope.spawn(|| e.save_rule(None, "example.test", crate::routing::Route::Same));
            let b = scope.spawn(|| e.save_rule(None, "EXAMPLE.TEST.", crate::routing::Route::Same));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_ne!(a.is_ok(), b.is_ok());
        assert_eq!(e.settings().rules.len(), 1);
        let _ = std::fs::remove_dir_all(&e.dir);
    }

    #[test]
    fn tiers() {
        use LinkState::*;
        use Priority::*;
        // backups wait while a balanced network is up
        assert!(tier_of(Balanced, &Up, true, true) < tier_of(Backup, &Up, true, true));
        // a balanced network that just came back waits for a backup that's carrying traffic...
        assert!(tier_of(Backup, &Up, true, true) < tier_of(Balanced, &Up, false, true));
        // ...but not when there's no backup up
        assert_eq!(tier_of(Balanced, &Up, false, false), Some(0));
        // a working backup beats a balanced network whose check failed
        assert!(tier_of(Backup, &Up, true, false) < tier_of(Balanced, &NoInternet, true, false));
        assert!(tier_of(Balanced, &NoInternet, true, false) < tier_of(Backup, &NoInternet, true, false));
        assert_eq!(tier_of(Balanced, &Capped, true, false), None);
        assert_eq!(tier_of(Backup, &Paused, true, false), None);
    }
}

/// How often a working link is re-checked when nothing else shows it still works. Longer on
/// Android, where every probe on mobile data wakes the radio.
/// The longest a hotspot sits between checks while idle.
const IDLE_RECHECK_MAX_SECS: u64 = 300;

#[cfg(target_os = "android")]
const UP_RECHECK_SECS: u64 = 60;
#[cfg(not(target_os = "android"))]
const UP_RECHECK_SECS: u64 = 15;
