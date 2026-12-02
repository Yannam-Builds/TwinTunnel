//! Everything the UI can ask for, behind one `call(command, args)` entry point. The Windows app
//! exposes it as a Tauri command; the dev server exposes the same function over HTTP.

use crate::adapters;
use crate::download::Downloads;
use crate::engine::Engine;
use crate::link::LinkState;
use crate::system::SystemWide;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::sync::Mutex;

pub struct App {
    pub engine: Arc<Engine>,
    pub downloads: Arc<Downloads>,
    system: Mutex<Option<SystemWide>>,
    system_error: std::sync::Mutex<Option<String>>,
    bridge: std::sync::Mutex<Option<Arc<crate::bridge::Bridge>>>,
    pinned: tokio::sync::Mutex<std::collections::HashMap<String, String>>,
    speedtest: Arc<crate::speedtest::SpeedTest>,
}

/// Returned by `system_wide` when admin rights are needed: the app then restarts itself elevated.
pub const NEEDS_ADMIN: &str = "needs_admin";

fn arg<T: for<'de> Deserialize<'de>>(args: &Value, key: &str) -> Result<T> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null)).with_context(|| format!("bad or missing '{key}'"))
}

fn opt<T: for<'de> Deserialize<'de>>(args: &Value, key: &str) -> Option<T> {
    args.get(key).cloned().and_then(|v| serde_json::from_value(v).ok())
}

impl App {
    pub async fn start(dir: &Path) -> Result<Arc<App>> {
        let engine = Engine::start(dir).await?;
        let downloads = Downloads::start(engine.clone()).await?;
        Ok(Arc::new(App { engine, downloads, system: Mutex::new(None), system_error: Default::default(), bridge: Default::default(), pinned: Default::default(), speedtest: Default::default() }))
    }

    /// Opens the door for the browser extension. `on_open` gets magnet links to show in the picker.
    pub async fn start_bridge(&self, on_open: Arc<dyn Fn(String) + Send + Sync>) {
        let b = crate::bridge::Bridge::start(self.downloads.clone(), on_open).await;
        *self.bridge.lock().unwrap() = Some(b);
    }

    /// Turns whole-PC mode on if it was on last time and this copy has the rights for it.
    pub async fn restore_system_wide(&self) {
        if self.engine.settings().system_wide && crate::elevate::is_admin() {
            if let Err(e) = self.set_system_wide(true).await {
                *self.system_error.lock().unwrap() = Some(format!("{e:#}"));
            }
        }
    }

    /// Android: whole-phone mode over the VPN service's virtual adapter.
    pub async fn start_vpn(&self, fd: i32) -> Result<()> {
        let mut sys = self.system.lock().await;
        if let Some(old) = sys.take() {
            old.stop();
        }
        #[cfg(unix)]
        {
            *sys = Some(SystemWide::start_fd(&self.engine.settings().listen, fd)?);
        }
        #[cfg(not(unix))]
        {
            let _ = fd;
            bail!("a VPN descriptor only exists on Android");
        }
        self.engine.set_system_wide_pref(true)?;
        *self.system_error.lock().unwrap() = None;
        self.engine.emit("info", "Whole-phone mode is on: every app now uses your networks and their tunnels");
        Ok(())
    }

    pub async fn stop_vpn(&self, remember_off: bool) {
        if let Some(sw) = self.system.lock().await.take() {
            sw.stop();
            self.engine.emit("info", "Whole-phone mode is off");
        }
        if remember_off {
            let _ = self.engine.set_system_wide_pref(false);
        }
    }

    /// Saves everything without stopping anything (Android may kill the process at any moment).
    pub async fn shutdown_soft(&self) {
        self.downloads.save();
    }

    pub async fn shutdown(&self) {
        // the latest progress, so nothing from the last few seconds is lost
        self.downloads.save();
        if let Some(sw) = self.system.lock().await.take() {
            sw.stop();
        }
    }

    async fn set_system_wide(&self, on: bool) -> Result<()> {
        let mut sys = self.system.lock().await;
        if on {
            if sys.is_some() {
                return Ok(());
            }
            if !crate::elevate::is_admin() {
                self.engine.set_system_wide_pref(true)?; // so the elevated copy turns it on
                bail!(NEEDS_ADMIN);
            }
            let sw = SystemWide::start(&self.engine.settings().listen, None).await?;
            *sys = Some(sw);
            self.engine.set_system_wide_pref(true)?;
            self.engine.emit("info", "Whole-PC mode is on: every app now uses your networks and their tunnels");
        } else {
            if let Some(sw) = sys.take() {
                sw.stop();
                self.engine.emit("info", "Whole-PC mode is off");
            }
            self.engine.set_system_wide_pref(false)?;
        }
        *self.system_error.lock().unwrap() = None;
        Ok(())
    }

    pub async fn call(&self, cmd: &str, args: Value) -> Result<Value> {
        let e = &self.engine;
        let ok = || Ok(json!({ "ok": true }));
        match cmd {
            "state" => Ok(self.state().await),
            "adapters" => Ok(json!(adapters::list())),

            "add_network" => {
                let conf: Option<String> = opt(&args, "conf");
                let id = e.add_link(&arg::<String>(&args, "name")?, &arg::<String>(&args, "adapter")?, conf.as_deref()).await?;
                Ok(json!({ "id": id }))
            }
            "warp_network" => {
                let conf = crate::warp::register().await.context("couldn't create a free WARP account")?;
                let id = e.add_link(&arg::<String>(&args, "name")?, &arg::<String>(&args, "adapter")?, Some(&conf.to_text())).await?;
                Ok(json!({ "id": id }))
            }
            "remove_network" => {
                e.remove_link(&arg::<String>(&args, "id")?)?;
                ok()
            }
            "update_network" => {
                e.update_link(&arg::<String>(&args, "id")?, opt(&args, "name"), opt(&args, "enabled"), opt(&args, "weight"), opt(&args, "color"))?;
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
            "set_download_dir" => {
                e.set_download_dir(opt(&args, "dir"))?;
                ok()
            }

            "add_download" => {
                let paused = opt(&args, "paused").unwrap_or(false);
                // cookies, referrer and user agent of the browser page the download came from
                let extra = opt::<crate::download::Extra>(&args, "browser").and_then(crate::download::Extra::checked);
                let id = self.downloads.add_with(&arg::<String>(&args, "source")?, opt(&args, "networks").unwrap_or_default(), opt(&args, "dir"), paused, extra).await?;
                Ok(json!({ "id": id }))
            }
            "add_torrent_file" => {
                let bytes = base64::engine::general_purpose::STANDARD.decode(arg::<String>(&args, "data")?)?;
                let paused = opt(&args, "paused").unwrap_or(false);
                let id = self.downloads.add_torrent_file(&arg::<String>(&args, "name")?, bytes, opt(&args, "dir"), paused).await?;
                Ok(json!({ "id": id }))
            }
            "add_torrent_path" => {
                // a .torrent file opened from Explorer or the browser
                let path: String = arg(&args, "path")?;
                let bytes = std::fs::read(&path).with_context(|| format!("couldn't read {path}"))?;
                let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let paused = opt(&args, "paused").unwrap_or(false);
                let id = self.downloads.add_torrent_file(&name, bytes, opt(&args, "dir"), paused).await?;
                Ok(json!({ "id": id }))
            }
            "pause_download" => {
                self.downloads.pause(&arg::<String>(&args, "id")?).await?;
                ok()
            }
            "resume_download" => {
                self.downloads.resume(&arg::<String>(&args, "id")?).await?;
                ok()
            }
            "force_start" => {
                self.downloads.force_start(&arg::<String>(&args, "id")?)?;
                ok()
            }
            "torrent_detail" => self.downloads.torrent_detail(&arg::<String>(&args, "id")?),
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
                let ratio: Option<f64> = opt(&args, "seedRatio");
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
                        s.seed_ratio = ratio.filter(|r| *r > 0.0);
                    }
                })?;
                self.downloads.kick();
                ok()
            }
            "export_settings" => {
                let path: String = arg(&args, "path")?;
                self.downloads.save();
                let m = crate::backup::export(&e.dir, std::path::Path::new(&path), opt(&args, "includeDownloads").unwrap_or(true))?;
                Ok(json!({ "networks": m.networks, "downloads": m.downloads }))
            }
            "inspect_backup" => Ok(json!(crate::backup::inspect(std::path::Path::new(&arg::<String>(&args, "path")?))?)),
            "import_settings" => {
                self.downloads.save();
                let saved = crate::backup::import(&e.dir, std::path::Path::new(&arg::<String>(&args, "path")?))?;
                // from here until the restart, nothing writes the old state over the imported one
                e.frozen.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(json!({ "previous": saved, "restart": true }))
            }
            "speedtest_start" => {
                self.speedtest.start(e.clone(), opt(&args, "id"))?;
                ok()
            }
            "speedtest_status" => Ok(json!(self.speedtest.status())),
            "pinned_proxy" => {
                // "127.0.0.1:<port>" whose every connection goes through network `id`
                let id: String = arg(&args, "id")?;
                e.link(&id).ok_or_else(|| anyhow!("no such network"))?;
                let mut map = self.pinned.lock().await;
                if let Some(addr) = map.get(&id) {
                    return Ok(json!({ "listen": addr }));
                }
                let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
                let addr = l.local_addr()?.to_string();
                tokio::spawn(crate::socks::serve_pinned(l, Arc::downgrade(e), id.clone()));
                map.insert(id, addr.clone());
                Ok(json!({ "listen": addr }))
            }
            "bridge_status" => Ok(self.bridge.lock().unwrap().as_ref().map(|b| b.status()).unwrap_or(json!({ "port": 0, "connected": false, "lastSeen": 0 }))),
            "admin_status" => Ok(json!({
                "admin": crate::elevate::is_admin(),
                "askOnce": crate::elevate::task_exists(crate::elevate::TASK),
                "startAtSignin": crate::elevate::task_exists(crate::elevate::TASK_LOGON),
            })),
            "extension_info" => {
                let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("extension"))).unwrap_or_default();
                Ok(json!({ "path": dir.join("chrome").to_string_lossy(), "firefox": dir.join("firefox").to_string_lossy(), "exists": dir.join("chrome").join("manifest.json").exists() }))
            }
            "startup_status" => {
                let task = crate::elevate::task_exists(crate::elevate::TASK_LOGON);
                Ok(json!({ "enabled": task || crate::assoc::run_at_signin(), "admin": crate::elevate::is_admin(), "viaTask": crate::elevate::task_exists(crate::elevate::TASK) }))
            }
            "set_startup" => {
                let on: bool = arg(&args, "on")?;
                if crate::elevate::task_exists(crate::elevate::TASK) {
                    // the app runs elevated from its task; the sign-in task is part of it
                    if !crate::elevate::is_admin() {
                        bail!("Restart TwinTunnel first, so it has administrator rights to change this");
                    }
                    crate::elevate::set_start_at_signin(on)?;
                    crate::assoc::set_run_at_signin(&std::env::current_exe()?, false)?;
                } else {
                    crate::assoc::set_run_at_signin(&std::env::current_exe()?, on)?;
                }
                ok()
            }
            "set_start_at_signin" => {
                crate::elevate::set_start_at_signin(arg(&args, "on")?)?;
                ok()
            }
            "remove_admin_tasks" => {
                crate::elevate::remove_tasks()?;
                ok()
            }
            "torrent_default_app" => Ok(json!({ "isDefault": crate::assoc::is_default() })),
            "set_torrent_default_app" => {
                crate::assoc::make_default(&std::env::current_exe()?)?;
                ok()
            }
            "remove_download" => {
                self.downloads.remove(&arg::<String>(&args, "id")?, opt(&args, "deleteFiles").unwrap_or(false)).await?;
                ok()
            }
            "download_path" => Ok(json!({ "path": self.downloads.path_of(&arg::<String>(&args, "id")?)? })),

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
            other => bail!("unknown command {other}"),
        }
    }

    async fn state(&self) -> Value {
        let e = &self.engine;
        let s = e.settings();
        let adapters = adapters::list();
        let links: Vec<Value> = e
            .links()
            .iter()
            .map(|l| {
                let cfg = l.cfg.read().unwrap().clone();
                let ad = l.adapter.read().unwrap().clone();
                let tunnel = l.tunnel.read().unwrap().clone();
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
                    "enabled": cfg.enabled,
                    "state": l.state(),
                    "usable": matches!(l.state(), LinkState::Up | LinkState::NoInternet),
                    "active": l.active.load(Ordering::Relaxed).max(0),
                    "total": l.total.load(Ordering::Relaxed),
                    "failures": l.failures.load(Ordering::Relaxed),
                    "down": l.rx_rate.load(Ordering::Relaxed),
                    "up": l.tx_rate.load(Ordering::Relaxed),
                    "downTotal": l.rx.load(Ordering::Relaxed),
                    "upTotal": l.tx.load(Ordering::Relaxed),
                    "endpoint": tunnel.as_ref().map(|t| t.endpoint().to_string()),
                    "handshakeAgeSec": tunnel.as_ref().and_then(|t| t.handshake_age()).map(|d| d.as_secs()),
                })
            })
            .collect();
        let used: Vec<String> = e.links().iter().map(|l| l.cfg.read().unwrap().adapter.to_lowercase()).collect();
        let adapters: Vec<Value> = adapters
            .iter()
            .map(|a| json!({ "name": a.name, "description": a.description, "ipv4": a.ipv4, "kind": a.kind, "gateway": a.gateway, "used": used.contains(&a.name.to_lowercase()) }))
            .collect();
        json!({
            "links": links,
            "adapters": adapters,
            "settings": {
                "listen": s.listen,
                "allowDirect": s.allow_direct,
                "downloadDir": self.downloads.default_dir(),
                "systemWide": s.system_wide,
                "torrentDownLimit": s.torrent_down_limit,
                "torrentUpLimit": s.torrent_up_limit,
                "maxActiveTorrents": s.max_active_torrents,
                "seedRatio": s.seed_ratio,
            },
            "proxyError": e.proxy_error(),
            "events": e.events(),
            "history": e.history(),
            "system": {
                "on": self.system.lock().await.is_some(),
                "admin": crate::elevate::is_admin(),
                "error": self.system_error.lock().unwrap().clone(),
                "platform": std::env::consts::OS,
            },
            "downloads": self.downloads.list(),
        })
    }
}
