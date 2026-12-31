//! Data budgets: a monthly allowance per physical connection (an uplink), counted where TwinTunnel's
//! own traffic meets the network and enforced on every route that uses that connection.
//!
//! - A budget belongs to the uplink, not to a network entry: two VPN profiles over the same phone
//!   share one allowance. The key is the OS's own identity of the adapter (see `Adapter::key`).
//! - Tunnels count the encrypted datagrams they send and receive (handshakes, keepalives and
//!   retransmissions included) plus 28 bytes of IP/UDP header each. Direct networks count the bytes
//!   their sockets read and write. Traffic of other apps that bypass TwinTunnel isn't counted.
//! - At the limit the uplink is blocked: tunnels stop sending, open connections over it are cut,
//!   and nothing routes there (pinned or not) until the next reset. Data already on its way when the
//!   cut happens can still arrive; it's counted.
//! - Usage is kept in `usage.json`, outside backups. While running, the saved number is ahead of the
//!   real one by a margin, so a crash can over-count a little but never forgets usage. A clean exit
//!   saves the exact number.

use anyhow::Result;
use chrono::{Datelike, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};

/// What the user set for an uplink. Saved in settings.json (portable).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BudgetConfig {
    /// Decimal bytes; None = unlimited.
    pub limit_bytes: Option<u64>,
    /// Day of the month usage starts over (1-31; later than a month's last day means its last day).
    pub reset_day: u8,
}

impl Default for BudgetConfig {
    fn default() -> Self {
        BudgetConfig { limit_bytes: None, reset_day: 1 }
    }
}

/// One uplink's live counter, shared by every tunnel and socket on it.
pub struct Allowance {
    pub key: String,
    used: AtomicU64,
    /// u64::MAX = unlimited
    limit: AtomicU64,
    /// limit reached this cycle
    cut: AtomicBool,
    /// usage records unreadable or unsaved while a limit is set: blocked until fixed
    broken: AtomicBool,
    quotas: Weak<Quotas>,
    saved: AtomicU64,
    resetting: AtomicBool,
    needs_margin: AtomicBool,
    /// The last save failed: there's no point in waiting for it.
    unsaved: AtomicBool,
    margin_saved: tokio::sync::Notify,
    traffic: Mutex<()>,
}

impl Allowance {
    fn new(key: &str, quotas: Weak<Quotas>) -> Allowance {
        Allowance {
            key: key.into(), used: AtomicU64::new(0), limit: AtomicU64::new(u64::MAX),
            cut: AtomicBool::new(false), broken: AtomicBool::new(false), quotas,
            saved: AtomicU64::new(0), resetting: false.into(), needs_margin: true.into(), unsaved: false.into(), margin_saved: Default::default(), traffic: Mutex::new(()),
        }
    }

    /// Reserves the largest possible result of one nonblocking I/O call, then counts what moved.
    pub(crate) fn account<T>(a: Option<&Self>, max: u64, io: impl FnOnce() -> (T, u64)) -> Option<T> {
        let Some(a) = a else { return Some(io().0) };
        let quotas = a.quotas.upgrade()?;
        let _gate = quotas.traffic.read().unwrap();
        if quotas.closed.load(Ordering::Relaxed) {
            return None;
        }
        let _one = a.metered().then(|| a.traffic.lock().unwrap());
        if a.resetting.load(Ordering::Relaxed) || !a.allowed() {
            return None;
        }
        if a.metered() {
            let remaining = a.saved.load(Ordering::Relaxed).saturating_sub(a.used());
            if remaining.saturating_sub(max) < MIN_MARGIN / 2 {
                a.needs_margin.store(true, Ordering::Relaxed);
            }
            if remaining < max {
                return None;
            }
        }
        let (result, used) = io();
        debug_assert!(used <= max);
        a.charge(used);
        Some(result)
    }

    /// Refused only because the usage file hasn't caught up: it's worth waiting.
    pub(crate) fn catching_up(&self) -> bool {
        self.allowed() && !self.unsaved.load(Ordering::Relaxed) && self.quotas.upgrade().is_some_and(|q| !q.closed.load(Ordering::Relaxed))
    }

    pub(crate) async fn wait_for_margin(&self, max: u64) {
        loop {
            let saved = self.margin_saved.notified();
            if !self.allowed() || self.unsaved.load(Ordering::Relaxed) || !self.resetting.load(Ordering::Relaxed)
                && (!self.metered() || self.used().saturating_add(max) <= self.saved.load(Ordering::Relaxed))
            {
                return;
            }
            saved.await;
        }
    }

    /// Counts bytes that crossed the network. Crossing the limit blocks the uplink.
    fn charge(&self, n: u64) {
        if n == 0 {
            return;
        }
        let before = self.used.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used| Some(used.saturating_add(n))).unwrap();
        let used = before.saturating_add(n);
        if used >= self.limit.load(Ordering::Relaxed) {
            self.cut.store(true, Ordering::Relaxed);
        }
    }

    /// Whether anything new may be sent over this uplink.
    pub fn allowed(&self) -> bool {
        !self.cut.load(Ordering::Relaxed) && !(self.metered() && self.broken.load(Ordering::Relaxed))
    }

    pub fn metered(&self) -> bool {
        self.limit.load(Ordering::Relaxed) != u64::MAX
    }

    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    pub fn limit(&self) -> Option<u64> {
        Some(self.limit.load(Ordering::Relaxed)).filter(|l| *l != u64::MAX)
    }

    pub fn broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }

    fn set_limit(&self, limit: Option<u64>) {
        let l = limit.unwrap_or(u64::MAX);
        self.limit.store(l, Ordering::Relaxed);
        self.cut.store(self.used() >= l, Ordering::Relaxed);
        self.margin_saved.notify_waiters();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Entry {
    /// First day of the billing cycle this usage belongs to (local date).
    cycle: Option<NaiveDate>,
    used: u64,
    #[serde(default)]
    reset_day: Option<u8>,
    /// The 80% notice was shown this cycle.
    #[serde(default)]
    warned: bool,
    #[serde(default)]
    needs_reset: bool,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct Ledger {
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, Entry>,
    /// Usage is unknown for uplinks that have no entry yet.
    #[serde(default)]
    unreadable: bool,
}

struct Tracked {
    allowance: Arc<Allowance>,
    cycle: Option<NaiveDate>,
    warned: bool,
    /// `used` at the previous tick, for the rate.
    last: u64,
    /// bytes in the last second
    rate: u64,
    cut_reported: bool,
    needs_reset: bool,
}

/// Every uplink's allowance and its usage file.
pub struct Quotas {
    path: PathBuf,
    map: Mutex<HashMap<String, Tracked>>,
    /// usage.json existed but couldn't be read: metered uplinks stay blocked until reset
    unreadable: bool,
    /// the last save failed
    unsaved: AtomicBool,
    dirty: AtomicBool,
    writing: AtomicBool,
    /// the app is exiting and saved exact numbers: no more margin saves on top
    closed: AtomicBool,
    traffic: RwLock<()>,
    configs: RwLock<BTreeMap<String, BudgetConfig>>,
}

/// Something the engine should tell the user.
pub enum Notice {
    Warn(String),
    Cut(String),
    Reset(String),
}

/// Margin the saved number runs ahead of real usage: at least 16 MB, or three seconds of traffic
/// (a save happens whenever usage gets within two seconds of the saved number).
const MIN_MARGIN: u64 = 16_000_000;
/// IPv4 + UDP header bytes per tunnel datagram.
pub const UDP_OVERHEAD: u64 = 28;

impl Quotas {
    pub fn load(dir: &std::path::Path, configs: BTreeMap<String, BudgetConfig>) -> Arc<Quotas> {
        let path = dir.join("usage.json");
        let current = crate::store::current(&path);
        let ledger = if [&current, &path, &path.with_extension("json.new"), &path.with_extension("json.bak")]
            .iter().any(|p| !matches!(p.try_exists(), Ok(false)))
        {
            match std::fs::read(&current).ok().and_then(|b| serde_json::from_slice::<Ledger>(&b).ok()) {
                Some(l) => l,
                None => {
                    tracing::error!("The latest usage record is unreadable. Data limits stay blocked until reset");
                    let mut l = crate::store::read_json::<Ledger>(&path).unwrap_or_default();
                    l.unreadable = true;
                    for e in l.entries.values_mut() {
                        e.needs_reset = true;
                    }
                    l
                }
            }
        } else {
            Ledger::default()
        };
        let q = Arc::new(Quotas {
            path,
            map: Mutex::new(HashMap::new()),
            unreadable: ledger.unreadable,
            unsaved: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            writing: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            traffic: RwLock::new(()),
            configs: RwLock::new(configs),
        });
        {
            let mut map = q.map.lock().unwrap();
            for (key, e) in ledger.entries {
                let a = Arc::new(Allowance::new(&key, Arc::downgrade(&q)));
                a.used.store(e.used, Ordering::Relaxed);
                a.saved.store(e.used, Ordering::Relaxed);
                a.broken.store(e.needs_reset, Ordering::Relaxed);
                let day = q.config(&key).reset_day;
                let changed_day = e.reset_day.map_or_else(
                    || e.cycle.is_some_and(|c| on(c.year(), c.month(), day) != c),
                    |old| old != day,
                );
                let cycle = if changed_day { Some(cycle_start(today(), day)) } else { e.cycle };
                map.insert(key, Tracked { allowance: a, cycle, warned: e.warned, last: e.used, rate: 0, cut_reported: false, needs_reset: e.needs_reset });
            }
        }
        q.apply_configs();
        let budgets: Vec<String> = q.configs.read().unwrap().iter().filter(|(_, c)| c.limit_bytes.is_some()).map(|(k, _)| k.clone()).collect();
        for key in &budgets { q.get(key); }
        // room to start with, so the first packets of a metered network aren't held back
        let metered = q.map.lock().unwrap().values().any(|t| t.allowance.metered());
        if metered {
            if let Err(e) = q.save(false) { tracing::warn!("couldn't save the data usage: {e:#}"); }
        }
        // a limit already reached when the app starts isn't news
        for t in q.map.lock().unwrap().values_mut() {
            t.cut_reported = t.allowance.cut.load(Ordering::Relaxed);
        }
        q
    }

    /// The allowance of an uplink (created unlimited the first time it's seen).
    pub fn get(self: &Arc<Self>, key: &str) -> Arc<Allowance> {
        let mut map = self.map.lock().unwrap();
        if let Some(t) = map.get(key) {
            return t.allowance.clone();
        }
        let a = Arc::new(Allowance::new(key, Arc::downgrade(self)));
        a.broken.store(self.unreadable, Ordering::Relaxed);
        let cfg = self.configs.read().unwrap().get(key).cloned().unwrap_or_default();
        a.set_limit(cfg.limit_bytes);
        let cycle = Some(cycle_start(today(), cfg.reset_day));
        map.insert(key.into(), Tracked { allowance: a.clone(), cycle, warned: false, last: 0, rate: 0, cut_reported: false, needs_reset: self.unreadable });
        a
    }

    pub fn find(&self, key: &str) -> Option<Arc<Allowance>> {
        self.map.lock().unwrap().get(key).map(|t| t.allowance.clone())
    }

    pub fn config(&self, key: &str) -> BudgetConfig {
        self.configs.read().unwrap().get(key).cloned().unwrap_or_default()
    }

    /// Changes a budget. Usage is kept: a new reset day moves the current cycle's start instead
    /// of starting a new cycle now.
    pub fn set_configs(&self, configs: BTreeMap<String, BudgetConfig>) {
        let _gate = self.traffic.write().unwrap();
        let old = std::mem::replace(&mut *self.configs.write().unwrap(), configs.clone());
        {
            let mut map = self.map.lock().unwrap();
            for (key, t) in map.iter_mut() {
                let (before, after) = (old.get(key).map(|c| c.reset_day).unwrap_or(1), configs.get(key).map(|c| c.reset_day).unwrap_or(1));
                if before != after {
                    t.cycle = Some(cycle_start(today(), after));
                }
            }
        }
        self.apply_configs();
        self.dirty.store(true, Ordering::Release);
    }

    fn apply_configs(&self) {
        let configs = self.configs.read().unwrap().clone();
        let map = self.map.lock().unwrap();
        for (key, t) in map.iter() {
            let cfg = configs.get(key).cloned().unwrap_or_default();
            t.allowance.set_limit(cfg.limit_bytes);
        }
    }

    /// Usage starts over from `used` (the user's explicit choice; also clears unreadable records).
    pub fn reset_usage(self: &Arc<Self>, key: &str, used: u64) -> Result<()> {
        let a = self.get(key);
        let _write = self.begin_write()?;
        {
            let _gate = self.traffic.write().unwrap();
            a.resetting.store(true, Ordering::Relaxed);
        }
        let result = self.write_ledger(false, Some((key, used)));
        a.resetting.store(false, Ordering::Relaxed);
        a.margin_saved.notify_waiters();
        result
    }

    /// When usage starts over next (local midnight of the reset day), as a timestamp in ms.
    pub fn next_reset_ms(&self, key: &str) -> i64 {
        let d = next_cycle(cycle_start(today(), self.config(key).reset_day), self.config(key).reset_day);
        d.and_hms_opt(0, 0, 0)
            .and_then(|t| t.and_local_timezone(Local).earliest())
            .map(|t| t.timestamp_millis())
            .unwrap_or(0)
    }

    /// Once a second: new cycles, the 80% notice, the cut-off, and saving ahead of usage.
    pub fn tick(&self) -> Vec<Notice> {
        let mut notes = vec![];
        let mut need_save = false;
        let today = today();
        {
            let _gate = self.traffic.write().unwrap();
            if self.closed.load(Ordering::Relaxed) {
                return notes;
            }
            let mut map = self.map.lock().unwrap();
            for (key, t) in map.iter_mut() {
                let cfg = self.configs.read().unwrap().get(key).cloned().unwrap_or_default();
                let a = &t.allowance;
                let start = cycle_start(today, cfg.reset_day);
                // A new cycle only moves forward: a clock set back never resets usage twice.
                if !a.resetting.load(Ordering::Relaxed) && t.cycle.is_none_or(|c| start > c) {
                    let had = a.used() > 0;
                    a.used.store(0, Ordering::Relaxed);
                    t.cycle = Some(start);
                    t.warned = false;
                    a.saved.store(0, Ordering::Relaxed);
                    t.last = 0;
                    let was_cut = a.cut.swap(false, Ordering::Relaxed);
                    a.set_limit(cfg.limit_bytes);
                    if was_cut {
                        notes.push(Notice::Reset(key.clone()));
                    }
                    need_save |= had || was_cut;
                }
                let used = a.used();
                if let Some(limit) = a.limit() {
                    if !t.warned && used >= limit - limit / 5 && used < limit {
                        t.warned = true;
                        need_save = true;
                        notes.push(Notice::Warn(key.clone()));
                    }
                    if used >= limit && !a.cut.load(Ordering::Relaxed) {
                        a.cut.store(true, Ordering::Relaxed);
                    }
                }
                t.rate = used.saturating_sub(t.last);
                t.last = used;
                if a.metered() && (a.needs_margin.swap(false, Ordering::Relaxed)
                    || used.saturating_add(MIN_MARGIN / 2).saturating_add(t.rate.saturating_mul(2)) > a.saved.load(Ordering::Relaxed))
                    || used.saturating_add(t.rate.saturating_mul(2)) > a.saved.load(Ordering::Relaxed)
                {
                    need_save = true;
                }
            }
            // the cut-off itself (charge() sets the flag): reported once, and saved right away
            for (key, t) in map.iter_mut() {
                let cut = t.allowance.cut.load(Ordering::Relaxed);
                if cut && !t.cut_reported {
                    notes.push(Notice::Cut(key.clone()));
                    need_save = true;
                }
                t.cut_reported = cut;
            }
        }
        if need_save {
            self.dirty.store(true, Ordering::Release);
        }
        if (self.dirty.load(Ordering::Acquire) || self.unsaved.load(Ordering::Relaxed))
            && !self.closed.load(Ordering::Relaxed)
        {
            let _ = self.save(false);
        }
        notes
    }

    /// Writes usage.json. `exact` is for a clean exit: real numbers, and no margin saves after it.
    /// Otherwise each is saved a margin ahead, so a crash before the next save can't lose usage.
    pub fn save(&self, exact: bool) -> Result<()> {
        if exact {
            self.stop_traffic();
        }
        let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let _write = loop {
            match self.begin_write() {
                Ok(writer) => break writer,
                Err(_) if exact && std::time::Instant::now() < until => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => return Err(e),
            }
        };
        self.write_ledger(exact, None)
    }

    pub(crate) fn stop_traffic(&self) {
        let _gate = self.traffic.write().unwrap();
        self.closed.store(true, Ordering::Relaxed);
    }

    // One writer can own the next snapshot. Traffic never takes this reservation, and
    // other save requests can return immediately while the file is busy.
    fn begin_write(&self) -> Result<impl Drop + '_> {
        struct Writing<'a>(&'a AtomicBool);
        impl Drop for Writing<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        self.writing.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| anyhow::anyhow!("Data usage is being saved"))?;
        Ok(Writing(&self.writing))
    }

    fn write_ledger(&self, exact: bool, reset: Option<(&str, u64)>) -> Result<()> {
        if !exact && self.closed.load(Ordering::Relaxed) {
            anyhow::ensure!(reset.is_none(), "TwinTunnel is closing");
            return Ok(());
        }
        self.dirty.store(false, Ordering::Release);
        let ledger = {
            let _gate = self.traffic.write().unwrap();
            let map = self.map.lock().unwrap();
            let configs = self.configs.read().unwrap();
            let mut entries = BTreeMap::new();
            for (key, t) in map.iter() {
                let day = configs.get(key).map_or(1, |c| c.reset_day);
                let entry = if let Some((_, used)) = reset.filter(|(k, _)| *k == key.as_str()) {
                    Entry { cycle: Some(cycle_start(today(), day)), used: used.saturating_add(MIN_MARGIN), reset_day: Some(day), warned: false, needs_reset: false }
                } else {
                    let used = t.allowance.used();
                    let ahead = used.saturating_add(MIN_MARGIN.max(t.rate.saturating_mul(3)));
                    let value = if exact { used } else { ahead.max(t.allowance.saved.load(Ordering::Relaxed)) };
                    Entry { cycle: t.cycle, used: value, reset_day: Some(day), warned: t.warned, needs_reset: t.needs_reset }
                };
                entries.insert(key.clone(), entry);
            }
            Ledger { version: 1, entries, unreadable: self.unreadable }
        };
        let r = crate::store::write_atomic(&self.path, &serde_json::to_vec_pretty(&ledger)?);
        self.unsaved.store(r.is_err(), Ordering::Relaxed);
        if r.is_ok() {
            let _gate = self.traffic.write().unwrap();
            let mut map = self.map.lock().unwrap();
            for (key, e) in ledger.entries {
                let t = map.get_mut(&key).unwrap();
                let cfg = self.config(&key);
                if let Some((_, used)) = reset.filter(|(k, _)| *k == key.as_str()) {
                    t.allowance.used.store(used, Ordering::Relaxed);
                    t.allowance.set_limit(cfg.limit_bytes);
                    t.cycle = Some(cycle_start(today(), cfg.reset_day));
                    t.last = used;
                    t.rate = 0;
                    t.warned = false;
                    t.needs_reset = false;
                    t.allowance.broken.store(false, Ordering::Relaxed);
                } else if t.cycle != e.cycle || e.reset_day != Some(cfg.reset_day) {
                    self.dirty.store(true, Ordering::Release);
                    continue;
                }
                t.allowance.saved.store(e.used, Ordering::Relaxed);
                t.allowance.unsaved.store(false, Ordering::Relaxed);
                t.allowance.margin_saved.notify_waiters();
            }
        }
        if let Err(e) = &r {
            tracing::error!("Usage not saved: {e:#}");
            // those waiting for this save look again: they fail rather than wait for a full disk
            for t in self.map.lock().unwrap().values() {
                t.allowance.unsaved.store(true, Ordering::Relaxed);
                t.allowance.margin_saved.notify_waiters();
            }
        }
        r
    }
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

fn days_in(y: i32, m: u32) -> u32 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    NaiveDate::from_ymd_opt(ny, nm, 1).unwrap().pred_opt().unwrap().day()
}

fn on(y: i32, m: u32, day: u8) -> NaiveDate {
    let d = (day.clamp(1, 31) as u32).min(days_in(y, m));
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

/// First day of the cycle `today` falls in, for a reset day (clamped to short months).
pub fn cycle_start(today: NaiveDate, reset_day: u8) -> NaiveDate {
    let this = on(today.year(), today.month(), reset_day);
    if today >= this {
        this
    } else {
        let (y, m) = if today.month() == 1 { (today.year() - 1, 12) } else { (today.year(), today.month() - 1) };
        on(y, m, reset_day)
    }
}

/// First day of the cycle after the one starting at `start`.
pub fn next_cycle(start: NaiveDate, reset_day: u8) -> NaiveDate {
    let (y, m) = if start.month() == 12 { (start.year() + 1, 1) } else { (start.year(), start.month() + 1) };
    on(y, m, reset_day)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn cycles() {
        assert_eq!(cycle_start(d(2026, 12, 2), 1), d(2026, 12, 1));
        assert_eq!(cycle_start(d(2026, 12, 2), 15), d(2026, 11, 15));
        assert_eq!(cycle_start(d(2026, 1, 3), 15), d(2025, 12, 15));
        // the 31st in short months is their last day
        assert_eq!(cycle_start(d(2027, 2, 28), 31), d(2027, 2, 28));
        assert_eq!(cycle_start(d(2027, 2, 27), 31), d(2027, 1, 31));
        assert_eq!(cycle_start(d(2028, 2, 29), 30), d(2028, 2, 29));
        assert_eq!(cycle_start(d(2027, 3, 30), 30), d(2027, 3, 30));
        assert_eq!(next_cycle(d(2027, 1, 31), 31), d(2027, 2, 28));
        assert_eq!(next_cycle(d(2027, 2, 28), 31), d(2027, 3, 31));
        assert_eq!(next_cycle(d(2026, 12, 15), 15), d(2027, 1, 15));
    }

    #[test]
    fn a_new_reset_day_keeps_usage() {
        let dir = std::env::temp_dir().join(format!("tt-q-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let q = Quotas::load(&dir, BTreeMap::new());
        let a = q.get("k");
        a.charge(5_000);
        q.tick();
        for day in [1, 31, 15, 2] {
            q.set_configs(BTreeMap::from([("k".to_string(), BudgetConfig { limit_bytes: Some(1_000_000), reset_day: day })]));
            q.save(false).unwrap();
            let reopened = Quotas::load(&dir, BTreeMap::from([("k".into(), BudgetConfig { limit_bytes: Some(1_000_000), reset_day: day })]));
            reopened.tick();
            assert!(reopened.get("k").used() >= 5_000, "reset day {day}");
            assert_eq!(a.used(), 5_000, "reset day {day}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn charge_cuts_at_the_limit() {
        let a = Allowance::new("k", Weak::new());
        a.set_limit(Some(1000));
        a.charge(999);
        assert!(a.allowed());
        a.charge(1);
        assert!(!a.allowed());
        // raising the limit lets it through again, without touching usage
        a.set_limit(Some(5000));
        assert!(a.allowed());
        assert_eq!(a.used(), 1000);
        a.set_limit(None);
        assert!(a.allowed() && !a.metered());
    }

    #[test]
    fn metered_io_extends_the_saved_margin_before_crossing_it() {
        let dir = std::env::temp_dir().join(format!("tt-q-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let budget = BudgetConfig { limit_bytes: Some(200_000_000), reset_day: 1 };
        let q = Quotas::load(&dir, BTreeMap::from([("phone".into(), budget)]));
        let a = q.get("phone");
        assert!(Allowance::account(Some(&a), 1, || ((), 0)).is_some(), "the first packet goes out right away");
        assert!(q.path.exists());
        for _ in 0..5 {
            q.tick();
            let n = 8_000_000;
            assert_eq!(Allowance::account(Some(&a), n, || {
                let saved: Ledger = crate::store::read_json(&q.path).unwrap();
                assert!(saved.entries["phone"].used >= a.used() + n);
                (n, n)
            }), Some(n));
        }
        q.save(true).unwrap();
        assert_eq!(Allowance::account(Some(&a), 1, || ((), 1)), None);
        let saved: Ledger = crate::store::read_json(&q.path).unwrap();
        assert_eq!(saved.entries["phone"].used, 40_000_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_usage_needs_confirmation() {
        let dir = std::env::temp_dir().join(format!("tt-q-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("usage.json"), b"broken").unwrap();
        std::fs::write(dir.join("usage.json.bak"),
            br#"{"version":1,"entries":{"phone":{"cycle":null,"used":200}}}"#).unwrap();
        let configs = BTreeMap::from([("phone".into(), BudgetConfig { limit_bytes: Some(1_000), reset_day: 1 })]);
        let q = Quotas::load(&dir, configs);
        assert!(q.get("phone").broken());
        assert!(!q.get("phone").allowed());
        assert!(q.get("wifi").allowed());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_usage_stays_blocked_across_saves_until_each_reset() {
        let dir = std::env::temp_dir().join(format!("tt-q-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("usage.json"), "invalid ledger").unwrap();
        let budget = BudgetConfig { limit_bytes: Some(100_000_000), reset_day: 1 };
        let configs = BTreeMap::from([("phone".into(), budget.clone()), ("wifi".into(), budget)]);
        let q = Quotas::load(&dir, configs.clone());
        assert!(!q.get("phone").allowed());
        q.save(true).unwrap();

        let q = Quotas::load(&dir, configs.clone());
        assert!(!q.get("phone").allowed());
        assert!(!q.get("wifi").allowed());
        q.reset_usage("phone", 0).unwrap();
        q.save(true).unwrap();

        let q = Quotas::load(&dir, configs);
        assert!(q.get("phone").allowed());
        assert!(!q.get("wifi").allowed());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
