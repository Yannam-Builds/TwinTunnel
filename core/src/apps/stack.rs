//! The traffic layer: takes connections off the virtual adapter and carries each one the way its
//! program's rule says. TCP ends in a small TCP/IP stack here and is carried on as a new connection
//! over the chosen network; a connection is only accepted once the far end has accepted ours, so a
//! program sees "refused" and "no answer" as they really are. UDP is passed on datagram by datagram.

use super::decision::{self, Outcome, Source};
use super::direct::{Direct, OwnPort, Way};
use super::owner::{self, Programs, Proto};
use super::packet::{self, Kind, Reassembly};
use super::{guard, AppRule, Image, Table, Verdict, ADAPTER};
use crate::engine::{Engine, HALF_CLOSED, RELAY_BUF};
use crate::link::{Conn, Datagram, Link, LinkState};
use crate::wg::device::QueueDevice;
use anyhow::{bail, Context as _, Result};
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::socket::tcp::{Socket, SocketBuffer, State};
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr, IpListenEndpoint};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::sync::{mpsc, watch, Notify};

const ADDRESS: Ipv4Addr = Ipv4Addr::new(198, 18, 0, 1);
/// More specific than any default route and than the halves other VPN programs use.
const CAUGHT: [&str; 4] = ["0.0.0.0/2", "64.0.0.0/2", "128.0.0.0/2", "192.0.0.0/2"];
const ADDRESS6: &str = "fdfe:7474:7474::1";
/// Connections and UDP senders at once; more are turned away rather than eating memory.
const MAX_TCP: usize = 4096;
const MAX_UDP: usize = 2048;
/// Packets waiting for the stack; past this they're dropped and TCP slows down by itself.
const MAX_QUEUE: usize = 1024;
/// Buffers of one connection on the program's side. That hop is inside this PC, so they're small.
const FROM_APP: usize = 32 << 10;
const TO_APP: usize = 64 << 10;
const DIAL: Duration = Duration::from_secs(10);
const UDP_IDLE: Duration = Duration::from_secs(300);
const DNS_IDLE: Duration = Duration::from_secs(15);

/// A lock that survives a panic elsewhere: one broken connection mustn't stop everyone's traffic.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

type Key = (SocketAddr, SocketAddr);
type QueuedUdp = (SocketAddr, Vec<u8>, tokio::sync::OwnedSemaphorePermit);

enum Entry {
    /// Its far end is being dialled.
    Dialling(Arc<Notify>),
    Open { handle: SocketHandle, owner: Option<owner::ProcessIdentity> },
}

struct Stack {
    iface: Interface,
    sockets: SocketSet<'static>,
    dev: QueueDevice,
    conns: HashMap<Key, Entry>,
    /// Finished sockets saying goodbye before they're removed.
    dying: Vec<(SocketHandle, Key, Instant, tokio::sync::OwnedSemaphorePermit)>,
}

/// What a rule has going on, for the UI.
#[derive(Default)]
pub struct RuleStats {
    pub active: AtomicI64,
    pub down: AtomicU64,
    pub up: AtomicU64,
    pub down_rate: AtomicU64,
    pub up_rate: AtomicU64,
    /// Open connections per network id ("" = the normal connection).
    pub by_network: Mutex<HashMap<String, i64>>,
    pub error: Mutex<Option<String>>,
}

pub(crate) struct Shared {
    engine: Arc<Engine>,
    /// Where packets for programs go in (Windows takes them at once; it's only held for a copy).
    out: tokio::sync::Mutex<tun::DeviceWriter>,
    stack: Mutex<Stack>,
    poke: Notify,
    whole: AtomicBool,
    table: RwLock<Table>,
    folder_epoch: AtomicU64,
    stats: Mutex<HashMap<String, Arc<RuleStats>>>,
    /// Goes up when the rules change; open connections then check they may stay.
    changed: watch::Sender<u64>,
    programs: Programs,
    routing_log: Mutex<decision::Log>,
    missing_paths: Mutex<HashSet<String>>,
    strict_folders: AtomicBool,
    direct: Direct,
    warning: Mutex<Option<String>>,
    me: Option<String>,
    udp: Mutex<HashMap<SocketAddr, mpsc::Sender<QueuedUdp>>>,
    fragment: AtomicU16,
    dead: AtomicBool,
    maintenance: Mutex<()>,
    /// A rule allows no way out but its own networks.
    strict: AtomicBool,
    /// Name lookups and pings under way.
    lookups: tokio::sync::Semaphore,
    pings: tokio::sync::Semaphore,
}

/// Routing by program, running.
pub struct Router {
    shared: Arc<Shared>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Router {
    /// `whole`: programs without a rule are balanced over the networks (whole-PC mode) instead of
    /// going out directly. `only` limits what's caught to these prefixes (for testing).
    pub async fn start(engine: Arc<Engine>, whole: bool, only: Option<Vec<String>>) -> Result<Router> {
        if !crate::elevate::is_admin() {
            bail!("Routing other apps needs administrator rights");
        }
        let rules = engine.settings().apps;
        let tun = tokio::task::spawn_blocking(move || {
            guard::set(0, &rules);
            open()
        }).await??;
        let index = {
            use tun::AbstractDevice;
            tun.tun_index()? as u32
        };
        let (out, packets) = tun::AsyncDevice::new(tun)?.split()?;
        let mut dev = QueueDevice::new(packet::MTU);
        let mut iface = Interface::new(Config::new(HardwareAddress::Ip), &mut dev, smoltcp::time::Instant::now());
        // it answers for every address: that's how it stands in for the whole internet
        iface.set_any_ip(true);
        iface.update_ip_addrs(|a| {
            let _ = a.push(IpCidr::new(IpAddress::v4(198, 18, 0, 2), 32));
            let _ = a.push(IpCidr::new(IpAddress::v6(0xfdfe, 0x7474, 0x7474, 0, 0, 0, 0, 2), 128));
        });
        iface.routes_mut().add_default_ipv4_route(Ipv4Addr::new(198, 18, 0, 2)).ok();
        iface.routes_mut().add_default_ipv6_route("fdfe:7474:7474::2".parse().unwrap()).ok();
        let shared = Arc::new(Shared {
            engine,
            out: tokio::sync::Mutex::new(out),
            stack: Mutex::new(Stack { iface, sockets: SocketSet::new(vec![]), dev, conns: HashMap::new(), dying: vec![] }),
            poke: Notify::new(),
            whole: AtomicBool::new(whole),
            table: Default::default(),
            folder_epoch: Default::default(),
            stats: Default::default(),
            changed: watch::channel(0).0,
            programs: Programs::default(),
            routing_log: Default::default(),
            missing_paths: Default::default(),
            strict_folders: AtomicBool::new(false),
            direct: Direct::new(index),
            warning: Default::default(),
            me: std::env::current_exe().ok().map(|p| super::normal(&p.to_string_lossy())),
            udp: Default::default(),
            fragment: AtomicU16::new(rand::random()),
            dead: AtomicBool::new(false),
            maintenance: Default::default(),
            strict: AtomicBool::new(false),
            lookups: tokio::sync::Semaphore::new(128),
            pings: tokio::sync::Semaphore::new(32),
        });
        let all = only.is_none();
        let mut r = Router { tasks: vec![], shared };
        r.take_rules(&r.shared.engine.settings().apps);
        r.tasks.push(tokio::spawn(read_loop(r.shared.clone(), packets)));
        r.tasks.push(tokio::spawn(poll_loop(r.shared.clone())));
        let prefixes = only.unwrap_or_else(|| CAUGHT.map(String::from).to_vec());
        let setup = tokio::task::spawn_blocking(move || os::set_up(whole, &prefixes)).await;
        if let Err(e) = setup.map_err(anyhow::Error::from).and_then(|r| r) {
            r.stop(false).await;
            return Err(e);
        }
        if all {
            let s = r.shared.clone();
            if tokio::task::spawn_blocking(move || s.check_v6(s.direct.caught().map(|(_, six)| six))).await.is_err() {
                *lock(&r.shared.warning) = Some("TwinTunnel could not verify IPv6 routing.".into());
            }
        }
        r.tasks.push(tokio::spawn(clock(r.shared.clone(), all)));
        r.tasks.push(tokio::spawn(families(r.shared.clone())));
        r.reconnect();
        Ok(r)
    }

    /// Takes the rules as they are now. Connections that may not stay where they are are closed, so
    /// their programs open them again the new way.
    pub fn set_rules(&self, rules: &[AppRule]) {
        self.take_rules(rules);
        self.reconnect();
    }

    fn take_rules(&self, rules: &[AppRule]) {
        let s = &self.shared;
        let strict = rules.iter().any(|r| r.enabled && !r.fallback);
        if strict {
            s.strict.store(true, Ordering::SeqCst);
        }
        let next = Table::new(rules);
        s.strict_folders.store(rules.iter().any(|r| r.enabled && r.folder && !r.fallback), Ordering::Relaxed);
        {
            let mut current = s.table.write().unwrap_or_else(|e| e.into_inner());
            if !current.same_folders(&next) {
                s.folder_epoch.fetch_add(1, Ordering::Relaxed);
            }
            *current = next;
        }
        s.changed.send_modify(|v| *v += 1);
        guard::set(s.direct.adapter().unwrap_or(0), rules);
        s.strict.store(strict, Ordering::SeqCst);
        lock(&s.stats).retain(|id, _| rules.iter().any(|r| r.id == *id));
    }

    /// What was open before the adapter was there never passes through it: closed, so it's opened
    /// again.
    fn reconnect(&self) {
        let s = self.shared.clone();
        tokio::task::spawn_blocking(move || {
            if s.dead.load(Ordering::Relaxed) {
                return;
            }
            let mine = |path: &str| {
                let image = s.image(path).0;
                matches!(s.verdict(Some(&image), false), Verdict::Rule { .. })
            };
            let n = owner::reconnect(ADDRESS.into(), mine);
            if n > 0 {
                tracing::info!("closed {n} connections opened before their rule");
            }
        });
    }

    /// Something the user should know though routing works.
    pub fn warning(&self) -> Option<String> {
        let route = lock(&self.shared.warning).clone();
        let guard = guard::warning();
        let folder = self.shared.strict_folders.load(Ordering::Relaxed).then(|| {
            "Folder rules detect executables on a best-effort basis. Select an executable directly for strict blocking before it starts.".to_owned()
        });
        let warnings: Vec<String> = [route, guard, folder].into_iter().flatten().collect();
        (!warnings.is_empty()).then(|| warnings.join(" "))
    }

    pub async fn set_whole(&self, on: bool) {
        if self.shared.whole.swap(on, Ordering::Relaxed) != on {
            self.shared.changed.send_modify(|v| *v += 1);
            let _ = tokio::task::spawn_blocking(move || os::set_dns(on)).await;
        }
    }

    pub fn whole(&self) -> bool {
        self.shared.whole.load(Ordering::Relaxed)
    }

    /// False once the adapter is gone (removed, or its driver failed): start a new one.
    pub fn alive(&self) -> bool {
        !self.shared.dead.load(Ordering::Relaxed) && !self.tasks.iter().any(|t| t.is_finished())
    }

    pub fn stats(&self, rule: &str) -> Option<Arc<RuleStats>> {
        lock(&self.shared.stats).get(rule).cloned()
    }

    pub fn rule_path_missing(&self, path: &str) -> bool {
        lock(&self.shared.missing_paths).contains(&super::normal(path))
    }

    /// Connections and UDP senders open now, and packets waiting (for the diagnostics log).
    pub fn load(&self) -> (usize, usize, usize) {
        let st = lock(&self.shared.stack);
        (st.conns.len(), lock(&self.shared.udp).len(), st.dev.rx.len() + st.dev.tx.len())
    }

    /// Stops routing. `for_good`: programs go back to their normal connection at once. Otherwise
    /// it's about to start again, and programs that may only use their networks wait for that.
    pub async fn stop(mut self, for_good: bool) {
        let s = &self.shared;
        let captured: HashMap<Key, owner::ProcessIdentity> = {
            let stack = lock(&s.stack);
            let captured = if for_good && cfg!(windows) {
                stack.conns.iter().filter_map(|(key, entry)| match entry {
                    Entry::Open { owner: Some(owner), .. } if key.0.ip() == IpAddr::V4(ADDRESS) => Some((*key, *owner)),
                    _ => None,
                }).collect()
            } else {
                HashMap::new()
            };
            s.dead.store(true, Ordering::Release);
            captured
        };
        s.changed.send_modify(|v| *v += 1);
        s.poke.notify_one();

        let teardown = s.clone();
        let removed = tokio::task::spawn_blocking(move || {
            let _maintenance = lock(&teardown.maintenance);
            let whole = teardown.whole.load(Ordering::Acquire);
            let mut failures = os::tear_down(whole);
            let mut remaining = teardown.direct.caught();
            if cfg!(windows) && remaining.is_some_and(|routes| routes != (0, false)) {
                failures += os::tear_down(whole);
                remaining = teardown.direct.caught();
            }
            (failures, remaining)
        }).await.ok();
        let confirmed = removed.is_some_and(|(_, remaining)| remaining == Some((0, false)));
        let mut captured = Some(captured);
        if for_good && (!cfg!(windows) || confirmed) {
            s.release_routes(captured.take().unwrap()).await;
        }

        let mut tasks = std::mem::take(&mut self.tasks).into_iter();
        // The reader must release any packets the driver was waiting on before the adapter closes.
        let _ = tokio::time::timeout(Duration::from_secs(1), async { s.out.lock().await.shutdown().await }).await;
        if let Some(mut reader) = tasks.next() {
            if tokio::time::timeout(Duration::from_secs(if cfg!(windows) { 2 } else { 0 }), &mut reader).await.is_err() {
                reader.abort();
                let _ = reader.await;
            }
        }
        for t in tasks {
            t.abort();
            let _ = t.await;
        }
        lock(&s.udp).clear();
        #[cfg(windows)]
        {
            let remaining = s.direct.caught().or(removed.and_then(|(_, remaining)| remaining));
            tracing::info!(target: "ttcore::apps::routing", cleanup_failures = ?removed.map(|(failed, _)| failed),
                ipv4_routes_remaining = ?remaining.map(|r| r.0), ipv6_route_remaining = ?remaining.map(|r| r.1),
                "Capture routes checked after shutdown"
            );
            if remaining != Some((0, false)) {
                tracing::warn!(target: "ttcore::apps::routing", "Could not confirm removal of the capture routes");
            }
            if for_good && let Some(mut captured) = captured {
                if remaining != Some((0, false)) { captured.clear(); }
                s.release_routes(captured).await;
            }
        }
        // Let open connections release the adapter. Socket resets above are deliberately not delayed by this wait.
        for _ in 0..120 {
            if Arc::strong_count(&self.shared) == 1 { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

    }
}

impl Drop for Router {
    fn drop(&mut self) {
        self.shared.dead.store(true, Ordering::Relaxed);
        self.shared.changed.send_modify(|v| *v += 1);
        self.tasks.iter().for_each(|t| t.abort());
    }
}

fn open() -> Result<tun::Device> {
    let mut c = tun::Configuration::default();
    c.tun_name(ADAPTER).address(ADDRESS).netmask(Ipv4Addr::new(255, 255, 255, 252)).mtu(packet::MTU as u16).up();
    #[cfg(windows)]
    {
        let dll = std::env::current_exe()?.with_file_name("wintun.dll");
        if !dll.exists() {
            bail!("wintun.dll is missing next to the app ({})", dll.display());
        }
        c.ring_capacity(8 << 20);
        c.platform_config(|p| p.wintun_file(dll.into_os_string()));
    }
    tun::create(&c).context("could not make the virtual adapter")
}

// ---- which way ----

/// What a flow's traffic leaves through.
#[derive(Clone)]
enum Carrier {
    Direct,
    Link(Arc<Link>),
}

enum Upstream {
    Direct(tokio::net::TcpStream, #[allow(dead_code)] OwnPort),
    Link(Conn),
}

enum Failed {
    /// The far end (or a rule) says no: the program hears it right away.
    Refused,
    /// Nothing answered.
    Silent,
}

fn is_refusal(e: &anyhow::Error) -> bool {
    e.downcast_ref::<io::Error>().is_some_and(|e| e.kind() == io::ErrorKind::ConnectionRefused) || e.to_string().contains("refused")
}

/// Whose a connection is.
enum Owner {
    Program { pid: u32, image: Option<Image>, epoch: u64, process: Option<owner::Tracked>, ancestors: Vec<String> },
    Unknown { pid: Option<u32>, reason: &'static str },
}

impl Owner {
    fn image(&self) -> Option<&Image> {
        match self {
            Self::Program { image, .. } => image.as_ref(),
            Self::Unknown { .. } => None,
        }
    }

    fn folder_policy_current(&self, epoch: u64) -> bool {
        !matches!(self, Self::Program { epoch: was, .. } if *was != epoch)
    }

    fn named(&self) -> bool {
        matches!(self, Self::Program { .. })
    }

    fn identity(&self) -> Option<owner::ProcessIdentity> {
        let Self::Program { pid, process: Some(process), .. } = self else { return None; };
        Some(owner::ProcessIdentity { pid: *pid, started: process.started()? })
    }

    fn alive(&self) -> bool {
        match self {
            Self::Program { process: Some(p), .. } => p.alive(),
            _ => true,
        }
    }

    fn source(&self, proto: Proto, whole: bool, v: &Verdict, table: &Table) -> Source {
        let (pid, owner, ignored_parent) = match self {
            Self::Program { pid, ancestors, .. } => (
                Some(*pid), "process",
                table.ignored_parent(ancestors).map(|r| r.id.as_str()),
            ),
            Self::Unknown { pid, reason } => (*pid, *reason, None),
        };
        let (rule, scope) = match v {
            Verdict::Rule { id, folder, .. } => (Some(id.as_str()), if *folder { "folder" } else { "executable" }),
            _ => (None, ""),
        };
        Source {
            proto, pid, owner, whole,
            process: self.image().map(|i| decision::basename(&i.path)).unwrap_or_default(),
            scope,
            rule: decision::id(rule),
            ignored_parent: decision::id(ignored_parent),
        }
    }
}

fn unreadable(pid: u32, path: Option<&str>, alive: bool) -> bool {
    pid > 4 && (path.is_none() || !alive)
}

/// Counts one flow on its network and its rule for as long as it lives.
struct Counted {
    link: Option<Arc<Link>>,
    rule: Option<Arc<RuleStats>>,
    moved: Arc<AtomicU64>,
}

impl Counted {
    fn new(carrier: &Carrier, rule: Option<Arc<RuleStats>>) -> Counted {
        let link = match carrier {
            Carrier::Link(l) => Some(l.clone()),
            Carrier::Direct => None,
        };
        if let Some(l) = &link {
            l.active.fetch_add(1, Ordering::Relaxed);
            l.total.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(r) = &rule {
            r.active.fetch_add(1, Ordering::Relaxed);
            *lock(&r.by_network).entry(link.as_ref().map(|l| l.id()).unwrap_or_default()).or_default() += 1;
            *lock(&r.error) = None;
        }
        Counted { link, rule, moved: Default::default() }
    }

    fn note(&self, up: bool, n: usize) {
        self.moved.fetch_add(n as u64, Ordering::Relaxed);
        if let Some(l) = &self.link {
            if up { &l.tx } else { &l.rx }.fetch_add(n as u64, Ordering::Relaxed);
        }
        if let Some(r) = &self.rule {
            if up { &r.up } else { &r.down }.fetch_add(n as u64, Ordering::Relaxed);
        }
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        if let Some(l) = &self.link {
            l.active.fetch_sub(1, Ordering::Relaxed);
        }
        if let Some(r) = &self.rule {
            r.active.fetch_sub(1, Ordering::Relaxed);
            let mut m = lock(&r.by_network);
            let id = self.link.as_ref().map(|l| l.id()).unwrap_or_default();
            if let Some(n) = m.get_mut(&id) {
                *n -= 1;
                if *n <= 0 {
                    m.remove(&id);
                }
            }
        }
    }
}

impl Verdict {
    /// Whether the rule names this network itself.
    fn names(&self, l: &Link) -> bool {
        matches!(self, Verdict::Rule { networks, .. } if networks.contains(&l.id()))
    }
}

async fn wait_for_route_change(changed: &mut watch::Receiver<u64>, route_changed: impl Fn() -> bool) {
    while changed.changed().await.is_ok() {
        if route_changed() {
            return;
        }
    }
}

impl Shared {
    async fn release_routes(self: &Arc<Self>, captured: HashMap<Key, owner::ProcessIdentity>) {
        let s = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let released = guard::release();
            tracing::info!(target: "ttcore::apps::routing", firewall_session_closed = ?released, "Released per-app firewall protection");
            if !captured.is_empty() && released != Some(false) {
                let selected = |path: &str| {
                    let image = s.image(path).0;
                    matches!(s.verdict(Some(&image), false), Verdict::Rule { .. })
                };
                let result = owner::reconnect_captured(ADDRESS.into(), &captured, selected);
                tracing::info!(target: "ttcore::apps::routing", tracked = captured.len(), closed = result.closed,
                    failed = result.failed, table_available = result.table_available,
                    "Formerly captured TCP sockets checked for reconnect"
                );
            }
        }).await;
    }

    fn check_v6(&self, caught: Option<bool>) {
        let has = self.direct.has_v6();
        let verified = if caught == Some(has) {
            true
        } else {
            let result = os::catch_v6(has);
            self.direct.caught().is_some_and(|(_, six)| six == has) || !has && result.is_ok()
        };
        *lock(&self.warning) = (!verified).then(|| if has {
            "IPv6 routing is unavailable. Some IPv6 traffic may bypass TwinTunnel.".into()
        } else {
            "TwinTunnel could not clear its IPv6 route.".into()
        });
    }

    fn image(&self, path: &str) -> (Image, u64) {
        let table = self.table.read().unwrap_or_else(|e| e.into_inner());
        (table.image(path), self.folder_epoch.load(Ordering::Relaxed))
    }

    fn verdict(&self, image: Option<&Image>, whole: bool) -> Verdict {
        let image = image.filter(|i| Some(super::normal(&i.path)) != self.me);
        self.table.read().unwrap_or_else(|e| e.into_inner()).verdict(image, whole)
    }

    fn source(&self, proto: Proto, owner: &Owner, whole: bool, verdict: &Verdict) -> Source {
        owner.source(proto, whole, verdict, &self.table.read().unwrap_or_else(|e| e.into_inner()))
    }

    fn log_route(&self, source: &Source, outcome: &Outcome) {
        lock(&self.routing_log).record(source, outcome);
    }

    fn route_matches(&self, owner: &Owner, was: &Verdict, whole: bool) -> bool {
        let now_whole = self.whole.load(Ordering::Relaxed);
        owner.folder_policy_current(self.folder_epoch.load(Ordering::Relaxed))
            && self.verdict(owner.image(), now_whole) == *was
            && (now_whole == whole || !matches!(was, Verdict::Rule { fallback: true, .. }))
    }

    async fn route_changed(&self, changed: &mut watch::Receiver<u64>, owner: &Owner, was: &Verdict, whole: bool) {
        wait_for_route_change(changed, || {
            self.dead.load(Ordering::Relaxed) || !owner.named() && self.strict.load(Ordering::Relaxed)
                || !self.route_matches(owner, was, whole)
        }).await;
    }

    fn rule_stats(&self, v: &Verdict) -> Option<Arc<RuleStats>> {
        let Verdict::Rule { id, .. } = v else { return None };
        Some(lock(&self.stats).entry(id.clone()).or_default().clone())
    }

    /// The program behind a packet. The OS lists a socket the moment it's used, but one lookup can
    /// fall just before that, so it's asked again a few times.
    async fn owner(self: &Arc<Self>, proto: Proto, from: SocketAddr, to: SocketAddr) -> Owner {
        let mut last = Owner::Unknown { pid: None, reason: "socket_table_unavailable" };
        for wait in [0, 3, 15, 40, 100] {
            if wait > 0 {
                tokio::time::sleep(Duration::from_millis(wait)).await;
            }
            let s = self.clone();
            let found = tokio::task::spawn_blocking(move || match owner::find(proto, from, to) {
                Ok(Some(pid)) => {
                    let process = owner::track(pid);
                    let path = process.as_ref().and_then(owner::Tracked::path);
                    if unreadable(pid, path.as_deref(), process.as_ref().is_some_and(owner::Tracked::alive)) {
                        return Owner::Unknown { pid: Some(pid), reason: "process_identity_unavailable" };
                    }
                    // Process ancestry remains useful for explaining former inherited matches.
                    // The executable used by routing comes only from the current process handle.
                    let ancestors = if decision::enabled() && s.table.read().unwrap_or_else(|e| e.into_inner()).has_legacy_parent_rules() {
                        s.programs.chain(pid).into_iter().skip(1).collect()
                    } else {
                        vec![]
                    };
                    let (image, epoch) = match path {
                        Some(path) => {
                            let (image, epoch) = s.image(&path);
                            if image.resolved.is_some() && s.strict_folders.load(Ordering::Relaxed) {
                                guard::observe(std::iter::once(image.clone()));
                            }
                            (Some(image), epoch)
                        }
                        None => (None, s.folder_epoch.load(Ordering::Relaxed)),
                    };
                    Owner::Program { pid, image, epoch, process, ancestors }
                }
                Ok(None) => Owner::Unknown { pid: None, reason: "no_socket_owner" },
                Err(owner::LookupError::Ambiguous) => Owner::Unknown { pid: None, reason: "ambiguous_socket_owner" },
                Err(owner::LookupError::NoSocketTable) => Owner::Unknown { pid: None, reason: "socket_table_unavailable" },
            })
            .await
            .unwrap_or(Owner::Unknown { pid: None, reason: "owner_lookup_failed" });
            match found {
                Owner::Program { .. } => return found,
                other => last = other,
            }
        }
        last
    }

    /// Whether a rule's network may be used now. A network without a VPN counts when it was picked
    /// by name for this program: the rule is that permission.
    fn allowed(&self, l: &Arc<Link>, v: &Verdict) -> bool {
        match v {
            _ if v.names(l) => l.enabled() && !l.capped() && self.engine.link(&l.id()).is_some_and(|x| Arc::ptr_eq(&x, l)),
            _ => self.engine.is_eligible(l),
        }
    }

    fn pick(&self, v: &Verdict, skip: &[String]) -> Option<Arc<Link>> {
        match v {
            Verdict::Rule { networks, .. } => {
                let pool = self.engine.links().into_iter().filter(|l| networks.contains(&l.id()) && !skip.contains(&l.id()) && self.allowed(l, v)).collect();
                self.engine.pick_from(pool)
            }
            _ => self.engine.pick(skip),
        }
    }

    /// Why none of a rule's networks can be used, in words for the UI.
    fn why_not(&self, networks: &[String]) -> String {
        let links: Vec<Arc<Link>> = self.engine.links().into_iter().filter(|l| networks.contains(&l.id())).collect();
        match &links[..] {
            [] => "Its networks were removed. Pick another.".into(),
            [l] => {
                let why = if l.capped() {
                    "reached its data limit"
                } else if !l.enabled() {
                    "is paused"
                } else {
                    match l.state() {
                        LinkState::NoAdapter => "isn't connected",
                        LinkState::Connecting => "is still connecting",
                        LinkState::Up | LinkState::NoInternet => "didn't answer",
                        _ => "isn't working right now",
                    }
                };
                format!("Blocked: {} {why}.", l.name())
            }
            _ => "Blocked: none of its networks can carry traffic right now.".into(),
        }
    }

    /// After the rules changed: may a flow opened under `was` stay on `carrier`?
    fn may_stay(&self, was: &Verdict, now: &Verdict, carrier: &Carrier) -> bool {
        match carrier {
            Carrier::Link(l) => match now {
                // a different rule counts it as its own only once it's opened again
                Verdict::Rule { id, networks, fallback, .. } => matches!(was, Verdict::Rule { id: old, .. } if old == id) && (networks.contains(&l.id()) || (was == now && *fallback && self.whole.load(Ordering::Relaxed))) && self.allowed(l, now),
                Verdict::Auto => *was == Verdict::Auto && self.engine.is_eligible(l),
                Verdict::Direct => false,
            },
            Carrier::Direct => *now == Verdict::Direct || (was == now && !self.whole.load(Ordering::Relaxed)),
        }
    }

    async fn dial_direct(&self, to: SocketAddr) -> Result<(Carrier, Upstream), Failed> {
        match tokio::time::timeout(Duration::from_secs(20), self.direct.tcp(to)).await {
            Ok(Ok((c, port))) => Ok((Carrier::Direct, Upstream::Direct(c, port))),
            Ok(Err(e)) if e.kind() == io::ErrorKind::TimedOut => Err(Failed::Silent),
            Ok(Err(_)) => Err(Failed::Refused),
            Err(_) => Err(Failed::Silent),
        }
    }

    async fn dial_unruled(&self, whole: bool, fallback: bool, to: SocketAddr) -> (Result<(Carrier, Upstream), Failed>, Outcome) {
        if !whole {
            let r = self.dial_direct(to).await;
            let outcome = match (&r, fallback) {
                (Ok(_), true) => Outcome::direct("selected_links_unavailable_fallback_direct"),
                (Ok(_), false) => Outcome::direct("no_matching_rule"),
                (Err(_), true) => Outcome::failed("fallback_direct_dial_failed", None),
                (Err(_), false) => Outcome::failed("direct_dial_failed", None),
            };
            return (r, outcome);
        }

        // Like a connection through the proxy, rules for that very address included.
        match self.engine.dial_routed(&crate::socks::Door::Main, &to.ip().to_string(), to.port(), false).await {
            Ok((link, conn)) => {
                let reason = if fallback { "selected_links_unavailable_fallback_whole_pc" } else { "whole_pc" };
                let outcome = Outcome::link(reason, &link.id(), matches!(conn, Conn::Tunnel(..)));
                (Ok((Carrier::Link(link), Upstream::Link(conn))), outcome)
            }
            Err(e) => {
                let failed = if e.to_string().contains("timed out") { Failed::Silent } else { Failed::Refused };
                let reason = if fallback { "fallback_whole_pc_dial_failed" } else { "whole_pc_dial_failed" };
                (Err(failed), Outcome::failed(reason, None))
            }
        }
    }

    async fn dial(&self, v: &Verdict, whole: bool, to: SocketAddr) -> (Result<(Carrier, Upstream), Failed>, Outcome) {
        let Verdict::Rule { networks, fallback, folder, .. } = v else {
            return self.dial_unruled(whole, false, to).await;
        };
        let (mut tried, mut failed) = (vec![], None);
        while let Some(l) = self.pick(v, &tried) {
            tried.push(l.id());
            match tokio::time::timeout(DIAL, l.dial_as(&to.ip().to_string(), to.port(), v.names(&l))).await {
                Ok(Ok(c)) => {
                    let reason = if *folder { "selected_folder" } else { "selected_executable" };
                    let outcome = Outcome::link(reason, &l.id(), matches!(c, Conn::Tunnel(..)));
                    return (Ok((Carrier::Link(l), Upstream::Link(c))), outcome);
                }
                // The far end answered: another network won't change that.
                Ok(Err(e)) if is_refusal(&e) => {
                    return (Err(Failed::Refused), Outcome::failed("connection_refused", Some(&l.id())));
                }
                Ok(Err(_)) => failed = Some(Failed::Refused),
                Err(_) => failed = Some(Failed::Silent),
            }
            l.failures.fetch_add(1, Ordering::Relaxed);
            if tried.len() >= 4 {
                break;
            }
        }
        if *fallback {
            return self.dial_unruled(whole, true, to).await;
        }
        match failed {
            Some(failed) => (Err(failed), Outcome::failed("selected_link_dial_failed", tried.last().map(String::as_str))),
            None => {
                self.blocked(v, networks);
                (Err(Failed::Refused), Outcome::blocked("selected_links_unavailable"))
            }
        }
    }

    fn blocked(&self, v: &Verdict, networks: &[String]) {
        if let Some(s) = self.rule_stats(v) {
            *lock(&s.error) = Some(self.why_not(networks));
        }
    }

    async fn send(&self, p: &[u8]) {
        for wait in [0, 1, 3, 10] {
            if wait > 0 {
                tokio::time::sleep(Duration::from_millis(wait)).await; // its buffer was full
            }
            if matches!(self.out.lock().await.write(p).await, Ok(n) if n > 0) {
                return;
            }
        }
    }

    // ---- the TCP side ----

    /// Lets the stack answer a held connection request, with a socket waiting for it (`Some`) or
    /// without one, which is a refusal.
    fn answer(self: &Arc<Self>, key: Key, syn: Vec<u8>, room: Option<tokio::sync::OwnedSemaphorePermit>, owner: Option<owner::ProcessIdentity>) -> Option<AppStream> {
        let socket = room.as_ref().map(|_| {
            let mut s = Socket::new(SocketBuffer::new(vec![0; FROM_APP]), SocketBuffer::new(vec![0; TO_APP]));
            s.set_nagle_enabled(false);
            s.set_ack_delay(None);
            let _ = s.listen(IpListenEndpoint { addr: Some(key.1.ip().into()), port: key.1.port() });
            s
        });
        let mut st = lock(&self.stack);
        if self.dead.load(Ordering::Acquire) || !matches!(st.conns.get(&key), Some(Entry::Dialling(_))) {
            return None;
        }
        let Stack { iface, sockets, dev, conns, .. } = &mut *st;
        // A connection its program gave up on half way is "listening" again in this stack's eyes, and
        // would take a request for the same address that isn't its own. So what's waiting is
        // handled first, and such leftovers ended, before this request goes in with its socket.
        iface.poll(smoltcp::time::Instant::now(), dev, sockets);
        for e in conns.values() {
            if let Entry::Open { handle: h, .. } = e {
                let s = sockets.get_mut::<Socket>(*h);
                if s.state() == State::Listen {
                    s.abort();
                }
            }
        }
        let handle = socket.map(|s| sockets.add(s));
        dev.rx.push_back(syn);
        iface.poll(smoltcp::time::Instant::now(), dev, sockets);
        conns.remove(&key);
        let stream = handle.and_then(|h| {
            if sockets.get::<Socket>(h).state() != State::SynReceived {
                sockets.remove(h);
                return None;
            }
            conns.insert(key, Entry::Open { handle: h, owner });
            Some(AppStream { shared: self.clone(), handle: h, key, room, finished: false, reset: Default::default() })
        });
        drop(st);
        self.poke.notify_one();
        stream
    }

    fn forget(&self, key: &Key) {
        let mut st = lock(&self.stack);
        if let Some(Entry::Dialling(_)) = st.conns.get(key) {
            st.conns.remove(key);
        }
    }
}

/// The program's end of a connection.
struct AppStream {
    shared: Arc<Shared>,
    handle: SocketHandle,
    key: Key,
    room: Option<tokio::sync::OwnedSemaphorePermit>,
    /// We've said we're done sending.
    finished: bool,
    /// End with a reset rather than a goodbye, because the far end did.
    reset: Arc<AtomicBool>,
}

fn gone(s: &Socket) -> bool {
    // "listening" again is what a connection reset before it was complete turns into
    matches!(s.state(), State::Closed | State::Listen)
}

impl AsyncRead for AppStream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let mut st = lock(&self.shared.stack);
        let s = st.sockets.get_mut::<Socket>(self.handle);
        if s.can_recv() {
            let urgent = s.recv_queue() * 2 >= s.recv_capacity();
            let n = s.recv_slice(buf.initialize_unfilled()).map_err(|_| io::Error::from(io::ErrorKind::ConnectionReset))?;
            buf.advance(n);
            drop(st);
            if urgent {
                self.shared.poke.notify_one();
            }
            return Poll::Ready(Ok(()));
        }
        if gone(s) && !self.finished {
            return Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()));
        }
        if !s.may_recv() && s.state() != State::SynReceived {
            return Poll::Ready(Ok(()));
        }
        s.register_recv_waker(cx.waker());
        Poll::Pending
    }
}

impl AsyncWrite for AppStream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        let mut st = lock(&self.shared.stack);
        let s = st.sockets.get_mut::<Socket>(self.handle);
        if s.can_send() {
            let n = s.send_slice(data).map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
            drop(st);
            self.shared.poke.notify_one();
            return Poll::Ready(Ok(n));
        }
        if gone(s) || (!s.may_send() && s.state() != State::SynReceived) {
            return Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()));
        }
        s.register_send_waker(cx.waker());
        Poll::Pending
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.finished = true;
        lock(&self.shared.stack).sockets.get_mut::<Socket>(self.handle).close();
        self.shared.poke.notify_one();
        Poll::Ready(Ok(()))
    }
}

impl Drop for AppStream {
    fn drop(&mut self) {
        {
            let mut st = lock(&self.shared.stack);
            let s = st.sockets.get_mut::<Socket>(self.handle);
            if self.reset.load(Ordering::Relaxed) || s.state() == State::Listen { s.abort() } else { s.close() }
            st.dying.push((self.handle, self.key, Instant::now(), self.room.take().unwrap()));
        }
        self.shared.poke.notify_one();
    }
}

/// Runs the TCP/IP stack and sends what it has to say.
async fn poll_loop(s: Arc<Shared>) {
    let mut out: VecDeque<Vec<u8>> = VecDeque::new();
    loop {
        let wait = {
            let mut st = lock(&s.stack);
            let Stack { iface, sockets, dev, conns, dying } = &mut *st;
            for b in out.drain(..) {
                dev.give(b);
            }
            dev.recycle();
            let now = smoltcp::time::Instant::now();
            iface.poll(now, dev, sockets);
            std::mem::swap(&mut out, &mut dev.tx);
            dying.retain(|(h, key, since, _)| {
                let x = sockets.get_mut::<Socket>(*h);
                if !matches!(x.state(), State::Closed | State::TimeWait) && since.elapsed() < Duration::from_secs(30) {
                    return true;
                }
                sockets.remove(*h);
                if matches!(conns.get(key), Some(Entry::Open { handle: o, .. }) if o == h) {
                    conns.remove(key);
                }
                false
            });
            iface.poll_delay(now, sockets).map(|d| Duration::from_micros(d.total_micros()))
        };
        if !out.is_empty() {
            for p in &out {
                s.send(p).await;
            }
            tokio::task::yield_now().await;
            continue;
        }
        let _ = tokio::time::timeout(wait.unwrap_or(Duration::from_secs(1)).min(Duration::from_secs(1)), s.poke.notified()).await;
    }
}

async fn read_loop(s: Arc<Shared>, mut packets: tun::DeviceReader) {
    let mut buf = vec![0u8; 65536];
    let mut parts = Reassembly::default();
    let mut errors = 0;
    for count in 1u64.. {
        if count % 256 == 0 {
            tokio::task::yield_now().await; // there may always be another packet
        }
        let got = packets.read(&mut buf).await;
        if s.dead.load(Ordering::Relaxed) {
            return;
        }
        let n = match got.and_then(|n| if n == 0 { Err(io::ErrorKind::UnexpectedEof.into()) } else { Ok(n) }) {
            Ok(n) => n,
            Err(e) => {
                errors += 1;
                if errors > 20 {
                    tracing::error!("the virtual adapter stopped: {e}");
                    s.dead.store(true, Ordering::Relaxed);
                    s.changed.send_modify(|v| *v += 1);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        errors = 0;
        let Some((len, kind)) = packet::read(&buf[..n]) else { continue };
        if kind == Kind::Fragment {
            if let Some(whole) = parts.add(&buf[..len])
                && let Some((len, kind @ Kind::Udp { .. })) = packet::read(&whole)
            {
                take(&s, &whole[..len], kind);
            }
            continue;
        }
        take(&s, &buf[..len], kind);
    }
}

/// One packet from a program.
fn take(s: &Arc<Shared>, p: &[u8], kind: Kind) {
    match kind {
        Kind::Syn { from, to } => {
            let key = (from, to);
            let mut st = lock(&s.stack);
            match st.conns.get(&key) {
                Some(Entry::Dialling(_)) => return, // asking again; we're on it
                Some(Entry::Open { handle: h, .. }) => {
                    let h = *h;
                    let Stack { sockets, dying, conns, dev, .. } = &mut *st;
                    let over = matches!(sockets.get::<Socket>(h).state(), State::TimeWait | State::Closed | State::Listen);
                    if !(over && dying.iter().any(|d| d.0 == h)) {
                        if dev.rx.len() < MAX_QUEUE {
                            dev.rx.push_back(p.to_vec());
                        }
                        s.poke.notify_one();
                        return;
                    }
                    sockets.remove(h);
                    dying.retain(|d| d.0 != h);
                    conns.remove(&key);
                }
                None => {}
            }
            if st.conns.len() >= MAX_TCP {
                return;
            }
            let cancel = Arc::new(Notify::new());
            st.conns.insert(key, Entry::Dialling(cancel.clone()));
            drop(st);
            tokio::spawn(tcp_flow(s.clone(), key, p.to_vec(), cancel));
        }
        Kind::Tcp { from, to, reset } => {
            let mut st = lock(&s.stack);
            if reset && let Some(Entry::Dialling(c)) = st.conns.get(&(from, to)) {
                c.notify_one(); // it gave up waiting
                return;
            }
            if st.dev.rx.len() < MAX_QUEUE {
                let mut b = st.dev.free.pop().unwrap_or_default();
                b.clear();
                b.extend_from_slice(p);
                st.dev.rx.push_back(b);
            }
            drop(st);
            s.poke.notify_one();
        }
        Kind::Udp { from, to, at } => {
            if s.direct.own.has(true, from) {
                return;
            }
            let Some(room) = crate::wg::buffer_room(p.len() - at + 64) else { return };
            let mut flows = lock(&s.udp);
            let mut item = (to, p[at..].to_vec(), room);
            if let Some(tx) = flows.get(&from) {
                match tx.try_send(item) {
                    Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => return,
                    Err(mpsc::error::TrySendError::Closed(i)) => item = i,
                }
            }
            if flows.len() >= MAX_UDP && !flows.contains_key(&from) {
                return;
            }
            let (tx, mut rx) = mpsc::channel(256);
            let _ = tx.try_send(item);
            flows.insert(from, tx.clone());
            drop(flows);
            let s = s.clone();
            tokio::spawn(async move {
                // a datagram left over belongs to the port's next owner: look at it afresh
                let mut left = None;
                loop {
                    left = udp_flow(&s, from, to, &mut rx, left).await;
                    if left.is_none() {
                        break;
                    }
                }
                let mut f = lock(&s.udp);
                if f.get(&from).is_some_and(|x| x.same_channel(&tx)) {
                    f.remove(&from);
                }
            });
        }
        Kind::Ping { to, at, .. } => {
            if !s.whole.load(Ordering::Relaxed) {
                if s.pings.available_permits() == 0 {
                    return;
                }
                let (s, p) = (s.clone(), p.to_vec());
                tokio::spawn(async move {
                    let Ok(_room) = s.pings.try_acquire() else { return };
                    let IpAddr::V4(to) = to else { return };
                    let Some(way) = s.direct.way(to.into()) else { return };
                    // the address this PC has there
                    let Ok((u, _port)) = s.direct.udp(&way, false) else { return };
                    if u.connect((to, 9)).await.is_err() {
                        return;
                    }
                    let Ok(SocketAddr::V4(me)) = u.local_addr() else { return };
                    let body = p[at + 8..].to_vec();
                    if tokio::task::spawn_blocking(move || os::ping(*me.ip(), to, &body)).await.unwrap_or(false) {
                        s.send(&packet::pong(&p, at)).await;
                    }
                });
            }
        }
        Kind::Fragment | Kind::Other => {}
    }
}

async fn tcp_flow(s: Arc<Shared>, key: Key, syn: Vec<u8>, cancel: Arc<Notify>) {
    let (from, to) = key;
    let mut changed = s.changed.subscribe();
    // one of our own connections in here means its network just went away: it must not go round
    if s.direct.own.has(false, from) {
        s.answer(key, syn, None, None);
        return;
    }
    let mut owner = s.owner(Proto::Tcp, from, to).await;
    let Some(room) = crate::wg::buffer_room(FROM_APP + TO_APP + 2 * RELAY_BUF) else {
        let whole = s.whole.load(Ordering::Relaxed);
        let verdict = s.verdict(owner.image(), whole);
        let source = s.source(Proto::Tcp, &owner, whole, &verdict);
        s.log_route(&source, &Outcome::failed("flow_capacity", None));
        s.answer(key, syn, None, None);
        return;
    };
    let (was, dialled, source, outcome) = loop {
        changed.borrow_and_update();
        if !owner.folder_policy_current(s.folder_epoch.load(Ordering::Relaxed)) {
            owner = s.owner(Proto::Tcp, from, to).await;
        }
        if s.dead.load(Ordering::Relaxed) || !owner.alive() {
            s.forget(&key);
            return;
        }
        let whole = s.whole.load(Ordering::Relaxed);
        let v = s.verdict(owner.image(), whole);
        let source = s.source(Proto::Tcp, &owner, whole, &v);
        if !owner.named() && s.strict.load(Ordering::Relaxed) {
            s.log_route(&source, &Outcome::blocked("unidentified_owner_strict_mode"));
            s.answer(key, syn, None, None);
            return;
        }
        let (r, outcome) = tokio::select! {
            biased;
            _ = cancel.notified() => {
                s.forget(&key);
                return;
            }
            _ = s.route_changed(&mut changed, &owner, &v, whole) => continue,
            r = s.dial(&v, whole, to) => r,
        };
        if (owner.named() || !s.strict.load(Ordering::Relaxed)) && s.route_matches(&owner, &v, whole) {
            break (v, r, source, outcome);
        }
    };
    if s.dead.load(Ordering::Relaxed) || !owner.alive() {
        s.forget(&key);
        return;
    }
    s.log_route(&source, &outcome);
    let (carrier, up) = match dialled {
        Ok(x) => x,
        Err(Failed::Refused) => {
            s.answer(key, syn, None, None);
            return;
        }
        Err(Failed::Silent) => {
            s.forget(&key);
            return;
        }
    };
    let Some(app) = s.answer(key, syn, Some(room), owner.identity()) else { return };
    let count = Counted::new(&carrier, s.rule_stats(&was));
    let link = count.link.clone();
    let watch = async {
        let mut quiet = (u64::MAX, Instant::now());
        loop {
            let whole = s.whole.load(Ordering::Relaxed);
            if s.dead.load(Ordering::Relaxed) || !owner.alive() || !owner.named() && s.strict.load(Ordering::Relaxed)
                || !owner.folder_policy_current(s.folder_epoch.load(Ordering::Relaxed))
                || !s.may_stay(&was, &s.verdict(owner.image(), whole), &carrier)
            {
                return;
            }
            let n = count.moved.load(Ordering::Relaxed);
            if n != quiet.0 {
                quiet = (n, Instant::now());
            }
            let half = {
                let st = lock(&s.stack);
                !matches!(st.conns.get(&key), Some(Entry::Open { handle: h, .. }) if st.sockets.get::<Socket>(*h).state() == State::Established)
            };
            if half && quiet.1.elapsed() > HALF_CLOSED {
                return;
            }
            let _ = tokio::time::timeout(Duration::from_secs(2), changed.changed()).await;
        }
    };
    let reset = app.reset.clone();
    match up {
        Upstream::Direct(mut c, _port) => {
            let _ = socket2::SockRef::from(&c).set_tcp_keepalive(&socket2::TcpKeepalive::new().with_time(Duration::from_secs(120)));
            if !carry(app, &mut c, link.as_ref(), &count, &reset, watch).await {
                // the program broke it off: the far end hears that too
                let _ = socket2::SockRef::from(&c).set_linger(Some(Duration::ZERO));
            }
        }
        Upstream::Link(mut c) => {
            let token = c.stop_token();
            carry(app, &mut c, link.as_ref(), &count, &reset, async {
                tokio::select! { _ = watch => {}, _ = token.cancelled() => {} }
            }).await;
        }
    }
}

/// Copies both ways until both are done (true), or either breaks or `watch` says stop (false).
async fn carry<U: AsyncRead + AsyncWrite + Unpin>(app: AppStream, up: &mut U, link: Option<&Arc<Link>>, count: &Counted, reset: &AtomicBool, watch: impl Future<Output = ()>) -> bool {
    let (shared, handle) = (app.shared.clone(), app.handle);
    let (mut ar, mut aw) = tokio::io::split(app);
    let (mut ur, mut uw) = tokio::io::split(up);
    let up = async {
        crate::engine::relay_copy(&mut ar, &mut uw, link.map(Arc::as_ref), true, |n| count.note(true, n)).await?;
        let _ = uw.shutdown().await;
        Ok::<_, io::Error>(())
    };
    let down = async {
        crate::engine::relay_copy(&mut ur, &mut aw, link.map(Arc::as_ref), false, |n| count.note(false, n)).await?;
        let _ = aw.shutdown().await;
        Ok::<_, io::Error>(())
    };
    let ok = tokio::select! {
        biased;
        _ = watch => false,
        r = async {
            let r = tokio::try_join!(up, down);
            if r.is_err() {
                // what arrived before the break still reaches the program first
                for _ in 0..100 {
                    let left = lock(&shared.stack).sockets.get::<Socket>(handle).send_queue();
                    if left == 0 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
            r
        } => r.is_ok(),
    };
    if !ok {
        reset.store(true, Ordering::Relaxed);
    }
    ok
}

// ---- the UDP side ----

/// Stops its task when dropped.
struct Task(tokio::task::JoinHandle<()>);
impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Seen(Mutex<Instant>);
impl Seen {
    fn now(&self) {
        *lock(&self.0) = Instant::now();
    }
    fn ago(&self) -> Duration {
        lock(&self.0).elapsed()
    }
}

/// Where a UDP sender's datagrams go now.
struct Over {
    carrier: Carrier,
    count: Arc<Counted>,
    /// The socket on a network; on the normal connection, one for each way out it needs.
    gram: Option<Arc<Datagram>>,
    ways: Vec<(Way, bool, Arc<tokio::net::UdpSocket>, OwnPort)>,
    /// Bring answers back.
    tasks: Vec<Task>,
    /// For call and game protection: packet counts and sizes only.
    meter: Option<Arc<crate::realtime::FlowMeter>>,
}

impl Over {
    /// Still the way to go: the rule and the network allow it, and its sockets work.
    fn good(&self, s: &Shared, v: &Verdict) -> bool {
        let network = match (&self.carrier, &self.gram) {
            (Carrier::Link(l), Some(d)) => matches!(l.state(), LinkState::Up | LinkState::NoInternet) && d.current(l),
            _ => true,
        };
        network && s.may_stay(v, v, &self.carrier) && !self.tasks.iter().any(|t| t.0.is_finished())
    }
}

fn udp_owner_matches(expected: Option<u32>, found: Option<u32>, process_alive: bool, strict: bool) -> bool {
    process_alive && expected == found && (!strict || expected.is_some())
}

/// Everything one program's UDP socket sends, and what comes back to it from anywhere.
async fn udp_flow(s: &Arc<Shared>, from: SocketAddr, first: SocketAddr, rx: &mut mpsc::Receiver<QueuedUdp>, mut left: Option<QueuedUdp>) -> Option<QueuedUdp> {
    let mut changed = s.changed.subscribe();
    let owner = s.owner(Proto::Udp, from, first).await;
    let whole = s.whole.load(Ordering::Relaxed);
    let was = s.verdict(owner.image(), whole);
    let source = s.source(Proto::Udp, &owner, whole, &was);
    let pid = match &owner {
        Owner::Program { pid, .. } => Some(*pid),
        // An unidentified socket could have belonged to an app under strict routing.
        Owner::Unknown { .. } if s.strict.load(Ordering::Relaxed) => {
            s.log_route(&source, &Outcome::blocked("unidentified_owner_strict_mode"));
            return None;
        }
        Owner::Unknown { .. } => None,
    };
    let mut last_route = None;
    let mut send_failed = false;
    let seen = Arc::new(Seen(Mutex::new(Instant::now())));
    let idle = if first.port() == 53 { DNS_IDLE } else { UDP_IDLE };
    let mut over: Option<Over> = None;
    let (mut checked, mut sent_at) = (Instant::now(), Instant::now());
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    loop {
        let item = tokio::select! {
            biased;
            _ = std::future::ready(()), if left.is_some() => left.take(),
            x = rx.recv() => match x { Some(x) => Some(x), None => return None },
            _ = tick.tick() => None,
            _ = changed.changed() => None,
        };
        if s.dead.load(Ordering::Relaxed) || seen.ago() > idle && item.is_none() {
            return None;
        }
        let strict = s.strict.load(Ordering::Relaxed);
        if pid.is_none() && strict || !s.route_matches(&owner, &was, whole) {
            return item;
        }
        if !owner.alive() {
            return None;
        }
        if checked.elapsed() > Duration::from_secs(1)
            // a port goes to whichever program asks next: ask again after a quiet moment, sooner where a
            // mix-up would be a leak. (Asking reads every socket on the PC: not for each packet.)
            || item.is_some() && sent_at.elapsed() > Duration::from_millis(if strict { 20 } else { 50 })
        {
            checked = Instant::now();
            let to = item.as_ref().map_or(first, |(to, _, _)| *to);
            let now = tokio::task::spawn_blocking(move || owner::find(Proto::Udp, from, to)).await;
            let alive = owner.alive();
            if !matches!(now, Ok(Ok(now)) if udp_owner_matches(pid, now, alive, s.strict.load(Ordering::Relaxed))) {
                return None;
            }
        }
        if pid.is_none() && s.strict.load(Ordering::Relaxed) || !s.route_matches(&owner, &was, whole) {
            return item;
        }
        if over.as_ref().is_some_and(|o| !o.good(s, &was)) {
            over = None;
        }
        let Some((to, data, room)) = item else { continue };
        seen.now();
        sent_at = Instant::now();
        if was == Verdict::Auto && to.port() == 53 {
            s.look_up(from, to, data, source.clone(), owner.image().cloned(), owner.named());
            continue;
        }
        if over.is_none() {
            let (next, outcome) = s.udp_over(&was, whole, from, to, &seen);
            if last_route.as_ref() != Some(&outcome) {
                s.log_route(&source, &outcome);
                last_route = Some(outcome);
            }
            send_failed = false;
            over = next;
        }
        let Some(o) = &mut over else { continue };
        // a stuck network must not hold on to this flow
        let send = async {
            if let (Carrier::Link(l), Some(d)) = (&o.carrier, &o.gram) {
                let credit = l.shaper.up.reserve(data.len()).await;
                let sent = tokio::time::timeout(Duration::from_secs(2), d.send_to(&data, to)).await?.is_ok();
                if sent {
                    credit.spend();
                }
                return anyhow::Ok(sent);
            }
            let (Some(way), v6) = (s.direct.way(to.ip()), to.is_ipv6()) else { return Ok(false) };
            if !o.ways.iter().any(|w| w.0 == way && w.1 == v6) {
                let Some(room) = crate::wg::buffer_room(65_536) else { return Ok(false) };
                let Ok((sock, port)) = s.direct.udp(&way, v6) else { return Ok(false) };
                let _ = sock.set_broadcast(true);
                let sock = Arc::new(sock);
                o.tasks.push(Task(tokio::spawn(udp_back_direct(s.clone(), sock.clone(), from, o.count.clone(), seen.clone(), room))));
                o.ways.push((way.clone(), v6, sock, port));
            }
            match o.ways.iter().find(|w| w.0 == way && w.1 == v6) {
                Some(w) => Ok(tokio::time::timeout(Duration::from_secs(2), w.2.send_to(&data, to)).await?.is_ok()),
                None => Ok(false),
            }
        };
        let sent = tokio::select! {
            biased;
            _ = s.route_changed(&mut changed, &owner, &was, whole) => return Some((to, data, room)),
            sent = send => sent,
        };
        match sent {
            Ok(true) => {
                o.count.note(true, data.len());
                if let Some(m) = &o.meter {
                    m.note(true, data.len());
                }
            }
            Ok(false) | Err(_) => {
                if !send_failed {
                    let link = match &o.carrier {
                        Carrier::Link(link) => Some(link.id()),
                        Carrier::Direct => None,
                    };
                    s.log_route(&source, &Outcome::failed("datagram_send_failed", link.as_deref()));
                    send_failed = true;
                }
                if sent.is_err() {
                    over = None;
                }
            }
        }
    }
}

impl Shared {
    /// Picks what a UDP sender goes through, or None (blocked, or nothing can carry it).
    fn udp_over(self: &Arc<Self>, v: &Verdict, whole: bool, from: SocketAddr, to: SocketAddr, seen: &Arc<Seen>) -> (Option<Over>, Outcome) {
        let direct = |s: &Arc<Self>| Over { carrier: Carrier::Direct, count: Arc::new(Counted::new(&Carrier::Direct, s.rule_stats(v))), gram: None, ways: vec![], tasks: vec![], meter: None };
        let unruled = Verdict::unruled(whole);
        let mut routes = vec![v];
        if let Verdict::Rule { fallback: true, .. } = v {
            routes.push(&unruled);
        }
        let mut failure = Outcome::blocked("no_links_available");
        for (i, route) in routes.into_iter().enumerate() {
            if *route == Verdict::Direct {
                let reason = if i == 0 { "no_matching_rule" } else { "selected_links_unavailable_fallback_direct" };
                return (Some(direct(self)), Outcome::direct(reason));
            }
            let mut tried = vec![];
            while let Some(l) = self.pick(route, &tried) {
                let id = l.id();
                tried.push(id.clone());
                // A link without IPv6 can't send there, but another link may be able to.
                let Ok(d) = l.udp_as(to.is_ipv6(), route.names(&l)) else { continue };
                let Some(room) = crate::wg::buffer_room(65_536) else {
                    return (None, Outcome::failed("flow_capacity", Some(&id)));
                };
                let reason = match route {
                    Verdict::Auto if i == 0 => "whole_pc",
                    Verdict::Auto => "selected_links_unavailable_fallback_whole_pc",
                    Verdict::Rule { folder: true, .. } => "selected_folder",
                    _ => "selected_executable",
                };
                let outcome = Outcome::link(reason, &id, matches!(d, Datagram::Tunnel(..)));
                let d = Arc::new(d);
                let carrier = Carrier::Link(l.clone());
                let count = Arc::new(Counted::new(&carrier, self.rule_stats(v)));
                let meter = self.engine.settings().protect_realtime.then(|| self.engine.realtime.track(&id));
                let task = Task(tokio::spawn(udp_back(self.clone(), d.clone(), l, from, count.clone(), seen.clone(), meter.clone(), room)));
                return (Some(Over { carrier, count, gram: Some(d), ways: vec![], tasks: vec![task], meter }), outcome);
            }
            failure = match route {
                Verdict::Rule { networks, fallback: false, .. } if tried.is_empty() => {
                    self.blocked(v, networks);
                    Outcome::blocked("selected_links_unavailable")
                }
                Verdict::Rule { .. } => Outcome::failed("selected_link_socket_failed", tried.last().map(String::as_str)),
                _ if tried.is_empty() && i != 0 => Outcome::blocked("fallback_whole_pc_no_links_available"),
                _ if tried.is_empty() => Outcome::blocked("whole_pc_no_links_available"),
                _ if i != 0 => Outcome::failed("fallback_whole_pc_link_socket_failed", tried.last().map(String::as_str)),
                _ => Outcome::failed("whole_pc_link_socket_failed", tried.last().map(String::as_str)),
            };
        }
        (None, failure)
    }

    /// Whole-PC DNS goes over TCP. An explicit IP rule keeps the original resolver.
    /// Other queries use public DNS because the original resolver may be unreachable through a VPN.
    fn look_up(self: &Arc<Self>, from: SocketAddr, server: SocketAddr, q: Vec<u8>, source: Source, image: Option<Image>, named: bool) {
        if self.lookups.available_permits() == 0 {
            return; // it asks again
        }
        let s = self.clone();
        tokio::spawn(async move {
            let Ok(_room) = s.lookups.try_acquire() else { return };
            let mut changed = s.changed.subscribe();
            let revoked = || s.dead.load(Ordering::Relaxed) || !s.whole.load(Ordering::Relaxed)
                || !named && s.strict.load(Ordering::Relaxed) || s.verdict(image.as_ref(), true) != Verdict::Auto;
            if revoked() {
                return;
            }
            let ask = async {
                let original = server.ip().to_string();
                let target = if crate::routing::rule_for(&s.engine.settings().rules, &original).is_some() {
                    original.as_str()
                } else {
                    "1.1.1.1"
                };
                let (link, mut c) = match s.engine.dial_routed(&crate::socks::Door::Main, target, 53, false).await {
                    Ok(route) => route,
                    Err(e) => {
                        s.log_route(&source, &Outcome::failed("whole_pc_dns_dial_failed", None));
                        return Err(e);
                    }
                };
                s.log_route(&source, &Outcome::link("whole_pc_dns", &link.id(), matches!(c, Conn::Tunnel(..))));
                let mut m = (q.len() as u16).to_be_bytes().to_vec();
                m.extend_from_slice(&q);
                c.write_all(&m).await?;
                link.tx.fetch_add(m.len() as u64, Ordering::Relaxed);
                let n = c.read_u16().await? as usize;
                let mut a = vec![0u8; n];
                c.read_exact(&mut a).await?;
                link.rx.fetch_add(n as u64 + 2, Ordering::Relaxed);
                anyhow::Ok(a)
            };
            let result = tokio::select! {
                biased;
                _ = wait_for_route_change(&mut changed, revoked) => return,
                result = tokio::time::timeout(Duration::from_secs(8), ask) => result,
            };
            if let Ok(Ok(a)) = result {
                s.deliver(server, from, &a).await;
            }
        });
    }

    /// A datagram for a program, from `peer`.
    async fn deliver(&self, peer: SocketAddr, to: SocketAddr, data: &[u8]) {
        for p in packet::udp(peer, to, data, self.fragment.fetch_add(1, Ordering::Relaxed)) {
            self.send(&p).await;
        }
    }
}

async fn udp_back(s: Arc<Shared>, d: Arc<Datagram>, l: Arc<Link>, to: SocketAddr, count: Arc<Counted>, seen: Arc<Seen>, meter: Option<Arc<crate::realtime::FlowMeter>>, _room: tokio::sync::OwnedSemaphorePermit) {
    let mut buf = vec![0u8; 65535];
    let mut errors = 0;
    loop {
        let (n, peer) = match d.recv_from(&mut buf).await {
            Ok(x) => x,
            Err(_) => {
                // often just "port unreachable" from an earlier send; when it lasts, this ends and
                // the flow opens a new socket
                errors += 1;
                if errors > 20 {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(errors)).await;
                continue;
            }
        };
        errors = 0;
        if l.capped() {
            return;
        }
        // over the speed limit: dropped (a datagram that arrived can't be slowed down)
        if !l.shaper.down.try_take(n) {
            continue;
        }
        seen.now();
        count.note(false, n);
        if let Some(m) = &meter {
            m.note(false, n);
        }
        s.deliver(peer, to, &buf[..n]).await;
    }
}

async fn udp_back_direct(s: Arc<Shared>, d: Arc<tokio::net::UdpSocket>, to: SocketAddr, count: Arc<Counted>, seen: Arc<Seen>, _room: tokio::sync::OwnedSemaphorePermit) {
    let mut buf = vec![0u8; 65535];
    let mut errors = 0;
    loop {
        match d.recv_from(&mut buf).await {
            Ok((n, peer)) => {
                errors = 0;
                seen.now();
                count.note(false, n);
                s.deliver(peer, to, &buf[..n]).await;
            }
            // Windows reports "port unreachable" from any earlier send here: not the end
            Err(_) => {
                errors += 1;
                if errors > 100 {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(errors)).await;
            }
        }
    }
}

// ---- housekeeping ----

/// Remembers ancestors for diagnostics of legacy child rules.
async fn families(s: Arc<Shared>) {
    loop {
        if decision::enabled() && s.table.read().unwrap_or_else(|e| e.into_inner()).has_legacy_parent_rules() {
            let s = s.clone();
            let _ = tokio::task::spawn_blocking(move || s.programs.watch()).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Speeds for the UI, and a look every few seconds at whether everything is still in place.
async fn clock(s: Arc<Shared>, all: bool) {
    let mut last: HashMap<String, (u64, u64)> = HashMap::new();
    for round in 0u64.. {
        {
            let stats = lock(&s.stats);
            last.retain(|id, _| stats.contains_key(id));
            for (id, r) in stats.iter() {
                let (d, u) = (r.down.load(Ordering::Relaxed), r.up.load(Ordering::Relaxed));
                let (pd, pu) = last.insert(id.clone(), (d, u)).unwrap_or((d, u));
                r.down_rate.store(d.saturating_sub(pd), Ordering::Relaxed);
                r.up_rate.store(u.saturating_sub(pu), Ordering::Relaxed);
            }
        }
        let s2 = s.clone();
        let there = tokio::task::spawn_blocking(move || {
            let s = s2;
            let _maintenance = lock(&s.maintenance);
            if s.dead.load(Ordering::Acquire) {
                return false;
            }
            // disabled or removed under us: reading from it may simply never return
            let Some(adapter) = s.direct.adapter() else { return false };
            if round % 3 == 0 {
                guard::retry(adapter);
                let rules = s.engine.settings().apps;
                *lock(&s.missing_paths) = rules.iter().filter(|r| r.enabled).filter(|r| {
                    if r.folder {
                        super::folder_root(&r.path).is_none()
                    } else {
                        std::path::Path::new(&r.path).try_exists().is_ok_and(|exists| !exists)
                    }
                }).map(|r| super::normal(&r.path)).collect();
                if s.strict_folders.load(Ordering::Relaxed) {
                    let table = s.table.read().unwrap_or_else(|e| e.into_inner()).clone();
                    if table.has_strict_folders() {
                        let images = owner::active_images().filter(|path| Some(super::normal(path)) != s.me)
                            .map(|path| table.image(&path)).filter(|image| image.resolved.is_some()).collect();
                        guard::discover(images);
                    }
                }
            }
            if all && round % 3 == 0 {
                let caught = s.direct.caught();
                if caught.is_some_and(|(four, _)| four < CAUGHT.len()) {
                    tracing::warn!("some of the adapter's routes were gone; adding them again");
                    if let Err(e) = os::catch_v4(&CAUGHT.map(String::from)) {
                        tracing::error!("{e:#}");
                        return false;
                    }
                }
                s.check_v6(caught.map(|(_, six)| six));
            }
            true
        })
        .await
        .unwrap_or(true);
        if !there {
            if !s.dead.swap(true, Ordering::Relaxed) {
                tracing::error!("the virtual adapter is gone");
                s.changed.send_modify(|v| *v += 1);
            }
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

mod os {
    use super::*;

    #[cfg(not(windows))]
    fn run(cmd: &str, args: &[&str]) -> Result<()> {
        crate::system::run(std::ffi::OsStr::new(cmd), args)
    }

    #[cfg(windows)]
    fn netsh(args: &[&str]) -> Result<()> {
        let path = crate::elevate::system_directory()?.join("netsh.exe");
        crate::system::run(path.as_os_str(), args)
    }

    #[cfg(windows)]
    pub fn set_up(whole: bool, prefixes: &[String]) -> Result<()> {
        // last in line for everything Windows chooses by adapter (multicast, name lookups):
        // what's caught here is decided by the routes alone
        let _ = netsh(&["interface", "ipv4", "set", "interface", ADAPTER, "metric=9000"]);
        let _ = netsh(&["interface", "ipv6", "set", "interface", ADAPTER, "metric=9000"]);
        if whole {
            set_dns(true);
        }
        catch_v4(prefixes)
    }

    #[cfg(windows)]
    pub fn catch_v4(prefixes: &[String]) -> Result<()> {
        for p in prefixes.iter().filter(|p| !p.contains(':')) {
            // a leftover of the same route is fine
            let _ = netsh(&["interface", "ipv4", "delete", "route", p, ADAPTER, "store=active"]);
            netsh(&["interface", "ipv4", "add", "route", p, ADAPTER, "metric=1", "store=active"])?;
        }
        Ok(())
    }

    #[cfg(windows)]
    pub fn catch_v6(on: bool) -> Result<()> {
        // 2000::/3 is every public IPv6 address
        if on {
            let _ = netsh(&["interface", "ipv6", "set", "interface", ADAPTER, "metric=9000"]);
            let _ = netsh(&["interface", "ipv6", "add", "address", ADAPTER, &format!("{ADDRESS6}/126"), "store=active"]);
        }
        netsh(&["interface", "ipv6", if on { "add" } else { "delete" }, "route", "2000::/3", ADAPTER, "store=active"])
    }

    /// Whole-PC mode answers name lookups itself, so the adapter goes first for them.
    #[cfg(windows)]
    pub fn set_dns(on: bool) {
        let _ = update_dns(on);
    }

    #[cfg(windows)]
    fn update_dns(on: bool) -> usize {
        let (dns, metric) = if on {
            let metric = netsh(&["interface", "ipv4", "set", "interface", ADAPTER, "metric=1"]);
            let dns = netsh(&["interface", "ipv4", "set", "dnsservers", ADAPTER, "static", "1.1.1.1", "primary", "validate=no"]);
            (dns, metric)
        } else {
            let metric = netsh(&["interface", "ipv4", "set", "interface", ADAPTER, "metric=9000"]);
            let dns = netsh(&["interface", "ipv4", "set", "dnsservers", ADAPTER, "dhcp"]);
            (dns, metric)
        };
        usize::from(dns.is_err()) + usize::from(metric.is_err())
    }

    #[cfg(windows)]
    pub fn tear_down(whole: bool) -> usize {
        let failed_v4 = CAUGHT.iter().filter(|p| {
            netsh(&["interface", "ipv4", "delete", "route", p, ADAPTER, "store=active"]).is_err()
        }).count();
        let failed_dns = if whole { update_dns(false) } else { 0 };
        failed_v4 + usize::from(catch_v6(false).is_err()) + failed_dns
    }

    #[cfg(windows)]
    pub fn ping(from: Ipv4Addr, to: Ipv4Addr, body: &[u8]) -> bool {
        use windows_sys::Win32::NetworkManagement::IpHelper::*;
        let n = |a: Ipv4Addr| u32::from(a).to_be();
        // SAFETY: the handle is closed; the reply buffer is as big as the API asks for
        unsafe {
            let h = IcmpCreateFile();
            if h as isize == -1 {
                return false;
            }
            let size = std::mem::size_of::<ICMP_ECHO_REPLY>() + body.len() + 8 + 16;
            let mut reply = vec![0u64; size.div_ceil(8)];
            let got = IcmpSendEcho2Ex(h, std::ptr::null_mut(), None, std::ptr::null(), n(from), n(to), body.as_ptr() as *const _, body.len() as u16, std::ptr::null(), reply.as_mut_ptr() as *mut _, (reply.len() * 8) as u32, 4000);
            IcmpCloseHandle(h);
            got > 0 && (*(reply.as_ptr() as *const ICMP_ECHO_REPLY)).Status == 0
        }
    }

    #[cfg(not(windows))]
    pub fn set_up(_whole: bool, prefixes: &[String]) -> Result<()> {
        run("ip", &["link", "set", "dev", ADAPTER, "up"])?;
        let _ = run("ip", &["-6", "addr", "add", &format!("{ADDRESS6}/126"), "dev", ADAPTER, "nodad"]);
        for p in prefixes {
            run("ip", &[if p.contains(':') { "-6" } else { "-4" }, "route", "add", p, "dev", ADAPTER])?;
        }
        Ok(())
    }
    #[cfg(not(windows))]
    pub fn catch_v4(_: &[String]) -> Result<()> {
        Ok(())
    }
    #[cfg(not(windows))]
    pub fn catch_v6(on: bool) -> Result<()> {
        run("ip", &["-6", "route", if on { "replace" } else { "del" }, "2000::/3", "dev", ADAPTER])
    }
    #[cfg(not(windows))]
    pub fn set_dns(_: bool) {}
    #[cfg(not(windows))]
    pub fn tear_down(_: bool) -> usize {
        usize::from(run("ip", &["link", "set", "dev", ADAPTER, "down"]).is_err())
    }
    #[cfg(not(windows))]
    pub fn ping(_: Ipv4Addr, _: Ipv4Addr, _: &[u8]) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unrelated_rules_leave_pending_routes_alone() {
        let (rules, mut changed) = watch::channel(0);
        let invalid = AtomicBool::new(false);
        let waiting = wait_for_route_change(&mut changed, || invalid.load(Ordering::Relaxed));
        tokio::pin!(waiting);
        assert!(futures_util::poll!(&mut waiting).is_pending());
        rules.send(1).unwrap();
        assert!(futures_util::poll!(&mut waiting).is_pending());
        invalid.store(true, Ordering::Relaxed);
        rules.send(2).unwrap();
        assert!(futures_util::poll!(&mut waiting).is_ready());
    }

    #[test]
    fn rejects_a_reused_udp_port_even_when_its_previous_owner_is_alive() {
        assert!(udp_owner_matches(Some(30), Some(30), true, true));
        assert!(!udp_owner_matches(Some(30), Some(31), true, true));
        assert!(!udp_owner_matches(None, None, true, true));
    }

    #[test]
    fn a_hidden_or_exited_process_has_unknown_ownership() {
        assert!(unreadable(500, None, true));
        assert!(!unreadable(4, None, false));
        assert!(!unreadable(500, Some("program"), true));
        assert!(unreadable(500, Some("program"), false));
    }
}
