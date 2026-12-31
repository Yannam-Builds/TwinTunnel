//! Whole-phone mode: the phone's VPN service makes a virtual adapter that catches every app's
//! traffic, and this hands it to the app's own SOCKS5 proxy, which spreads it over the networks and
//! their tunnels. (On a PC, apps/ does this, for the whole PC or for single programs.)

#[cfg(target_os = "android")]
use anyhow::anyhow;
#[cfg(not(target_os = "android"))]
use anyhow::{bail, Context};
use anyhow::Result;

#[cfg(target_os = "android")]
pub struct SystemWide {
    cancel: tokio_util::sync::CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

/// Runs one of the OS's own network commands, without a console flashing up.
#[cfg(not(target_os = "android"))]
pub(crate) fn run(cmd: &std::ffi::OsStr, args: &[&str]) -> Result<()> {
    let mut c = std::process::Command::new(cmd);
    let cmd = cmd.to_string_lossy();
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    // Called on a blocking worker so a stuck network command can't hold startup.
    let out = tokio::runtime::Handle::current().block_on(async {
        let mut c = tokio::process::Command::from(c);
        c.kill_on_drop(true);
        tokio::time::timeout(std::time::Duration::from_secs(5), c.output()).await
    }).with_context(|| format!("{cmd} timed out"))?
        .with_context(|| format!("could not run {cmd}"))?;
    if !out.status.success() {
        bail!("{cmd} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stdout).trim().to_string() + String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

#[cfg(target_os = "android")]
impl SystemWide {
    /// The descriptor of the VPN service's adapter; its routes are part of that service, so there's
    /// nothing to add or remove here.
    pub fn start_fd(proxy: &str, fd: std::os::fd::OwnedFd) -> Result<SystemWide> {
        use std::os::fd::AsRawFd;
        let mut args = tun2proxy::Args::default();
        args.proxy(socks5_impl::ProxyParameters::try_from(format!("socks5://{proxy}").as_str()).map_err(|e| anyhow!("{e}"))?)
            .tun_fd(Some(fd.as_raw_fd()))
            .close_fd_on_drop(false)
            .setup(false)
            .dns(tun2proxy::ArgDns::OverTcp)
            .dns_addr("1.1.1.1".parse().unwrap())
            .ipv6_enabled(false);
        let cancel = tokio_util::sync::CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            // Own the descriptor even if the task is cancelled before its first poll.
            let _fd = fd;
            if let Err(e) = tun2proxy::general_run_async(args, 1500, false, token).await {
                tracing::error!("whole-phone mode stopped: {e}");
            }
        });
        Ok(SystemWide { cancel, task })
    }

    pub fn stop(self) {
        self.cancel.cancel();
        self.task.abort();
    }
}
