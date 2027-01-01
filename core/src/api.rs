//! Everything the UI can ask for, behind one `call(command, args)` entry point. The Windows app
//! exposes it as a Tauri command; the dev server exposes the same function over HTTP.

use crate::adapters;
use crate::download::Downloads;
use crate::engine::Engine;
#[cfg(target_os = "android")]
use crate::system::SystemWide;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

#[derive(Default)]
struct DiskSpace {
    last: Option<(std::path::PathBuf, Instant, Option<u64>)>,
    reading: bool,
}

pub struct App {
    disk_space: Arc<std::sync::Mutex<DiskSpace>>,
    pub engine: Arc<Engine>,
    pub downloads: Arc<Downloads>,
    #[cfg(target_os = "android")]
    system: Mutex<Option<SystemWide>>,
    /// Carries other programs' traffic: whole-PC mode, and programs with networks of their own.
    #[cfg(not(target_os = "android"))]
    router: Mutex<Option<crate::apps::Router>>,
    system_error: std::sync::Mutex<Option<String>>,
    bridge: std::sync::Mutex<Option<Arc<crate::bridge::Bridge>>>,
    speedtest: Arc<crate::speedtest::SpeedTest>,
    startup_change: Mutex<()>,
    restore_needs_retry: bool,
    // @personal-begin
    #[cfg(feature = "search")]
    search: crate::search::Search,
    // @personal-end
}

/// Returned by `system_wide` when admin rights are needed: the app then restarts itself elevated.
pub const NEEDS_ADMIN: &str = "needs_admin";

fn arg<T: for<'de> Deserialize<'de>>(args: &Value, key: &str) -> Result<T> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null)).with_context(|| format!("bad or missing '{key}'"))
}

fn opt<T: for<'de> Deserialize<'de>>(args: &Value, key: &str) -> Option<T> {
    args.get(key).cloned().and_then(|v| serde_json::from_value(v).ok())
}

fn requested_networks(args: &Value) -> Result<Vec<String>> {
    match args.get("networks") {
        Some(_) => arg(args, "networks"),
        None => Ok(Vec::new()),
    }
}

fn budget_config(args: &Value) -> Result<crate::quota::BudgetConfig> {
    // Decimal gigabytes, as carriers count; null = no limit.
    if args.get("limitGb").is_none() {
        bail!("Choose a data limit or turn it off");
    }
    let gb: Option<f64> = arg(args, "limitGb")?;
    if gb.is_some_and(|g| !g.is_finite() || g <= 0.0 || g > 1_000_000.0 || (g * 1e9).round() < 1.0) {
        bail!("Enter a limit from 1 byte to 1,000,000 GB");
    }
    let reset_day = if args.get("resetDay").is_some() { arg(args, "resetDay")? } else { 1 };
    Ok(crate::quota::BudgetConfig { limit_bytes: gb.map(|g| (g * 1e9).round() as u64), reset_day })
}

impl App {
    #[cfg(feature = "search")]
    pub fn provider_zip_file(&self, path: &Path, export: bool) -> Result<Value> {
        use std::io::Read;
        anyhow::ensure!(path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("zip") || ext.eq_ignore_ascii_case("json")), "Choose a provider ZIP or JSON file");
        let codec = base64::engine::general_purpose::STANDARD;
        if export {
            let as_json = path.extension().is_some_and(|s|s.eq_ignore_ascii_case("json"));
            let bytes = codec.decode(self.search.export_pack(as_json)?)?;
            crate::store::replace(path, &bytes)?;
            return Ok(json!({ "ok": true }));
        }
        let mut bytes = Vec::new();
        let file = std::fs::File::open(path)?;
        anyhow::ensure!(file.metadata()?.is_file(), "Choose a regular file");
        file.take(128 * 1024 + 1).read_to_end(&mut bytes)?;
        anyhow::ensure!(bytes.len() <= 128 * 1024, "Provider ZIP is too large");
        let added = self.search.import_indexers(&codec.encode(bytes))?;
        Ok(json!({ "added": added, "settings": self.search.settings()? }))
    }

    pub async fn start(dir: &Path) -> Result<Arc<App>> {
        let engine = Engine::load(dir)?;
        let restore_needs_retry = crate::backup::pending(dir);
        #[cfg(not(target_os = "android"))]
        if !restore_needs_retry && crate::elevate::is_admin() {
            let rules = engine.settings().apps;
            tokio::task::spawn_blocking(move || crate::apps::lock_strict(&rules)).await?;
        }
        engine.start_networks().await;
        #[cfg(not(target_os = "android"))]
        let (router, route_error) = {
            let s = engine.settings();
            if !restore_needs_retry && crate::elevate::is_admin() && (s.system_wide || s.apps.iter().any(|a| a.enabled)) {
                match crate::apps::Router::start(engine.clone(), s.system_wide, Self::only()).await {
                    Ok(r) => (Some(r), None),
                    Err(e) => (None, Some(format!("{e:#}"))),
                }
            } else {
                (None, None)
            }
        };
        #[cfg(target_os = "android")]
        let route_error = None;
        let downloads = match Downloads::start(engine.clone()).await {
            Ok(d) => d,
            Err(e) => {
                engine.stop_networks();
                #[cfg(not(target_os = "android"))]
                {
                    if let Some(r) = router {
                        r.stop(true).await;
                    }
                    crate::apps::unlock();
                }
                return Err(e);
            }
        };
        // @personal-begin
        #[cfg(feature = "search")]
        let search = crate::search::Search::load(dir);
        // @personal-end
        let app = Arc::new(App {
            disk_space: Default::default(),
            restore_needs_retry,
            startup_change: Default::default(),
            engine,
            downloads,
            #[cfg(target_os = "android")]
            system: Mutex::new(None),
            #[cfg(not(target_os = "android"))]
            router: Mutex::new(router),
            system_error: std::sync::Mutex::new(route_error),
            bridge: Default::default(),
            speedtest: Default::default(),
            // @personal-begin
            #[cfg(feature = "search")]
            search,
            // @personal-end
        });
        crate::diag::spawn(&app);
        Ok(app)
    }

    /// "on", "off", or "busy" (being switched right now), for the diagnostics log.
    #[cfg(target_os = "android")]
    pub fn whole_pc_state(&self) -> String {
        match self.system.try_lock() {
            Ok(g) if g.is_some() => "on".into(),
            Ok(_) => "off".into(),
            Err(_) => "busy".into(),
        }
    }

    #[cfg(not(target_os = "android"))]
    pub fn whole_pc_state(&self) -> String {
        match self.router.try_lock() {
            Ok(g) => match &*g {
                Some(r) => {
                    let (tcp, udp, waiting) = r.load();
                    format!("{} (routing {tcp} connections, {udp} UDP senders, {waiting} packets waiting)", if r.whole() { "on" } else { "off" })
                }
                None => "off".into(),
            },
            Err(_) => "busy".into(),
        }
    }

    /// Opens the door for the browser extension. `on_open` gets magnet links to show in the picker.
    pub async fn start_bridge(&self, on_open: crate::bridge::OnOpen, picker: crate::bridge::Picker) {
        let b = crate::bridge::Bridge::start_with_picker(self.downloads.clone(), on_open, Some(picker)).await;
        *self.bridge.lock().unwrap() = Some(b);
    }

    /// Turns whole-PC mode and the program rules on if they were on last time and this copy has the
    /// rights for it, and keeps them running from then on.
    pub async fn restore_system_wide(self: &Arc<Self>) {
        if self.restore_needs_retry {
            return;
        }
        #[cfg(not(target_os = "android"))]
        {
            let app = Arc::downgrade(self);
            tokio::spawn(async move {
                let mut wait = 2;
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                    let Some(app) = app.upgrade() else { return };
                    if app.engine.stopping() {
                        return;
                    }
                    let stopped = app.router.lock().await.as_ref().is_some_and(|r| !r.alive());
                    let failed = app.system_error.lock().unwrap().is_some();
                    if stopped {
                        app.engine.emit("error", "The virtual adapter stopped. Starting it again");
                    }
                    if stopped || failed {
                        app.route_programs().await;
                    }
                    // one that won't start is tried less and less often
                    wait = if app.system_error.lock().unwrap().is_some() { (wait * 2).min(60) } else { 2 };
                }
            });
        }
    }

    /// Starts, updates or stops the router so it matches the settings. A failure is kept for the UI
    /// and returned.
    #[cfg(not(target_os = "android"))]
    async fn sync_router(&self) -> Result<()> {
        let mut router = self.router.lock().await;
        if self.engine.stopping() {
            return Ok(());
        }
        let r = async {
            if router.as_ref().is_some_and(|r| !r.alive()) {
                router.take().unwrap().stop(false).await;
            }
            let s = self.engine.settings();
            let wanted = crate::elevate::is_admin() && (s.system_wide || s.apps.iter().any(|a| a.enabled));
            match (&*router, wanted) {
                (None, true) => *router = Some(crate::apps::Router::start(self.engine.clone(), s.system_wide, Self::only()).await?),
                (Some(r), true) => {
                    r.set_whole(s.system_wide).await;
                    r.set_rules(&s.apps);
                }
                (Some(_), false) => router.take().unwrap().stop(true).await,
                // (nothing to stop, but programs may still be held to networks after a failed start)
                (None, false) => crate::apps::unlock(),
            }
            Ok(())
        }
        .await;
        *self.system_error.lock().unwrap() = r.as_ref().err().map(|e: &anyhow::Error| format!("{e:#}"));
        r
    }

    #[cfg(not(target_os = "android"))]
    async fn route_programs(&self) {
        if let Err(e) = self.sync_router().await {
            tracing::error!("routing other programs: {e:#}");
        }
    }

    /// Tests catch only some addresses, so the PC they run on keeps its connection.
    #[cfg(not(target_os = "android"))]
    fn only() -> Option<Vec<String>> {
        Some(std::env::var("TT_ROUTE_ONLY").ok()?.split(',').map(String::from).collect())
    }

    /// Android: whole-phone mode over the VPN service's virtual adapter.
    #[cfg(target_os = "android")]
    pub async fn start_vpn(&self, fd: std::os::fd::OwnedFd) -> Result<()> {
        let _restore = self.engine.restore_lock.try_read().context("Settings are being restored")?;
        anyhow::ensure!(!self.engine.frozen.load(std::sync::atomic::Ordering::SeqCst), "Restart TwinTunnel to load the restored settings");
        let proxy = self.engine.vpn_proxy_addr().context("The VPN proxy is unavailable")?;
        let mut sys = self.system.lock().await;
        self.engine.set_system_wide_pref(true)?;
        let adapter = SystemWide::start_fd(proxy, fd)?;
        if let Some(old) = sys.replace(adapter) {
            old.stop();
        }
        *self.system_error.lock().unwrap() = None;
        self.engine.emit("info", "Whole-phone mode is on: every app now uses your networks and their tunnels");
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub async fn stop_vpn(&self, remember_off: bool) {
        if let Some(sw) = self.system.lock().await.take() {
            sw.stop();
            self.engine.emit("info", "Whole-phone mode is off");
        }
        if remember_off {
            if let Ok(_restore) = self.engine.restore_lock.try_read() {
                let _ = self.engine.set_system_wide_pref(false);
            }
        }
    }

    /// Saves everything without stopping anything (Android may kill the process at any moment).
    pub async fn shutdown_soft(&self) {
        let (downloads, engine) = (self.downloads.clone(), self.engine.clone());
        let _ = tokio::task::spawn_blocking(move || {
            downloads.save();
            engine.save_usage(false);
        }).await;
    }

    /// Windows restores the normal network path before stopping transports or waiting for file writes.
    /// During replacement the previous firewall session stays active until the process exits.
    pub async fn prepare_shutdown(&self, restarting: bool) {
        #[cfg(windows)]
        {
            self.engine.begin_shutdown();
            self.speedtest.stop();
            let mut router = self.router.lock().await;
            if let Some(r) = router.take() {
                r.stop(!restarting).await;
            } else if !restarting {
                crate::apps::unlock();
            }
        }
        #[cfg(not(windows))]
        let _ = restarting;
    }

    pub async fn shutdown(&self) {
        self.prepare_shutdown(false).await;
        self.finish_shutdown().await;
    }

    /// Finish shutdown after optionally saving queued local torrent files.
    pub async fn finish_shutdown(&self) {
        #[cfg(not(windows))]
        self.speedtest.stop();
        self.downloads.stop_for_shutdown().await;
        self.engine.stop_networks();
        #[cfg(target_os = "android")]
        if let Some(sw) = self.system.lock().await.take() {
            sw.stop();
        }
        #[cfg(all(not(windows), not(target_os = "android")))]
        if let Some(r) = self.router.lock().await.take() {
            r.stop(true).await;
        }
        let engine = self.engine.clone();
        let save = tokio::task::spawn_blocking(move || engine.save_usage(true));
        if !matches!(tokio::time::timeout(std::time::Duration::from_secs(6), save).await, Ok(Ok(()))) {
            self.engine.emit("error", "Data usage couldn't be saved before closing");
        }
    }

    #[cfg(target_os = "android")]
    async fn set_system_wide(&self, _on: bool) -> Result<()> {
        bail!("the phone's VPN service turns whole-phone mode on")
    }

    #[cfg(not(target_os = "android"))]
    async fn set_system_wide(&self, on: bool) -> Result<()> {
        let was = self.engine.settings().system_wide;
        if on && !crate::elevate::is_admin() {
            bail!(NEEDS_ADMIN);
        }
        if on && self.engine.usable().is_empty() {
            bail!("None of your networks can carry traffic right now, so every app would lose its connection");
        }
        self.engine.set_system_wide_pref(on)?;
        if let Err(e) = self.sync_router().await {
            if on && !was {
                let _ = self.engine.set_system_wide_pref(false);
            }
            return Err(e);
        }
        if on != was {
            self.engine.emit("info", if on { "Whole-PC mode is on: every app now uses your networks and their tunnels" } else { "Whole-PC mode is off" });
        }
        Ok(())
    }

    /// Changes the program rules. True when it still takes a restart as administrator to apply them.
    #[cfg(not(target_os = "android"))]
    async fn change_apps(&self, f: impl FnOnce(&mut Vec<crate::apps::AppRule>)) -> Result<bool> {
        self.engine.update_settings(|s| f(&mut s.apps))?;
        self.sync_router().await?;
        Ok(!crate::elevate::is_admin() && self.engine.settings().apps.iter().any(|a| a.enabled))
    }

    pub async fn call(&self, cmd: &str, args: Value) -> Result<Value> {
        let e = &self.engine;
        let _operation = if cmd == "import_settings" { None } else { Some(e.restore_lock.read().await) };
        if cmd != "state" && e.frozen.load(std::sync::atomic::Ordering::SeqCst) {
            bail!("Restart TwinTunnel to load the restored settings");
        }
        let ok = || Ok(json!({ "ok": true }));
        match cmd {
            "state" => Ok(self.state().await),
            #[cfg(target_os = "android")]
            "share_diagnostics" => {
                let links = e.links();
                let active = links.iter().map(|l| l.active.load(std::sync::atomic::Ordering::Relaxed).max(0) as u64).sum();
                crate::diag::write_report(&e.dir, crate::diag::mem(), links.len(), active)?;
                ok()
            }
            "adapters" => Ok(json!(adapters::list_checked().context("Could not read the network adapters. Try again in a moment")?)),

            "add_network" => {
                let conf: Option<String> = arg(&args, "conf")?;
                let name = arg::<String>(&args, "name")?;
                let adapter = arg::<String>(&args, "adapter")?;
                e.validate_new_link(&name, &adapter)?;
                let id = e.add_link(&name, &adapter, conf.as_deref()).await?;
                Ok(json!({ "id": id }))
            }
            "warp_network" => {
                let name = arg::<String>(&args, "name")?;
                let adapter = arg::<String>(&args, "adapter")?;
                e.validate_new_link(&name, &adapter)?;
                let conf = crate::warp::register().await.context("couldn't create a free WARP account")?;
                e.validate_new_link(&name, &adapter)?;
                let id = e.add_link(&name, &adapter, Some(&conf.to_text())).await?;
                Ok(json!({ "id": id }))
            }
            "remove_network" => {
                let id: String = arg(&args, "id")?;
                let warning = e.remove_link(&id)?;
                Ok(json!({ "ok": true, "warning": warning }))
            }
            "network_preset" => {
                let mode = arg::<String>(&args, "mode")?;
                if !matches!(mode.as_str(), "speed" | "save" | "gaming" | "wifi") { bail!("Unknown preset"); }
                let links = e.links();
                let adapters = if matches!(mode.as_str(), "save" | "wifi") {
                    adapters::list_checked().context("Could not verify the network adapters for this preset")?
                } else {
                    vec![]
                };
                let mut patches = vec![];
                for link in &links {
                    let is_mobile = link.allowance().is_some_and(|budget| budget.metered()) || link.cfg.read().unwrap().hotspot;
                    let name = link.cfg.read().unwrap().adapter.clone();
                    let kind = adapters.iter().find(|adapter| adapter.name == name).map(|adapter| adapter.kind);
                    let patch = match mode.as_str() {
                        "speed" => crate::engine::LinkPatch { enabled: Some(true), priority: Some(crate::link::Priority::Balanced), ..Default::default() },
                        "save" => crate::engine::LinkPatch { enabled: Some(!is_mobile && kind != Some(adapters::Kind::Phone)), ..Default::default() },
                        "wifi" => crate::engine::LinkPatch { enabled: Some(kind == Some(adapters::Kind::Wifi)), ..Default::default() },
                        _ => continue,
                    };
                    patches.push((link, patch));
                }
                if !patches.is_empty() && !patches.iter().any(|(link, patch)| patch.enabled == Some(true) && (link.is_vpn() || e.settings().allow_direct || !links.iter().any(|l| l.is_vpn()))) {
                    bail!("No configured network matches this preset and the current VPN rules");
                }
                for (link, patch) in patches {
                    e.update_link(&link.id(), patch)?;
                }
                e.update_settings(|s| s.protect_realtime = mode == "gaming")?;
                ok()
            }
            "temporary_pause" => {
                let id = arg::<String>(&args, "id")?;
                let minutes = arg::<u64>(&args, "minutes")?;
                if minutes > 1440 { bail!("Choose up to 24 hours"); }
                e.set_temporary_pause(&id, minutes)?;
                ok()
            }
            "temporary_speed" => {
                let minutes = arg::<u64>(&args, "minutes")?;
                let limit = opt::<u64>(&args, "limit").unwrap_or(0);
                if minutes > 1440 || minutes > 0 && limit < 16_000 { bail!("Use at least 16 KB/s and at most 24 hours"); }
                *self.downloads.temporary_limit.lock().unwrap() = (minutes > 0).then(|| (Instant::now() + Duration::from_secs(minutes * 60), limit));
                ok()
            }
            "update_network" => {
                let patch: crate::engine::LinkPatch = serde_json::from_value(args.clone()).context("bad network settings")?;
                let id = arg::<String>(&args, "id")?;
                let budget = args.get("budget").map(budget_config).transpose()?;
                e.update_link_and_budget(&id, patch, budget)?;
                ok()
            }
            "set_budget" => {
                let budget = budget_config(&args)?;
                e.set_budget(&arg::<String>(&args, "id")?, budget.limit_bytes, budget.reset_day)?;
                ok()
            }
            "reset_budget" => {
                e.reset_budget(&arg::<String>(&args, "id")?)?;
                ok()
            }
            "export_conf" => Ok(json!({ "conf": e.link_conf_text(&arg::<String>(&args, "id")?).ok_or_else(|| anyhow!("this network has no VPN config"))? })),

            "set_allow_direct" => {
                e.set_allow_direct(arg(&args, "on")?).await?;
                ok()
            }
            "set_listen" => {
                e.set_listen(&arg::<String>(&args, "listen")?).await?;
                ok()
            }
            "set_prevent_sleep" => {
                let on = arg(&args, "on")?;
                e.update_settings(|s| s.prevent_sleep = on)?;
                ok()
            }
            "set_download_categories" => {
                let on = arg(&args, "on")?;
                let rules = opt::<String>(&args, "rules")
                    .map(|rules| crate::folder_categories::parse_rules(&rules))
                    .transpose()?;
                e.update_settings(|s| {
                    s.organize_downloads = on;
                    if let Some(rules) = rules { s.download_categories = rules; }
                })?;
                ok()
            }
            "set_ask_download_folder" => {
                let on = arg(&args, "on")?;
                e.update_settings(|s| s.ask_download_folder = on)?;
                ok()
            }
            "download_preview" => {
                let source = arg::<String>(&args, "source")?;
                let dir = opt::<String>(&args, "dir").map(std::path::PathBuf::from);
                let name = opt::<String>(&args, "name").filter(|name| !name.trim().is_empty());
                self.downloads.preview(&source, requested_networks(&args)?, dir.as_deref(), name.as_deref()).await
            }
            "folder_space" => {
                let dir = arg::<String>(&args, "dir")?;
                Ok(json!(tokio::task::spawn_blocking(move || crate::disk::free_space(Path::new(&dir))).await?))
            }
            "set_ui_language" => {
                let language: String = arg(&args, "language")?;
                if !matches!(language.as_str(), "en" | "es") {
                    bail!("Choose English or Spanish");
                }
                e.update_settings(|s| s.ui_language = language)?;
                ok()
            }
            "set_download_dir" => {
                e.set_download_dir(opt(&args, "dir"))?;
                Ok(json!({ "ok": true, "dir": self.downloads.default_dir() }))
            }

            "add_download" => {
                let paused = opt(&args, "paused").unwrap_or(false);
                // cookies, referrer and user agent of the browser page the download came from
                let extra = opt::<crate::download::Extra>(&args, "browser").and_then(crate::download::Extra::checked);
                let sha256 = match args.get("sha256") {
                    None | Some(Value::Null) => None,
                    Some(value) => Some(value.as_str().context("A SHA-256 is 64 hexadecimal characters")?),
                };
                let id = self.downloads.add_named_with_checksum(
                    &arg::<String>(&args, "source")?,
                    requested_networks(&args)?,
                    opt(&args, "dir"),
                    paused,
                    extra,
                    opt(&args, "name"),
                    opt(&args, "chooseFiles").unwrap_or(false),
                    sha256,
                ).await?;
                Ok(json!({ "id": id }))
            }
            "add_torrent_file" => {
                let data = args.get("data").and_then(Value::as_str).context("Choose a .torrent file")?;
                anyhow::ensure!(data.len() <= crate::download::MAX_TORRENT_BYTES.div_ceil(3) * 4, "The .torrent file is too big");
                let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
                let paused = opt(&args, "paused").unwrap_or(false);
                let id = self.downloads.import_torrent_file_on(
                    &arg::<String>(&args, "name")?, bytes, &requested_networks(&args)?,
                    opt(&args, "dir"), paused, opt(&args, "chooseFiles").unwrap_or(false),
                ).await?;
                Ok(json!({ "id": id }))
            }
            "add_torrent_path" => {
                // a .torrent file opened from Explorer or the browser
                let path: String = arg(&args, "path")?;
                let bytes = crate::disk::read_limited(Path::new(&path), crate::download::MAX_TORRENT_BYTES)
                    .context("Couldn't read the .torrent file")?;
                let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let paused = opt(&args, "paused").unwrap_or(false);
                let id = self.downloads.import_torrent_file_on(
                    &name, bytes, &requested_networks(&args)?,
                    opt(&args, "dir"), paused, opt(&args, "chooseFiles").unwrap_or(false),
                ).await?;
                Ok(json!({ "id": id }))
            }
            "confirm_torrent" => {
                self.downloads.confirm_torrent(&arg::<String>(&args, "id")?, arg(&args, "priorities")?, arg(&args, "start")?).await?;
                ok()
            }
            "pause_download" => {
                self.downloads.pause(&arg::<String>(&args, "id")?).await?;
                ok()
            }
            "resume_download" => {
                self.downloads.resume(&arg::<String>(&args, "id")?).await?;
                ok()
            }
            "replace_link" => {
                let extra = opt::<crate::download::Extra>(&args, "browser").and_then(crate::download::Extra::checked);
                self.downloads
                    .replace_link(&arg::<String>(&args, "id")?, &arg::<String>(&args, "url")?, opt(&args, "sha256"), opt(&args, "restart").unwrap_or(false), extra)
                    .await
            }
            "all_downloads" => self.downloads.apply_to_all(&arg::<String>(&args, "action")?).await,
            "reorder_download" => {
                self.downloads.reorder(&arg::<String>(&args, "id")?, &arg::<String>(&args, "target")?)?;
                ok()
            }
            "configure_http" => {
                let networks = if args.get("networks").is_some() { arg(&args, "networks")? } else { None };
                self.downloads.configure_http(&arg::<String>(&args, "id")?, opt(&args, "limit"), networks).await?;
                ok()
            }
            "set_download_networks" => {
                let ids: Vec<String> = arg(&args, "ids")?;
                let networks: Vec<String> = arg(&args, "networks")?;
                self.downloads.set_download_networks(&ids, &networks).await?;
                ok()
            }
            "move_download" => {
                self.downloads.move_http(&arg::<String>(&args, "id")?, &arg::<String>(&args, "dir")?).await?;
                ok()
            }
            "bulk_downloads" => {
                let ids: Vec<String> = arg(&args, "ids")?;
                Ok(self.downloads.bulk(&ids, &arg::<String>(&args, "action")?, opt(&args, "deleteFiles").unwrap_or(false)).await)
            }
            "set_download_settings" => {
                let max_http: Option<u32> = if args.get("maxActiveHttp").is_some() { Some(arg(&args, "maxActiveHttp")?) } else { None };
                if max_http.is_some_and(|v| v > 32) {
                    bail!("Use a link download limit from 0 to 32");
                }
                let window: Option<crate::schedule::Window> = opt(&args, "schedule");
                if let Some(w) = &window {
                    if !w.valid() {
                        bail!("Pick at least one day for the download window");
                    }
                }
                e.update_settings(|s| {
                    if let Some(v) = max_http {
                        s.max_active_http = v;
                    }
                    if let Some(w) = window {
                        s.schedule = w;
                    }
                })?;
                self.downloads.kick();
                ok()
            }
            "force_start" => {
                self.downloads.force_start(&arg::<String>(&args, "id")?)?;
                ok()
            }
            "torrent_detail" => {
                let id = arg::<String>(&args, "id")?;
                let section = opt::<String>(&args, "section");
                self.downloads.torrent_detail_section(&id, section.as_deref()).await
            }
            "set_file_priority" => {
                let files: Vec<usize> = arg(&args, "files")?;
                self.downloads.set_file_priority(&arg::<String>(&args, "id")?, &files, arg(&args, "priority")?).await?;
                ok()
            }
            "set_torrent_limits" => {
                self.downloads.set_limits(
                    &arg::<String>(&args, "id")?,
                    opt(&args, "down").unwrap_or(0),
                    opt(&args, "up").unwrap_or(0),
                    opt(&args, "ratio"),
                )?;
                ok()
            }
            "set_torrent_settings" => {
                let down: Option<u64> = opt(&args, "downLimit");
                let up: Option<u64> = opt(&args, "upLimit");
                let max: Option<u32> = opt(&args, "maxActive");
                let ratio_set = args.get("seedRatio").is_some();
                let ratio: Option<f64> = arg(&args, "seedRatio")?;
                if ratio.is_some_and(|r| r <= 0.0 || !r.is_finite()) {
                    bail!("Enter a share ratio greater than zero");
                }
                e.update_settings(|s| {
                    if let Some(v) = down {
                        s.torrent_down_limit = v;
                    }
                    if let Some(v) = up {
                        s.torrent_up_limit = v;
                    }
                    if let Some(v) = max {
                        s.max_active_torrents = v;
                    }
                    if ratio_set {
                        s.seed_ratio = ratio;
                    }
                })?;
                self.downloads.kick();
                ok()
            }
            "export_settings" => {
                let path: String = arg(&args, "path")?;
                let include_downloads = opt(&args, "includeDownloads").unwrap_or(true);
                e.save()?;
                if include_downloads {
                    self.downloads.try_save()?;
                }
                let m = crate::backup::export(&e.dir, Path::new(&path), include_downloads)?;
                Ok(json!({ "networks": m.networks, "downloads": m.downloads }))
            }
            "inspect_backup" => {
                let mut info = json!(crate::backup::inspect(Path::new(&arg::<String>(&args, "path")?))?);
                info["recoveryOmissions"] = json!(crate::backup::recovery_omissions(&e.dir, &e.settings())?);
                Ok(info)
            }
            "import_settings" => {
                let _restore = e.restore_lock.write().await;
                if e.frozen.load(std::sync::atomic::Ordering::SeqCst) {
                    bail!("Restart TwinTunnel to load the restored settings");
                }
                let path: String = arg(&args, "path")?;
                e.save()?;
                self.downloads.try_save()?;
                // from here until the restart, nothing writes the old state over the imported one
                e.freeze();
                self.downloads.settle_saves();
                let omissions = opt(&args, "recoveryOmissions").unwrap_or(0);
                let saved = crate::backup::import_confirmed(&e.dir, Path::new(&path), omissions);
                let restart = saved.is_ok() || crate::backup::pending(&e.dir);
                if !restart {
                    e.frozen.store(false, std::sync::atomic::Ordering::SeqCst);
                }
                Ok(json!({ "previous": saved?, "restart": true }))
            }
            "ui_stall" => {
                let text = |k: &str| opt::<String>(&args, k).unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric() || " _-".contains(*c)).take(60).collect::<String>();
                tracing::warn!(target: "ttcore::stall", "the window hitched for {} ms (on {}; waiting for: {})", opt::<u64>(&args, "ms").unwrap_or(0), text("at"), text("busy"));
                ok()
            }
            "speedtest_start" => {
                self.speedtest.start(e.clone(), opt(&args, "id"))?;
                ok()
            }
            "speedtest_status" => Ok(json!(self.speedtest.status())),
            "speedtest_stop" => {
                self.speedtest.stop();
                ok()
            }
            "speedtest_weights" => {
                // what "Use these speeds" would change, for the preview
                let links = e.links();
                let rows: Vec<Value> = self.speedtest
                    .proposed_weights(|id| links.iter().any(|l| l.id() == id))
                    .into_iter()
                    .filter_map(|(id, w)| links.iter().find(|l| l.id() == id).map(|l| json!({ "id": id, "name": l.name(), "current": l.weight(), "proposed": w })))
                    .collect();
                Ok(json!(rows))
            }
            "apply_weights" => {
                let weights = arg(&args, "weights")?;
                e.apply_speedtest_weights(&self.speedtest, &weights)?;
                ok()
            }
            "set_slow_mode" => {
                let on: Option<bool> = opt(&args, "on");
                let limit: Option<u64> = opt(&args, "limit");
                if limit.is_some_and(|l| l < 16_000) {
                    bail!("Slow mode needs at least 16 KB/s");
                }
                e.update_settings(|s| {
                    if let Some(v) = on {
                        s.slow_mode = v;
                    }
                    if let Some(v) = limit {
                        s.slow_limit = v;
                    }
                })?;
                ok()
            }
            "save_profile" => {
                let route: crate::routing::Route = arg(&args, "route")?;
                let port: Option<u16> = arg(&args, "port").context("Use a profile port from 1024 to 65535, or leave it empty")?;
                if port.is_some_and(|p| p < 1024) {
                    bail!("Use a profile port from 1024 to 65535, or leave it empty");
                }
                let id = e.save_profile(opt(&args, "id"), &arg::<String>(&args, "name")?, port.unwrap_or(0), route).await?;
                Ok(json!({ "id": id }))
            }
            "remove_profile" => {
                e.remove_profile(&arg::<String>(&args, "id")?).await?;
                ok()
            }
            "save_rule" => {
                let route: crate::routing::Route = arg(&args, "route")?;
                let id = e.save_rule(opt(&args, "id"), &arg::<String>(&args, "host")?, route)?;
                Ok(json!({ "id": id }))
            }
            "remove_rule" => {
                e.remove_rule(&arg::<String>(&args, "id")?)?;
                ok()
            }
            "set_protect_realtime" => {
                let on: bool = arg(&args, "on")?;
                e.update_settings(|s| s.protect_realtime = on)?;
                ok()
            }
            "pinned_proxy" => {
                // "127.0.0.1:<port>" whose every connection goes through network `id`
                let id: String = arg(&args, "id")?;
                Ok(json!({ "listen": e.pinned_proxy(&id).await? }))
            }
            "bridge_status" => Ok(self.bridge.lock().unwrap().as_ref().map(|b| b.status()).unwrap_or(json!({ "port": 0, "connected": false, "lastSeen": 0 }))),
            "admin_status" => Ok(json!({
                "admin": crate::elevate::is_admin(),
                "askOnce": crate::elevate::task_for_current_exe(),
                "startAtSignin": crate::elevate::legacy_signin_enabled()? || crate::assoc::run_at_signin()?,
                "optedOut": e.settings().admin_opt_out,
            })),
            "extension_info" => {
                let exe = std::env::current_exe()?;
                let dir = exe.parent().context("can't find the extension folder")?.join("extension");
                let chrome = dir.join("chrome");
                let firefox = dir.join("firefox");
                Ok(json!({
                    "path": chrome.to_string_lossy(),
                    "firefox": firefox.to_string_lossy(),
                    "chromeExists": chrome.join("manifest.json").try_exists()?,
                    "firefoxExists": firefox.join("manifest.json").try_exists()?,
                }))
            }
            "startup_status" => {
                let task = crate::elevate::legacy_signin_enabled()?;
                Ok(json!({ "enabled": task || crate::assoc::run_at_signin()?, "admin": crate::elevate::is_admin(), "viaTask": task }))
            }
            "set_startup" => {
                let _change = self.startup_change.lock().await;
                let on: bool = arg(&args, "on")?;
                #[cfg(windows)]
                if crate::elevate::task_status(crate::elevate::TASK_LOGON)? {
                    crate::elevate::migrate_signin(&std::env::current_exe()?)?;
                }
                crate::assoc::set_run_at_signin(&std::env::current_exe()?, on)?;
                ok()
            }
            "remove_admin_tasks" => {
                let _change = self.startup_change.lock().await;
                if !crate::elevate::is_admin() {
                    bail!("Restart TwinTunnel as administrator to change this");
                }
                let exe = std::env::current_exe()?;
                let migrate = crate::elevate::legacy_signin_enabled()? && !crate::assoc::run_at_signin()?;
                if migrate {
                    crate::assoc::set_run_at_signin(&exe, true)?;
                }
                if let Err(e) = e.update_settings(|s| s.admin_opt_out = true) {
                    if migrate {
                        crate::assoc::set_run_at_signin(&exe, false).context("couldn't undo the change to Start with Windows")?;
                    }
                    return Err(e);
                }
                crate::elevate::remove_tasks()?;
                ok()
            }
            #[cfg(not(target_os = "android"))]
            "programs" => Ok(json!(tokio::task::spawn_blocking(crate::apps::owner::running).await?)),
            #[cfg(not(target_os = "android"))]
            "program_name" => Ok(json!({ "name": crate::apps::owner::title(&arg::<String>(&args, "path")?) })),
            #[cfg(not(target_os = "android"))]
            "save_app_rule" => {
                let mut rule: crate::apps::AppRule = arg(&args, "rule")?;
                let ids: Vec<String> = e.links().iter().map(|l| l.id()).collect();
                crate::apps::check(&mut rule, &e.settings().apps, &ids)?;
                let id = rule.id.clone();
                let needs = self.change_apps(|v| match v.iter_mut().find(|r| r.id == rule.id) {
                    Some(r) => *r = rule,
                    None => v.push(rule),
                }).await?;
                Ok(json!({ "id": id, "needsAdmin": needs }))
            }
            #[cfg(not(target_os = "android"))]
            "enable_app_rule" => {
                let (id, on): (String, bool) = (arg(&args, "id")?, arg(&args, "on")?);
                let needs = self.change_apps(|v| v.iter_mut().filter(|r| r.id == id).for_each(|r| r.enabled = on)).await?;
                Ok(json!({ "needsAdmin": needs && on }))
            }
            #[cfg(not(target_os = "android"))]
            "remove_app_rule" => {
                let id: String = arg(&args, "id")?;
                self.change_apps(|v| v.retain(|r| r.id != id)).await?;
                ok()
            }
            // small text files the user picked in Windows' own file window
            "read_text_file" => Ok(json!({ "text": crate::disk::read_text(Path::new(&arg::<String>(&args, "path")?))? })),
            "save_text_file" => {
                crate::disk::save_text(Path::new(&arg::<String>(&args, "path")?), &arg::<String>(&args, "text")?)?;
                ok()
            }
            "torrent_default_app" => Ok(json!({ "isDefault": crate::assoc::is_default()? })),
            "set_torrent_default_app" => {
                crate::assoc::make_default(&std::env::current_exe()?)?;
                ok()
            }
            "remove_download" => {
                self.downloads.remove(&arg::<String>(&args, "id")?, opt(&args, "deleteFiles").unwrap_or(false)).await?;
                ok()
            }
            "download_path" => Ok(json!({ "path": self.downloads.reveal_path(&arg::<String>(&args, "id")?)? })),

            "system_wide" => {
                let on: bool = arg(&args, "on")?;
                match self.set_system_wide(on).await {
                    Ok(()) => ok(),
                    Err(err) if err.to_string() == NEEDS_ADMIN => Ok(json!({ "needsAdmin": true })),
                    Err(err) => {
                        *self.system_error.lock().unwrap() = Some(format!("{err:#}"));
                        Err(err)
                    }
                }
            }
            // @personal-begin
            #[cfg(feature = "search")]
            "search" => {
                let query: String = arg(&args, "query")?;
                let category = opt::<String>(&args, "category").unwrap_or_default();
                Ok(json!(self.search.run(&self.engine.proxy_addr(), &query, &category).await?))
            }
            #[cfg(feature = "search")]
            "search_settings" => self.search.settings(),
            #[cfg(feature = "search")]
            "set_search_provider" => {
                self.search.set_provider(&arg::<String>(&args, "id")?, arg(&args, "on")?)?;
                self.search.settings()
            }
            #[cfg(feature = "search")]
            "set_search_options" => {
                self.search.set_options(&args)?;
                self.search.settings()
            }
            #[cfg(feature = "search")]
            "forget_search" => {
                self.search.forget_history(opt::<String>(&args, "query").as_deref())?;
                self.search.settings()
            }
            #[cfg(feature = "search")]
            "save_indexer" => {
                self.search.save_indexer(&self.engine.proxy_addr(), &args).await?;
                self.search.settings()
            }
            #[cfg(feature = "search")]
            "remove_indexer" => {
                self.search.remove_indexer(&arg::<String>(&args, "id")?)?;
                self.search.settings()
            }
            #[cfg(feature = "search")]
            "set_indexer_on" => {
                self.search.set_indexer_on(&arg::<String>(&args, "id")?, arg(&args, "on")?)?;
                self.search.settings()
            }
            #[cfg(feature = "search")]
            "bookmark" => {
                self.search.bookmark(arg(&args, "hit")?, arg(&args, "on")?)?;
                self.search.settings()
            }
            #[cfg(feature = "search")]
            "export_bookmarks" => self.search.export_bookmarks(),
            #[cfg(feature = "search")]
            "export_indexers_zip" => Ok(json!({ "data": self.search.export_pack(args["json"].as_bool().unwrap_or(false))? })),
            #[cfg(feature = "search")]
            "import_indexers_zip" => {
                let added = self.search.import_indexers(&arg::<String>(&args, "data")?)?;
                Ok(json!({ "added": added, "settings": self.search.settings()? }))
            }
            #[cfg(feature = "search")]
            "import_bookmarks" => {
                let data: Value = serde_json::from_str(&arg::<String>(&args, "data")?).map_err(|_| anyhow!("That file isn't a bookmarks export"))?;
                let (added, duplicates, invalid) = self.search.import_bookmarks(&data)?;
                Ok(json!({ "added": added, "duplicates": duplicates, "invalid": invalid, "settings": self.search.settings()? }))
            }
            #[cfg(feature = "search")]
            "download_hit" => {
                // a result picked in search: its magnet, or the page or .torrent it has to come from
                let networks = requested_networks(&args)?;
                self.downloads.validate_networks(&networks)?;
                let magnet = opt::<String>(&args, "magnet").filter(|m| m.starts_with("magnet:"));
                let source = match magnet {
                    Some(m) => ttsearch::Resolved::Magnet(m),
                    None => {
                        let page: String = arg(&args, "page")?;
                        let route = if networks.is_empty() { None } else {
                            anyhow::ensure!(e.pick_torrent_link(&networks).is_some(), "No selected network can fetch this result right now");
                            Some(e.new_torrent_route(&networks))
                        };
                        let _revoke = route.as_ref().map(|route| route.cancel.clone().drop_guard());
                        let scoped_proxy = route.as_ref().map(|route| e.torrent_tracker_proxy(route)).transpose()?;
                        self.search.resolve(
                            &e.proxy_addr(), &page, opt::<String>(&args, "providerId").as_deref(),
                            opt::<String>(&args, "pageKey").as_deref(), scoped_proxy.as_deref(),
                        ).await?
                    }
                };
                let id = match source {
                    ttsearch::Resolved::Magnet(m) => self.downloads.add_named(&m, networks, opt(&args, "dir"), true, None, None, true).await?,
                    ttsearch::Resolved::Torrent(bytes) => {
                        let name = opt::<String>(&args, "name").unwrap_or_else(|| "torrent".into());
                        self.downloads.import_torrent_file_on(&format!("{name}.torrent"), bytes, &networks, opt(&args, "dir"), true, true).await?
                    }
                };
                Ok(json!({ "id": id }))
            }
            // @personal-end
            other => bail!("unknown command {other}"),
        }
    }

    /// A network's data budget (its uplink's), or null before its connection has been seen.
    fn budget_json(&self, l: &Arc<crate::link::Link>) -> Value {
        let Some(a) = l.allowance() else { return Value::Null };
        let q = &self.engine.quotas;
        let cfg = q.config(&a.key);
        let shared = self.engine.links().iter().filter(|o| o.cfg.read().unwrap().uplink.as_deref() == Some(a.key.as_str())).count();
        json!({
            "used": a.used(),
            "limit": a.limit(),
            "resetDay": cfg.reset_day,
            "nextReset": q.next_reset_ms(&a.key),
            "blocked": !a.allowed(),
            "broken": a.broken(),
            "shared": shared,
            "mobile": a.key == "android:mobile",
        })
    }

    // A disconnected or slow destination drive must not hold up the whole UI snapshot.
    fn displayed_disk_space(&self, path: &Path) -> Option<u64> {
        let mut cache = self.disk_space.lock().unwrap();
        let same_path = cache.last.as_ref().filter(|(last, _, _)| last.as_path() == path);
        let value = same_path.and_then(|(_, _, bytes)| *bytes);
        if !cache.reading && same_path.is_none_or(|(_, at, _)| at.elapsed() >= Duration::from_secs(5)) {
            cache.reading = true;
            let path = path.to_owned();
            let cache = self.disk_space.clone();
            tokio::task::spawn_blocking(move || {
                let bytes = crate::disk::free_space(&path);
                let mut cache = cache.lock().unwrap();
                cache.last = Some((path, Instant::now(), bytes));
                cache.reading = false;
            });
        }
        value
    }

    async fn state(&self) -> Value {
        let download_dir = self.downloads.default_dir();
        let download_free = self.displayed_disk_space(&download_dir);
        let e = &self.engine;
        let s = e.settings();
        let (adapters, adapter_scan_stale) = e.adapter_inventory();
        let usable = e.usable();
        let links: Vec<Value> = e
            .links()
            .iter()
            .map(|l| {
                let cfg = l.cfg.read().unwrap().clone();
                let ad = l.adapter.read().unwrap().clone();
                let tunnel = l.tunnel.read().unwrap().clone();
                let temporarily_paused = l.temporarily_paused();
                json!({
                    "id": cfg.id,
                    "name": cfg.name,
                    "adapter": cfg.adapter,
                    "adapterKind": ad.as_ref().map(|a| a.kind),
                    "adapterIp": ad.as_ref().map(|a| a.ipv4.to_string()),
                    "vpn": cfg.vpn.is_some(),
                    "provider": l.provider.read().unwrap().clone(),
                    "color": cfg.color,
                    "weight": cfg.weight,
                    "enabled": cfg.enabled && !temporarily_paused,
                    "enabledInSettings": cfg.enabled,
                    "temporarilyPaused": temporarily_paused,
                    "state": l.state(),
                    "usable": usable.iter().any(|u| Arc::ptr_eq(u, l)),
                    "active": l.active.load(Ordering::Relaxed).max(0),
                    "total": l.total.load(Ordering::Relaxed),
                    "failures": l.failures.load(Ordering::Relaxed),
                    "down": l.rx_rate.load(Ordering::Relaxed),
                    "up": l.tx_rate.load(Ordering::Relaxed),
                    "downTotal": l.rx.load(Ordering::Relaxed),
                    "upTotal": l.tx.load(Ordering::Relaxed),
                    "endpoint": tunnel.as_ref().map(|t| t.endpoint().to_string()),
                    "handshakeAgeSec": tunnel.as_ref().and_then(|t| t.handshake_age()).map(|d| d.as_secs()),
                    "priority": cfg.priority,
                    "downMbps": cfg.down_mbps,
                    "upMbps": cfg.up_mbps,
                    "hotspot": cfg.hotspot,
                    "healthTarget": cfg.health_target.map(|target| target.to_string()),
                    "budget": self.budget_json(l),
                })
            })
            .collect();
        let used: Vec<String> = e.links().iter().map(|l| l.cfg.read().unwrap().adapter.to_lowercase()).collect();
        let adapters: Vec<Value> = adapters
            .iter()
            .map(|a| json!({ "name": a.name, "description": a.description, "ipv4": a.ipv4, "kind": a.kind, "gateway": a.gateway, "used": used.contains(&a.name.to_lowercase()) }))
            .collect();
        let admin = crate::elevate::is_admin();
        #[cfg(target_os = "android")]
        let (whole_on, apps, warning) = (self.system.lock().await.is_some(), json!([]), None::<String>);
        #[cfg(not(target_os = "android"))]
        let (whole_on, apps, warning) = {
            // never waits for one that's starting: this runs every second
            let router = self.router.try_lock().ok();
            let running = router.as_ref().and_then(|r| r.as_ref()).filter(|r| r.alive());
            let protection = crate::apps::protection(&s.apps, running.is_some(), router.is_none() || !admin);
            let apps: Vec<Value> = s
                .apps
                .iter()
                .zip(protection)
                .map(|(a, protection)| {
                    let st = running.and_then(|r| r.stats(&a.id));
                    let n = |f: fn(&crate::apps::RuleStats) -> u64| st.as_ref().map_or(0, |s| f(s));
                    let mut v = json!(a);
                    v["running"] = json!(running.is_some() && a.enabled);
                    v["active"] = json!(n(|s| s.active.load(Ordering::Relaxed).max(0) as u64));
                    v["down"] = json!(n(|s| s.down_rate.load(Ordering::Relaxed)));
                    v["up"] = json!(n(|s| s.up_rate.load(Ordering::Relaxed)));
                    v["total"] = json!(n(|s| s.down.load(Ordering::Relaxed) + s.up.load(Ordering::Relaxed)));
                    v["by"] = json!(st.as_ref().map(|s| s.by_network.lock().unwrap_or_else(|e| e.into_inner()).clone()).unwrap_or_default());
                    let missing = a.enabled && running.is_some_and(|r| r.rule_path_missing(&a.path));
                    v["protection"] = json!(if missing { crate::apps::Protection::Unavailable } else { protection });
                    v["error"] = if missing {
                        if a.folder {
                            json!("The selected folder is unavailable. Select its current location to route executables inside it.")
                        } else {
                            json!("The selected executable could not be found. If the app moved after an update, select its new executable to route it.")
                        }
                    } else {
                        json!(st.as_ref().and_then(|s| s.error.lock().unwrap_or_else(|e| e.into_inner()).clone()))
                    };
                    v
                })
                .collect();
            (router.is_none() && s.system_wide || running.is_some_and(|r| r.whole()), json!(apps), running.and_then(|r| r.warning()))
        };
        let now = Instant::now();
        let temporary_speed = self.downloads.temporary_limit.lock().unwrap().filter(|(until, _)| *until > now);
        json!({
            "links": links,
            "adapters": adapters,
            "adapterScanStale": adapter_scan_stale,
            "settings": {
                "listen": s.listen,
                "allowDirect": s.allow_direct,
                "downloadDir": download_dir,
                "downloadDirConfigured": s.download_dir.is_some(),
                "askDownloadFolder": s.ask_download_folder,
                "uiLanguage": s.ui_language,
                "organizeDownloads": s.organize_downloads,
                "downloadCategories": s.download_categories.iter()
                    .map(|(ext, folder)| format!("{ext}={folder}"))
                    .collect::<Vec<_>>().join("\n"),
                "useMpv": s.use_mpv,
                "preventSleep": s.prevent_sleep,
                "temporarySpeed": temporary_speed.map(|(_, limit)| limit),
                "temporarySpeedUntil": temporary_speed.map(|(until, _)| chrono::Utc::now().timestamp_millis() + (until - now).as_millis() as i64),
                "downloadFree": download_free,
                "systemWide": s.system_wide,
                "torrentDownLimit": s.torrent_down_limit,
                "torrentUpLimit": s.torrent_up_limit,
                "maxActiveTorrents": s.max_active_torrents,
                "seedRatio": s.seed_ratio,
                "maxActiveHttp": s.max_active_http,
                "schedule": s.schedule,
                "slowMode": s.slow_mode,
                "slowLimit": s.slow_limit,
                "protectRealtime": s.protect_realtime,
            },
            "restoreNeedsRetry": self.restore_needs_retry,
            "backupInUse": e.backup_in_use(),
            "profiles": s.profiles.iter().map(|p| json!({
                "id": p.id, "name": p.name, "port": p.port, "route": p.route,
                "listening": e.door_open(&p.id),
                "error": e.door_errors.lock().unwrap().get(&p.id).cloned(),
            })).collect::<Vec<_>>(),
            "rules": s.rules,
            "apps": apps,
            "proxyError": e.proxy_error(),
            "events": e.events().into_iter().filter(|event| event.kind != "download_complete").collect::<Vec<_>>(),
            "restartRequired": e.frozen.load(std::sync::atomic::Ordering::SeqCst),
            "history": e.history(),
            "system": {
                "on": whole_on,
                "admin": admin,
                "error": self.system_error.lock().unwrap().clone(),
                "warning": warning,
                "platform": std::env::consts::OS,
            },
            "downloads": self.downloads.list(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_download_networks_are_rejected() {
        assert_eq!(requested_networks(&json!({})).unwrap(), Vec::<String>::new());
        assert_eq!(requested_networks(&json!({ "networks": ["wifi"] })).unwrap(), ["wifi"]);
        for invalid in [json!(null), json!("wifi"), json!([42]), json!({})] {
            assert!(requested_networks(&json!({ "networks": invalid })).is_err());
        }
    }

    #[tokio::test]
    async fn removing_a_network_stops_its_pinned_proxy() {
        let dir = std::env::temp_dir().join(format!("tt-pinned-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), br#"{"listen":"127.0.0.1:0"}"#).unwrap();
        let app = App::start(&dir).await.unwrap();
        let id = app.engine.add_link("Offline fixture", "tt-nonexistent-test-adapter", None).await.unwrap();
        let args = json!({ "id": id });
        let pinned = app.call("pinned_proxy", args.clone()).await.unwrap();
        let addr = pinned["listen"].as_str().unwrap();
        assert_eq!(app.call("pinned_proxy", args.clone()).await.unwrap(), pinned);
        app.call("remove_network", args.clone()).await.unwrap();
        assert!(app.call("pinned_proxy", args).await.is_err());
        // Windows can take just over two seconds to refuse a loopback connection.
        let timeout = std::time::Duration::from_secs(if cfg!(windows) { 5 } else { 1 });
        tokio::time::timeout(timeout, async {
            while tokio::net::TcpStream::connect(addr).await.is_ok() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        app.shutdown().await;
        let _ = std::fs::remove_dir_all(dir);
    }
}
