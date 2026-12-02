//! Whole-PC mode: a virtual adapter (Wintun) catches every app's traffic and hands it to the
//! app's own SOCKS5 proxy, which spreads it over the networks and their tunnels.
//!
//! Routing is done here rather than by tun2proxy's setup, which on Windows deletes every default
//! route when it stops and puts back only one: with two adapters that would cut one off. Instead
//! two half-routes (0.0.0.0/1, 128.0.0.0/1) point at the virtual adapter. They beat any default
//! route without touching it, so the adapters keep their own routes, which the tunnels need,
//! since their sockets are pinned to an adapter. The half-routes are added as "active only":
//! Windows forgets them at the next restart, so even a crash can't leave the PC without internet.

use anyhow::{anyhow, bail, Context, Result};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const ADAPTER: &str = "TwinTunnel";

pub struct SystemWide {
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
    routes: Vec<Vec<String>>,
}

fn run(cmd: &str, args: &[&str]) -> Result<()> {
    let mut c = std::process::Command::new(cmd);
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flashing up
    }
    let out = c.output().with_context(|| format!("could not run {cmd}"))?;
    if !out.status.success() {
        bail!("{cmd} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stdout).trim().to_string() + String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

impl SystemWide {
    /// Starts whole-PC mode, forwarding to the SOCKS5 proxy at `proxy` ("127.0.0.1:1080").
    /// `only` limits the routes to given prefixes (for testing); None routes everything.
    pub async fn start(proxy: &str, only: Option<Vec<String>>) -> Result<SystemWide> {
        if !crate::elevate::is_admin() {
            bail!("Whole-PC mode needs administrator rights");
        }
        #[cfg(windows)]
        {
            let dll = std::env::current_exe()?.with_file_name("wintun.dll");
            if !dll.exists() {
                bail!("wintun.dll is missing next to the app ({})", dll.display());
            }
        }
        let mut args = tun2proxy::Args::default();
        args.proxy(socks5_impl::ProxyParameters::try_from(format!("socks5://{proxy}").as_str()).map_err(|e| anyhow!("{e}"))?)
            .tun(ADAPTER.into())
            .setup(false)
            // DNS packets that reach the adapter go to 1.1.1.1 over TCP through the proxy, so
            // name lookups travel inside the tunnels as well.
            .dns(tun2proxy::ArgDns::OverTcp)
            .dns_addr("1.1.1.1".parse().unwrap())
            .ipv6_enabled(true);
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            if let Err(e) = tun2proxy::general_run_async(args, 1500, false, token).await {
                tracing::error!("whole-PC mode stopped: {e}");
            }
        });
        // wait for the adapter to exist
        let mut found = false;
        for _ in 0..50 {
            if adapter_ready() {
                found = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if !found {
            cancel.cancel();
            bail!("the virtual adapter did not appear (is wintun.dll the right one for this PC?)");
        }
        let prefixes = only.unwrap_or_else(|| vec!["0.0.0.0/1".into(), "128.0.0.0/1".into(), "::/1".into(), "8000::/1".into()]);
        let mut sw = SystemWide { cancel, task, routes: vec![] };
        if let Err(e) = sw.add_routes(&prefixes) {
            sw.stop();
            return Err(e);
        }
        Ok(sw)
    }

    /// Android: the phone's VPN service made the virtual adapter and hands over its descriptor;
    /// the routes are part of that service, so there's nothing to add or remove here.
    #[cfg(unix)]
    pub fn start_fd(proxy: &str, fd: i32) -> Result<SystemWide> {
        let mut args = tun2proxy::Args::default();
        args.proxy(socks5_impl::ProxyParameters::try_from(format!("socks5://{proxy}").as_str()).map_err(|e| anyhow!("{e}"))?)
            .tun_fd(Some(fd))
            .close_fd_on_drop(true)
            .setup(false)
            .dns(tun2proxy::ArgDns::OverTcp)
            .dns_addr("1.1.1.1".parse().unwrap())
            .ipv6_enabled(false);
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            if let Err(e) = tun2proxy::general_run_async(args, 1500, false, token).await {
                tracing::error!("whole-phone mode stopped: {e}");
            }
        });
        Ok(SystemWide { cancel, task, routes: vec![] })
    }

    #[cfg(windows)]
    fn add_routes(&mut self, prefixes: &[String]) -> Result<()> {
        // The adapter goes first for DNS and gets 1.1.1.1, so lookups also go into the tunnels.
        let _ = run("netsh", &["interface", "ipv4", "set", "interface", ADAPTER, "metric=1"]);
        let _ = run("netsh", &["interface", "ipv4", "set", "dnsservers", ADAPTER, "static", "1.1.1.1", "primary", "validate=no"]);
        for p in prefixes {
            let family = if p.contains(':') { "ipv6" } else { "ipv4" };
            let mut add = vec!["interface".to_string(), family.into(), "add".into(), "route".into(), p.clone(), ADAPTER.into()];
            if family == "ipv4" {
                add.push("10.0.0.1".into());
            }
            add.extend(["metric=1".into(), "store=active".into()]);
            let refs: Vec<&str> = add.iter().map(String::as_str).collect();
            match run("netsh", &refs) {
                Ok(()) => self.routes.push(vec!["interface".into(), family.into(), "delete".into(), "route".into(), p.clone(), ADAPTER.into()]),
                // Without IPv6 on this PC the IPv6 half-routes can't be added; nothing to catch.
                Err(_) if family == "ipv6" => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    fn add_routes(&mut self, prefixes: &[String]) -> Result<()> {
        run("ip", &["link", "set", "dev", ADAPTER, "up"])?;
        for p in prefixes.iter().filter(|p| !p.contains(':')) {
            run("ip", &["route", "add", p, "dev", ADAPTER])?;
            self.routes.push(vec!["route".into(), "del".into(), p.clone(), "dev".into(), ADAPTER.into()]);
        }
        Ok(())
    }

    pub fn stop(self) {
        let cmd = if cfg!(windows) { "netsh" } else { "ip" };
        for r in &self.routes {
            let refs: Vec<&str> = r.iter().map(String::as_str).collect();
            let _ = run(cmd, &refs);
        }
        self.cancel.cancel();
        self.task.abort();
    }
}

fn adapter_ready() -> bool {
    #[cfg(windows)]
    {
        std::process::Command::new("netsh")
            .args(["interface", "show", "interface", ADAPTER])
            .creation_flags_hidden()
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        std::path::Path::new(&format!("/sys/class/net/{ADAPTER}")).exists()
    }
}

#[cfg(windows)]
trait Hidden {
    fn creation_flags_hidden(&mut self) -> &mut Self;
}
#[cfg(windows)]
impl Hidden for std::process::Command {
    fn creation_flags_hidden(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        self.creation_flags(0x0800_0000)
    }
}
