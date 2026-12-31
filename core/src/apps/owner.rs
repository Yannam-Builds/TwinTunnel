//! Which program a connection belongs to. The OS lists every open socket with its process id
//! (Windows: the IP Helper tables; Linux: /proc), so a packet's local port names its program.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Proto {
    Tcp,
    Udp,
}

/// A program that could be routed, for the picker.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Program {
    pub name: String,
    pub path: String,
    /// It has a window or a connection open: what people are likely looking for.
    pub online: bool,
}

/// How far up "started by" is followed (a launcher, its helper, the game).
const MAX_CHAIN: usize = 16;

struct Known {
    started: u64,
    chain: Vec<String>,
}

/// Remembers what each process is, so a busy program is looked up once. Process ids are reused,
/// so an entry only counts for the process that started at the same moment.
#[derive(Default)]
pub struct Programs(Mutex<HashMap<u32, Known>>, Mutex<std::collections::HashSet<u32>>, std::sync::atomic::AtomicU32);

impl Programs {
    /// Remembers ancestors for legacy-rule diagnostics while the starter is still running.
    pub fn watch(&self) {
        let now = os::pids();
        let new: Vec<u32> = {
            let mut seen = self.1.lock().unwrap();
            let new = now.difference(&seen).copied().collect();
            *seen = now;
            new
        };
        for pid in new {
            self.chain(pid);
        }
        // now and then: an id that ended and was given out again between two looks
        if self.2.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 8 != 7 {
            return;
        }
        let known: Vec<(u32, u64)> = self.0.lock().unwrap().iter().map(|(p, k)| (*p, k.started)).collect();
        for (pid, started) in known {
            if os::started(pid).is_some_and(|t| t != started) {
                self.chain(pid);
            }
        }
    }

    /// The program's path, then the path of the one that started it, and so on.
    pub fn chain(&self, pid: u32) -> Vec<String> {
        let Some(started) = os::started(pid) else { return vec![] };
        if let Some(k) = self.0.lock().unwrap().get(&pid).filter(|k| k.started == started) {
            return k.chain.clone();
        }
        let parents = os::parents();
        let mut chain = vec![];
        let (mut at, mut born) = (pid, started);
        while chain.len() < MAX_CHAIN {
            // what was noted about it earlier reaches further back: its own starter may be gone
            if let Some(k) = self.0.lock().unwrap().get(&at).filter(|k| k.started == born) {
                chain.extend(k.chain.iter().take(MAX_CHAIN - chain.len()).cloned());
                break;
            }
            let Some(path) = os::path(at) else { break };
            chain.push(path);
            let Some(&up) = parents.get(&at).filter(|p| **p != 0 && **p != at) else { break };
            // a "parent" younger than its child is another process that got the same id later
            match os::started(up) {
                Some(t) if t <= born => (at, born) = (up, t),
                other => {
                    // it has closed already (its number may even be someone else's now): what was
                    // noted while it ran still says who it was
                    if let Some(k) = self.0.lock().unwrap().get(&up).filter(|k| k.started <= born && other != Some(k.started)) {
                        chain.extend(k.chain.iter().take(MAX_CHAIN - chain.len()).cloned());
                    }
                    break;
                }
            }
        }
        if !chain.is_empty() {
            let mut m = self.0.lock().unwrap();
            if m.len() > 5000 {
                m.clear();
            }
            m.insert(pid, Known { started, chain: chain.clone() });
        }
        chain
    }
}

/// One row of the OS's socket list.
#[derive(Debug, Clone, Copy)]
struct Row {
    local: SocketAddr,
    remote: Option<SocketAddr>,
    pid: u32,
}

/// The process whose socket sent from `local` (to `remote`, for TCP). None = no such socket.
/// Fails when the OS wouldn't say.
#[derive(Debug)]
pub(super) enum LookupError {
    NoSocketTable,
    Ambiguous,
}

pub(super) fn find(proto: Proto, local: SocketAddr, remote: SocketAddr) -> Result<Option<u32>, LookupError> {
    let rows = os::sockets(proto, Some(local.port())).ok_or(LookupError::NoSocketTable)?;
    owner_in(&rows, proto, local, remote)
}

fn owner_in(rows: &[Row], proto: Proto, local: SocketAddr, remote: SocketAddr) -> Result<Option<u32>, LookupError> {
    let same = |a: IpAddr, b: IpAddr| a.to_canonical() == b.to_canonical();
    let ours = || rows.iter().filter(|r| r.local.port() == local.port() && r.pid != 0);
    let mut matching = ours().filter(|r| match proto {
        Proto::Tcp => same(r.local.ip(), local.ip()) && r.remote.is_some_and(|x| same(x.ip(), remote.ip()) && x.port() == remote.port()),
        // An IPv6 wildcard can send IPv4 too. A wildcard and a specific bind can share a port.
        Proto::Udp => same(r.local.ip(), local.ip()) || r.local.ip().is_unspecified() && (local.is_ipv4() || r.local.is_ipv6()),
    }).map(|r| r.pid);
    let first = matching.next();
    if matching.any(|pid| Some(pid) != first) {
        return Err(LookupError::Ambiguous);
    }
    Ok(first)
}

pub(super) use os::{track, Tracked};

/// When the process started, to distinguish it from a later process using the same ID.
pub fn started(pid: u32) -> Option<u64> {
    os::started(pid)
}

/// Running executable paths for strict folder filters. No directories are searched.
pub(super) fn active_images() -> impl Iterator<Item = String> {
    os::pids().into_iter().filter_map(|pid| track(pid).and_then(|p| p.path().filter(|_| p.alive())))
}

/// Programs running now, one entry per file, the ones using the network first.
pub fn running() -> Vec<Program> {
    let mut online: std::collections::HashSet<u32> = os::sockets(Proto::Tcp, None).unwrap_or_default().iter().filter(|r| r.remote.is_some_and(|x| !x.ip().is_unspecified() && !x.ip().is_loopback())).map(|r| r.pid).collect();
    online.extend(os::sockets(Proto::Udp, None).unwrap_or_default().iter().filter(|r| !r.local.ip().is_loopback()).map(|r| r.pid));
    let me = std::env::current_exe().ok().map(|p| p.to_string_lossy().to_lowercase());
    let mut by_path: HashMap<String, Program> = HashMap::new();
    for pid in os::parents().keys() {
        let Some(path) = os::path(*pid) else { continue };
        if os::part_of_system(&path) || Some(path.to_lowercase()) == me {
            continue;
        }
        let on = online.contains(pid);
        by_path
            .entry(path.to_lowercase())
            .and_modify(|p| p.online |= on)
            .or_insert_with(|| Program { name: title(&path), path, online: on });
    }
    let mut v: Vec<Program> = by_path.into_values().collect();
    v.sort_by(|a, b| b.online.cmp(&a.online).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    v
}

/// The program's own name for itself ("Google Chrome"), or its file name.
pub fn title(path: &str) -> String {
    os::description(path).filter(|d| !d.trim().is_empty()).unwrap_or_else(|| {
        let f = path.rsplit(['\\', '/']).next().unwrap_or(path);
        let f = f.strip_suffix(".exe").or_else(|| f.strip_suffix(".EXE")).unwrap_or(f);
        f.to_string()
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProcessIdentity {
    pub pid: u32,
    pub started: u64,
}

#[derive(Default)]
pub(super) struct ResetReport {
    pub closed: usize,
    pub failed: usize,
    pub table_available: bool,
}

type TcpTuple = (SocketAddr, SocketAddr);

fn captured_identity(row: &Row, adapter: IpAddr, captured: &HashMap<TcpTuple, ProcessIdentity>) -> Option<ProcessIdentity> {
    let remote = row.remote?;
    if row.local.ip() != adapter || local_net(remote.ip()) {
        return None;
    }
    captured.get(&(row.local, remote)).copied().filter(|process| process.pid == row.pid)
}

/// Close only established sockets previously accepted by this exact router for selected apps.
pub(super) fn reconnect_captured(
    adapter: IpAddr,
    captured: &HashMap<TcpTuple, ProcessIdentity>,
    selected: impl Fn(&str) -> bool,
) -> ResetReport {
    os::reset(|row| {
        let Some(identity) = captured_identity(row, adapter, captured) else { return false; };
        track(identity.pid).is_some_and(|process| {
            process.started() == Some(identity.started)
                && process.path().is_some_and(|path| process.alive() && selected(&path))
        })
    })
}

/// Drops IPv4 connections owned by selected executables so they reopen through the adapter.
pub(super) fn reconnect(ours: IpAddr, selected: impl Fn(&str) -> bool) -> usize {
    os::reset(|r| {
        let far = r.remote.is_some_and(|x| !x.ip().is_unspecified() && !local_net(x.ip()));
        far && r.local.ip() != ours && !r.local.ip().is_loopback() && track(r.pid).is_some_and(|process| {
            process.path().is_some_and(|path| process.alive() && selected(&path))
        })
    }).closed
}

/// Addresses that are never routed through the adapter (this PC, the local network).
pub fn local_net(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local() || a.is_multicast() || a.is_broadcast() || a.is_unspecified(),
        IpAddr::V6(a) => a.is_loopback() || a.is_multicast() || a.is_unspecified() || (a.segments()[0] & 0xffc0) == 0xfe80 || (a.segments()[0] & 0xfe00) == 0xfc00,
    }
}

#[cfg(windows)]
mod os {
    use super::{Proto, ResetReport, Row};
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::NetworkManagement::IpHelper::*;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    pub struct Tracked(OwnedHandle);
    impl Tracked {
        pub fn path(&self) -> Option<String> {
            process_path(self.0.as_raw_handle())
        }

        pub fn started(&self) -> Option<u64> {
            process_started(self.0.as_raw_handle())
        }

        pub fn alive(&self) -> bool {
            // SAFETY: this handle still refers to the original process, even if its PID is reused.
            unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_TIMEOUT }
        }
    }

    pub fn track(pid: u32) -> Option<Tracked> {
        const SYNCHRONIZE: u32 = 0x0010_0000;
        // SAFETY: a successful call gives us ownership of this handle.
        let h = unsafe { OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        (!h.is_null()).then(|| Tracked(unsafe { OwnedHandle::from_raw_handle(h) }))
    }

    struct Process(HANDLE);
    impl Process {
        fn open(pid: u32) -> Option<Process> {
            // SAFETY: a plain call; the handle is closed on drop
            let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            (!h.is_null()).then(|| Process(h))
        }
    }
    impl Drop for Process {
        fn drop(&mut self) {
            // SAFETY: opened by us
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn started(pid: u32) -> Option<u64> {
        process_started(Process::open(pid)?.0)
    }

    fn process_started(process: HANDLE) -> Option<u64> {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
        // SAFETY: four valid out-pointers
        let ok = unsafe { GetProcessTimes(process, &mut c, &mut e, &mut k, &mut u) };
        (ok != 0).then(|| ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64)
    }

    pub fn path(pid: u32) -> Option<String> {
        process_path(Process::open(pid)?.0)
    }

    fn process_path(process: HANDLE) -> Option<String> {
        let mut buf = vec![0u16; 1024];
        loop {
            let mut n = buf.len() as u32;
            // SAFETY: the handle is held by the caller and n is the buffer length in characters.
            let ok = unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut n) };
            if ok != 0 {
                return String::from_utf16(&buf[..n as usize]).ok().filter(|path| !path.is_empty());
            }
            // SAFETY: reads the error for the query immediately above.
            if unsafe { windows_sys::Win32::Foundation::GetLastError() } != windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER || buf.len() == 32768 {
                return None;
            }
            buf.resize(buf.len() * 2, 0);
        }
    }

    /// Just the process ids: a fraction of the work of `parents`.
    pub fn pids() -> std::collections::HashSet<u32> {
        let mut ids = vec![0u32; 4096];
        let mut used = 0;
        // SAFETY: the size is given in bytes, and `used` says how many were written
        let ok = unsafe { windows_sys::Win32::System::ProcessStatus::EnumProcesses(ids.as_mut_ptr(), (ids.len() * 4) as u32, &mut used) };
        ids.truncate(if ok != 0 { used as usize / 4 } else { 0 });
        ids.into_iter().collect()
    }

    pub fn parents() -> HashMap<u32, u32> {
        let mut m = HashMap::new();
        // SAFETY: the entry's size is set as required and the snapshot is closed
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return m;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snap, &mut e) != 0;
            while more {
                m.insert(e.th32ProcessID, e.th32ParentProcessID);
                more = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
        }
        m
    }

    /// Windows' own background programs: routing svchost by itself would be meaningless.
    pub fn part_of_system(path: &str) -> bool {
        let p = path.to_ascii_lowercase();
        !p.contains('\\') || p.contains("\\windows\\system32\\") || p.contains("\\windows\\systemapps\\") || p.contains("\\windows\\syswow64\\") || p.contains("msedgewebview2.exe")
    }

    /// Calls a "how big?" API until its table fits, and returns the raw table.
    fn table(call: impl Fn(*mut core::ffi::c_void, *mut u32) -> u32) -> Option<Vec<u64>> {
        let mut size = 64 * 1024u32;
        for _ in 0..6 {
            let mut buf = vec![0u64; (size as usize).div_ceil(8)]; // u64 for alignment
            size = (buf.len() * 8) as u32;
            match call(buf.as_mut_ptr() as *mut _, &mut size) {
                0 => return Some(buf),
                122 => size += 16 * 1024, // it grew: ask again with room to spare
                _ => return None,
            }
        }
        None
    }

    /// The rows behind a table's count field.
    /// SAFETY: `buf` is empty or a table whose rows of `R` start at R's alignment after the count.
    unsafe fn rows<R: Copy>(buf: &[u64]) -> &[R] {
        if buf.is_empty() {
            return &[];
        }
        let base = buf.as_ptr() as *const u8;
        // SAFETY: see above; the count is clamped to what the buffer holds
        unsafe {
            let n = *(base as *const u32) as usize;
            let off = 4usize.next_multiple_of(std::mem::align_of::<R>());
            let fits = (buf.len() * 8 - off) / std::mem::size_of::<R>();
            std::slice::from_raw_parts(base.add(off) as *const R, n.min(fits))
        }
    }

    fn port(p: u32) -> u16 {
        u16::from_be(p as u16)
    }
    fn v4(a: u32, p: u32) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::from(u32::from_be(a))), port(p))
    }
    fn v6(a: [u8; 16], p: u32) -> SocketAddr {
        SocketAddr::new(IpAddr::V6(Ipv6Addr::from(a)), port(p))
    }

    fn tcp4() -> Option<Vec<u64>> {
        table(|b, n| unsafe { GetExtendedTcpTable(b, n, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_ALL, 0) })
    }

    fn active_tcp_owner(state: u32) -> bool {
        matches!(state as MIB_TCP_STATE, MIB_TCP_STATE_SYN_SENT | MIB_TCP_STATE_SYN_RCVD | MIB_TCP_STATE_ESTAB)
    }

    pub fn sockets(proto: Proto, only: Option<u16>) -> Option<Vec<Row>> {
        let mut out = vec![];
        let want = |p: u32| only.is_none_or(|o| port(p) == o);
        // SAFETY: each table call and row type belong together
        unsafe {
            match proto {
                Proto::Tcp => {
                    let buf = tcp4()?;
                    let four = rows::<MIB_TCPROW_OWNER_PID>(&buf);
                    out.extend(four.iter().filter(|r| want(r.dwLocalPort) && active_tcp_owner(r.dwState)).map(|r| Row { local: v4(r.dwLocalAddr, r.dwLocalPort), remote: Some(v4(r.dwRemoteAddr, r.dwRemotePort)), pid: r.dwOwningPid }));
                    let buf = table(|b, n| GetExtendedTcpTable(b, n, 0, AF_INET6 as u32, TCP_TABLE_OWNER_PID_ALL, 0))?;
                    let t = rows::<MIB_TCP6ROW_OWNER_PID>(&buf);
                    out.extend(t.iter().filter(|r| want(r.dwLocalPort) && active_tcp_owner(r.dwState)).map(|r| Row { local: v6(r.ucLocalAddr, r.dwLocalPort), remote: Some(v6(r.ucRemoteAddr, r.dwRemotePort)), pid: r.dwOwningPid }));
                }
                Proto::Udp => {
                    let buf = table(|b, n| GetExtendedUdpTable(b, n, 0, AF_INET as u32, UDP_TABLE_OWNER_PID, 0))?;
                    let t = rows::<MIB_UDPROW_OWNER_PID>(&buf);
                    out.extend(t.iter().filter(|r| want(r.dwLocalPort)).map(|r| Row { local: v4(r.dwLocalAddr, r.dwLocalPort), remote: None, pid: r.dwOwningPid }));
                    let buf = table(|b, n| GetExtendedUdpTable(b, n, 0, AF_INET6 as u32, UDP_TABLE_OWNER_PID, 0))?;
                    let t = rows::<MIB_UDP6ROW_OWNER_PID>(&buf);
                    out.extend(t.iter().filter(|r| want(r.dwLocalPort)).map(|r| Row { local: v6(r.ucLocalAddr, r.dwLocalPort), remote: None, pid: r.dwOwningPid }));
                }
            }
        }
        Some(out)
    }

    /// Windows can reset existing IPv4 connections from outside the owning process.
    pub fn reset(which: impl Fn(&Row) -> bool) -> ResetReport {
        let Some(buf) = tcp4() else { return ResetReport::default(); };
        let mut report = ResetReport { table_available: true, ..Default::default() };
        // SAFETY: tcp4 returns the IPv4 TCP owner table.
        for r in unsafe { rows::<MIB_TCPROW_OWNER_PID>(&buf) } {
            let row = Row { local: v4(r.dwLocalAddr, r.dwLocalPort), remote: Some(v4(r.dwRemoteAddr, r.dwRemotePort)), pid: r.dwOwningPid };
            if r.dwState == MIB_TCP_STATE_ESTAB as u32 && which(&row) {
                let mut kill = MIB_TCPROW_LH {
                    Anonymous: MIB_TCPROW_LH_0 { dwState: MIB_TCP_STATE_DELETE_TCB as u32 },
                    dwLocalAddr: r.dwLocalAddr, dwLocalPort: r.dwLocalPort,
                    dwRemoteAddr: r.dwRemoteAddr, dwRemotePort: r.dwRemotePort,
                };
                // SAFETY: all fields of the IPv4 connection row are populated above.
                if unsafe { SetTcpEntry(&mut kill) } == 0 {
                    report.closed += 1;
                } else {
                    report.failed += 1;
                }
            }
        }
        report
    }

    pub fn description(path: &str) -> Option<String> {
        let w: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: buffers sized by the API itself; the strings it points to live inside `buf`
        unsafe {
            let n = GetFileVersionInfoSizeW(w.as_ptr(), std::ptr::null_mut());
            if n == 0 {
                return None;
            }
            let mut buf = vec![0u32; (n as usize).div_ceil(4)];
            if GetFileVersionInfoW(w.as_ptr(), 0, n, buf.as_mut_ptr() as *mut _) == 0 {
                return None;
            }
            let query = |q: &str| -> Option<(*const u16, u32)> {
                let q: Vec<u16> = q.encode_utf16().chain([0]).collect();
                let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
                (VerQueryValueW(buf.as_ptr() as *const _, q.as_ptr(), &mut p, &mut len) != 0 && len > 0 && !p.is_null()).then_some((p as *const u16, len))
            };
            let (tr, len) = query("\\VarFileInfo\\Translation")?;
            if len < 4 {
                return None;
            }
            let (p, len) = query(&format!("\\StringFileInfo\\{:04x}{:04x}\\FileDescription", *tr, *tr.add(1)))?;
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len as usize));
            let s = s.trim_matches(['\0', ' ']).to_string();
            (!s.is_empty() && s.chars().count() <= 60).then_some(s)
        }
    }
}

#[cfg(not(windows))]
mod os {
    use super::{Proto, ResetReport, Row};
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

    fn stat(pid: u32) -> Option<Vec<String>> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        Some(s.rsplit_once(')')?.1.split_whitespace().map(String::from).collect())
    }
    pub struct Tracked(u32, u64);
    impl Tracked {
        pub fn path(&self) -> Option<String> {
            path(self.0)
        }

        pub fn started(&self) -> Option<u64> {
            Some(self.1)
        }

        pub fn alive(&self) -> bool {
            started(self.0) == Some(self.1)
        }
    }
    pub fn track(pid: u32) -> Option<Tracked> {
        Some(Tracked(pid, started(pid)?))
    }

    pub fn started(pid: u32) -> Option<u64> {
        stat(pid)?.get(19)?.parse().ok()
    }
    pub fn path(pid: u32) -> Option<String> {
        std::fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.to_string_lossy().into())
    }
    pub fn parents() -> HashMap<u32, u32> {
        let Ok(d) = std::fs::read_dir("/proc") else { return HashMap::new() };
        d.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).filter_map(|p| Some((p, stat(p)?.get(1)?.parse().ok()?))).collect()
    }
    pub fn pids() -> std::collections::HashSet<u32> {
        parents().into_keys().collect()
    }
    pub fn part_of_system(_: &str) -> bool {
        false
    }
    pub fn description(_: &str) -> Option<String> {
        None
    }
    pub fn reset(_: impl Fn(&Row) -> bool) -> ResetReport {
        ResetReport::default()
    }

    fn addr(s: &str) -> Option<SocketAddr> {
        let (a, p) = s.split_once(':')?;
        let port = u16::from_str_radix(p, 16).ok()?;
        let word = |i: usize| u32::from_str_radix(a.get(i * 8..i * 8 + 8)?, 16).ok().map(u32::to_ne_bytes);
        let ip = if a.len() == 8 {
            IpAddr::V4(Ipv4Addr::from(word(0)?))
        } else {
            let mut b = [0u8; 16];
            for i in 0..4 {
                b[i * 4..i * 4 + 4].copy_from_slice(&word(i)?);
            }
            IpAddr::V6(Ipv6Addr::from(b)).to_canonical()
        };
        Some(SocketAddr::new(ip, port))
    }

    pub fn sockets(proto: Proto, only: Option<u16>) -> Option<Vec<Row>> {
        let files = if proto == Proto::Tcp { ["tcp", "tcp6"] } else { ["udp", "udp6"] };
        let mut found: HashMap<String, (SocketAddr, Option<SocketAddr>)> = HashMap::new();
        for f in files {
            for l in std::fs::read_to_string(format!("/proc/net/{f}")).unwrap_or_default().lines().skip(1) {
                let c: Vec<&str> = l.split_whitespace().collect();
                let (Some(local), Some(remote), Some(inode)) = (c.get(1).and_then(|a| addr(a)), c.get(2).and_then(|a| addr(a)), c.get(9)) else { continue };
                if only.is_none_or(|p| p == local.port()) {
                    found.insert(format!("socket:[{inode}]"), (local, (proto == Proto::Tcp).then_some(remote)));
                }
            }
        }
        let mut out = vec![];
        if found.is_empty() {
            return Some(out);
        }
        for pid in parents().into_keys() {
            for fd in std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten() {
                if let Some((local, remote)) = std::fs::read_link(fd.path()).ok().and_then(|l| found.get(l.to_str()?).copied()) {
                    out.push(Row { local, remote, pid });
                }
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcp_socket_ownership_needs_both_endpoints() {
        let local = "198.18.0.1:41000".parse().unwrap();
        let remote = "192.0.2.1:443".parse().unwrap();
        let rows = [
            Row { local, remote: Some("192.0.2.2:443".parse().unwrap()), pid: 5 },
            Row { local, remote: Some("192.0.2.1:80".parse().unwrap()), pid: 6 },
            Row { local: "198.18.0.2:41000".parse().unwrap(), remote: Some(remote), pid: 7 },
            Row { local, remote: Some(remote), pid: 8 },
        ];
        assert_eq!(owner_in(&rows, Proto::Tcp, local, remote).unwrap(), Some(8));
        assert_eq!(owner_in(&rows[..3], Proto::Tcp, local, remote).unwrap(), None);
        let duplicate = Row { pid: 9, ..rows[3] };
        assert!(matches!(owner_in(&[rows[3], duplicate], Proto::Tcp, local, remote), Err(LookupError::Ambiguous)));
    }

    #[test]
    fn shutdown_only_targets_the_original_socket_owner_on_the_capture_adapter() {
        let adapter = "198.18.0.1".parse().unwrap();
        let local = "198.18.0.1:40100".parse().unwrap();
        let remote = "192.0.2.1:443".parse().unwrap();
        let identity = ProcessIdentity { pid: 16, started: 123 };
        let captured = HashMap::from([((local, remote), identity)]);
        let row = Row { local, remote: Some(remote), pid: 16 };
        assert_eq!(captured_identity(&row, adapter, &captured), Some(identity));
        let alternate_rows = [
            Row { pid: 17, ..row },
            Row { local: "192.168.20.1:40100".parse().unwrap(), ..row },
            Row { remote: Some("192.0.2.2:443".parse().unwrap()), ..row },
        ];
        for row in alternate_rows {
            assert_eq!(captured_identity(&row, adapter, &captured), None);
        }
        assert_eq!(captured_identity(&row, adapter, &HashMap::new()), None);
    }

    #[test]
    fn shared_udp_ports_have_unknown_ownership() {
        let local = "198.18.0.1:41000".parse().unwrap();
        let rows = [
            Row { local, remote: None, pid: 5 },
            Row { local: "0.0.0.0:41000".parse().unwrap(), remote: None, pid: 6 },
        ];
        assert!(owner_in(&rows, Proto::Udp, local, "192.0.2.1:53".parse().unwrap()).is_err());
    }

    #[test]
    fn finds_this_process_by_its_sockets() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let c = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        assert_eq!(find(Proto::Tcp, c.local_addr().unwrap(), c.peer_addr().unwrap()).unwrap(), Some(std::process::id()));
        let u = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        let from = SocketAddr::new("198.18.0.1".parse().unwrap(), u.local_addr().unwrap().port());
        assert_eq!(find(Proto::Udp, from, "8.8.8.8:53".parse().unwrap()).unwrap(), Some(std::process::id()));
        let chain = Programs::default().chain(std::process::id());
        assert_eq!(chain[0], std::env::current_exe().unwrap().to_string_lossy());
        assert!(chain.len() > 1, "and what started it: {chain:?}");
    }
}
