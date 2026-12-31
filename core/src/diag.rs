//! What holds the app's memory, logged every 10 s (target `ttcore::diag`), and a hard cap on the
//! process's memory on Windows so a runaway can't take the whole PC down with it.
//!
//! One line per tick for the process, one per network, one for torrents:
//!   diag mem private=… MiB peak=… MiB threads=… handles=… tasks=… whole_pc=…
//!   diag link <ordinal> relays=… total=… sockets=… (syn=… est=… closing=… closed=…) dying=…
//!        dev_rx=… dev_tx=… free=… spent=… queued_rx=… KiB queued_tx=… KiB buffers=… MiB
//!   diag torrents n=… peers queued=… connecting=… live=… dead=… seen=…
//! A tick where private memory grew more than GROWTH is logged as a warning.

use std::sync::Arc;
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(10);
const GROWTH: u64 = 256 << 20;

#[derive(Clone, Copy, Debug, Default)]
pub struct Mem {
    /// Commit charged to this process (Windows "private bytes"; Linux anonymous resident + swap).
    pub private: u64,
    pub peak: u64,
    pub threads: u64,
    pub handles: u64,
}

#[cfg(windows)]
pub fn mem() -> Mem {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    let mut m = Mem::default();
    // SAFETY: plain out-parameters sized as the API expects; the pseudo-handle needs no closing
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb) != 0 {
            m.private = c.PrivateUsage as u64;
            m.peak = c.PeakPagefileUsage as u64;
        }
        let mut h = 0u32;
        if GetProcessHandleCount(GetCurrentProcess(), &mut h) != 0 {
            m.handles = h as u64;
        }
    }
    m.threads = threads();
    m
}

#[cfg(windows)]
fn threads() -> u64 {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32};
    // SAFETY: a snapshot handle we close; THREADENTRY32 sized as required
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return 0;
        }
        let pid = std::process::id();
        let mut e: THREADENTRY32 = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut n = 0;
        if Thread32First(snap, &mut e) != 0 {
            loop {
                if e.th32OwnerProcessID == pid {
                    n += 1;
                }
                if Thread32Next(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        windows_sys::Win32::Foundation::CloseHandle(snap);
        n
    }
}

#[cfg(not(windows))]
pub fn mem() -> Mem {
    let mut m = Mem::default();
    let Ok(s) = std::fs::read_to_string("/proc/self/status") else { return m };
    let kib = |key: &str| s.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).unwrap_or(0) * 1024;
    m.private = kib("RssAnon:") + kib("VmSwap:");
    m.peak = kib("VmHWM:");
    m.threads = kib("Threads:") / 1024;
    m.handles = std::fs::read_dir("/proc/self/fd").map(|d| d.count() as u64).unwrap_or(0);
    m
}

/// Puts this process in a job whose per-process commit limit is `bytes`: past it, allocations
/// fail (the app stops itself) instead of the PC running out of memory. Child processes break
/// away silently, so helpers and the window's WebView keep their own budgets.
#[cfg(windows)]
pub fn cap_memory(bytes: u64) -> anyhow::Result<()> {
    use windows_sys::Win32::System::JobObjects::*;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: the job handle is deliberately kept open for the life of the process (closing it
    // would not lift the limit, but keeping it makes that obvious); the struct is fully initialised
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            anyhow::bail!("CreateJobObject: {}", std::io::Error::last_os_error());
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        info.ProcessMemoryLimit = bytes as usize;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
        {
            anyhow::bail!("SetInformationJobObject: {}", std::io::Error::last_os_error());
        }
        if AssignProcessToJobObject(job, GetCurrentProcess()) == 0 {
            anyhow::bail!("AssignProcessToJobObject: {}", std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn cap_memory(_bytes: u64) -> anyhow::Result<()> {
    Ok(())
}

fn mib(b: u64) -> u64 {
    b >> 20
}

/// One snapshot, as the log lines described above.
pub fn snapshot(app: &crate::api::App) -> (Mem, Vec<String>) {
    let m = mem();
    let tasks = tokio::runtime::Handle::try_current().map(|h| h.metrics().num_alive_tasks()).unwrap_or(0);
    let mut lines = vec![format!(
        "diag mem private={} MiB peak={} MiB threads={} handles={} tasks={} whole_pc={}",
        mib(m.private),
        mib(m.peak),
        m.threads,
        m.handles,
        tasks,
        app.whole_pc_state()
    )];
    for (index, l) in app.engine.links().iter().enumerate() {
        let relays = l.active.load(std::sync::atomic::Ordering::Relaxed);
        let total = l.total.load(std::sync::atomic::Ordering::Relaxed);
        let t = l.tunnel.read().unwrap().as_ref().map(|t| t.diag());
        lines.push(match t {
            Some(d) => format!(
                "diag link \"{}\" relays={relays} total={total} sockets={} (syn={} est={} closing={} closed={} udp={}) dying={} dev_rx={} dev_tx={} free={} spent={} queued_rx={} KiB queued_tx={} KiB buffers={} MiB",
                index + 1,
                d.sockets,
                d.syn,
                d.established,
                d.closing,
                d.closed,
                d.udp,
                d.dying,
                d.dev_rx,
                d.dev_tx,
                d.free,
                d.spent,
                d.queued_rx >> 10,
                d.queued_tx >> 10,
                mib(d.buffers)
            ),
            None => format!("diag link \"{}\" relays={relays} total={total} no tunnel", index + 1),
        });
    }
    if let Some(t) = app.downloads.torrent_diag() {
        lines.push(t);
    }
    (m, lines)
}

/// The shareable report accepts counters only. Local logs and error strings are never inputs.
#[cfg(any(target_os = "android", test))]
pub(crate) fn write_report(dir: &std::path::Path, m: Mem, networks: usize, active: u64) -> anyhow::Result<()> {
    let report = format!(
        "TwinTunnel diagnostics\nMemory (MiB): {}\nPeak (MiB): {}\nThreads: {}\nHandles: {}\nNetworks: {networks}\nActive connections: {active}\n",
        mib(m.private), mib(m.peak), m.threads, m.handles,
    );
    crate::store::replace(&dir.join("twintunnel-diagnostics.txt"), report.as_bytes())
}

#[test]
fn shared_report_is_rebuilt_from_counters_without_copying_private_text() {
    let dir = std::env::temp_dir().join(format!("tt-report-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let private = "synthetic-network synthetic-user https://example.invalid/?token=synthetic-secret";
    let report = dir.join("twintunnel-diagnostics.txt");
    let log = dir.join("twintunnel.log");
    std::fs::write(&log, private).unwrap();
    std::fs::write(&report, private).unwrap();
    write_report(&dir, Mem { private: 3 << 20, peak: 4 << 20, threads: 2, handles: 7 }, 1, 5).unwrap();
    assert_eq!(std::fs::read_to_string(report).unwrap(),
        "TwinTunnel diagnostics\nMemory (MiB): 3\nPeak (MiB): 4\nThreads: 2\nHandles: 7\nNetworks: 1\nActive connections: 5\n");
    assert_eq!(std::fs::read_to_string(log).unwrap(), private);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Logs a snapshot every 10 s for as long as the app runs.
pub fn spawn(app: &Arc<crate::api::App>) {
    let weak = Arc::downgrade(app);
    tokio::spawn(async move {
        let mut last = 0u64;
        let mut tick = tokio::time::interval(EVERY);
        loop {
            tick.tick().await;
            let Some(app) = weak.upgrade() else { break };
            let (m, lines) = snapshot(&app);
            let jump = m.private.saturating_sub(last) > GROWTH && last > 0;
            for l in &lines {
                if jump {
                    tracing::warn!(target: "ttcore::diag", "{l} (grew {} MiB in 10 s)", mib(m.private - last));
                } else {
                    tracing::info!(target: "ttcore::diag", "{l}");
                }
            }
            last = m.private;
        }
    });
}
