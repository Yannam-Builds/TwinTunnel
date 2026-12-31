//! The lock behind "only these networks". Routes decide where traffic goes, but a VPN with routes
//! of its own, or a program that picks an adapter itself, can still get past them. So Windows'
//! firewall engine (WFP, no driver needed) also refuses these programs any connection that isn't
//! inside our adapter, on this PC, or on the local network when its filters are installed.
//!
//! The session is "dynamic": Windows drops the filters by itself when TwinTunnel ends, however it
//! ends, so nothing can stay blocked behind it.

use super::{normal, AppRule, Image, Protection, Table};
use std::collections::BTreeMap;
use std::sync::Mutex;

const MAX_FOLDER_MEMBERS: usize = 256;

#[derive(Default)]
struct Guard {
    engine: Option<os::Engine>,
    adapter: u64,
    /// Compared executable path -> the selected path itself.
    files: BTreeMap<String, String>,
    /// A failed transaction leaves old filters in place. Do not attest to the new policy.
    committed: bool,
    exact: Vec<AppRule>,
    table: Table,
    folder_members: BTreeMap<String, Image>,
    warning: Option<String>,
    missing: BTreeMap<String, String>,
}

static GUARD: Mutex<Option<Guard>> = Mutex::new(None);
static WARNING: Mutex<Option<String>> = Mutex::new(None);

/// Locks these programs to our adapter (by its LUID). It stays while routing restarts, so there's
/// no gap; an empty list opens everything again.
pub fn set(adapter: u64, rules: &[AppRule]) {
    let mut g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    if !rules.iter().any(|r| r.enabled && !r.fallback) {
        *g = None;
        *WARNING.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return;
    }
    let g = g.get_or_insert_default();
    g.exact = rules.iter().filter(|r| r.enabled && !r.fallback && !r.folder).cloned().collect();
    g.table = Table::new(rules);
    let table = &g.table;
    g.folder_members.retain(|_, image| strict_folder(table, image));
    g.refresh(adapter);
}

/// Close the dynamic firewall session and report Windows' result, when one existed.
pub fn release() -> Option<bool> {
    let mut current = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let mut guard = current.take();
    let closed = guard.as_mut().and_then(|guard| guard.engine.as_mut()).map(os::Engine::release);
    *WARNING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    closed
}

fn strict_folder(table: &Table, image: &Image) -> bool {
    table.find(image).is_some_and(|rule| rule.folder && !rule.fallback)
}

/// Add only known running folder members. Unknown future files have no WFP identity yet.
pub fn observe(images: impl IntoIterator<Item = Image>) {
    let mut g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let Some(g) = g.as_mut() else { return };
    let mut added = false;
    for image in images {
        if g.folder_members.len() >= MAX_FOLDER_MEMBERS {
            break;
        }
        if strict_folder(&g.table, &image) {
            if let Some(path) = image.resolved.clone() {
                use std::collections::btree_map::Entry;
                if let Entry::Vacant(slot) = g.folder_members.entry(path) {
                    slot.insert(image);
                    added = true;
                }
            }
        }
    }
    if added {
        g.refresh(g.adapter);
    }
}

/// Periodically give active members priority if the bounded set fills up.
pub fn discover(images: Vec<Image>) {
    let mut g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let Some(g) = g.as_mut().filter(|g| g.table.has_strict_folders()) else { return };
    let mut active = BTreeMap::new();
    for image in images {
        if active.len() >= MAX_FOLDER_MEMBERS {
            break;
        }
        if strict_folder(&g.table, &image) {
            if let Some(path) = image.resolved.clone() {
                active.insert(path, image);
            }
        }
    }
    for (path, image) in std::mem::take(&mut g.folder_members) {
        if active.len() >= MAX_FOLDER_MEMBERS {
            break;
        }
        active.entry(path).or_insert(image);
    }
    g.folder_members = active;
    g.refresh(g.adapter);
}

pub fn retry(adapter: u64) {
    let missing = GUARD.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|g| g.missing.clone());
    let Some(mut found) = missing else { return };
    found.retain(|_, file| !matches!(std::path::Path::new(file).try_exists(), Ok(false)));
    if let Some(g) = GUARD.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        g.missing.retain(|path, _| !found.contains_key(path));
        g.refresh(adapter);
    }
}

pub fn warning() -> Option<String> {
    WARNING.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// One non-blocking snapshot for the whole page. A pending refresh may take seconds.
pub(crate) fn protection(rules: &[AppRule], running: bool, pending: bool) -> Vec<Protection> {
    let guard = GUARD.try_lock();
    let busy = matches!(&guard, Err(std::sync::TryLockError::WouldBlock));
    let current = guard.as_ref().ok().and_then(|g| g.as_ref());
    rules.iter().map(|r| status(r, current, running, pending || busy)).collect()
}

fn status(rule: &AppRule, current: Option<&Guard>, running: bool, pending: bool) -> Protection {
    use Protection::*;
    if !rule.enabled { return Disabled; }
    if pending { return Requested; }
    if !running { return Unavailable; }
    if rule.fallback { return if rule.folder { BestEffort } else { Fallback }; }
    let Some(g) = current else { return Unavailable };
    if !g.committed || g.adapter == 0 { return Unavailable; }
    if rule.folder {
        return if g.table.folders.iter().any(|(_, selected)| selected == rule) { BestEffort } else { Unavailable };
    }
    let path = normal(&rule.path);
    if g.table.find_exact(&path) != Some(rule) { return Requested; }
    if g.files.contains_key(&path) && !g.missing.contains_key(&path) { Protected } else { Unavailable }
}

impl Guard {
    fn refresh(&mut self, adapter: u64) {
        let want: BTreeMap<String, String> = self.exact.iter().map(|r| (normal(&r.path), r.path.clone()))
            .chain(self.folder_members.keys().map(|path| (path.clone(), path.clone())))
            .collect();
        self.missing.retain(|path, _| want.contains_key(path));
        if want.iter().filter(|(path, _)| !self.missing.contains_key(*path)).eq(self.files.iter()) && adapter == self.adapter && self.warning.is_none() {
            return;
        }
        let result = (|| {
            if self.engine.is_none() {
                self.engine = Some(os::Engine::open()?);
            }
            let (applied, warning) = self.engine.as_mut().unwrap().apply(adapter, want.clone(), &self.missing)?;
            if warning.is_none() {
                self.missing.extend(want.into_iter().filter(|(path, _)| !applied.contains_key(path)));
            }
            self.files = applied;
            Ok::<_, anyhow::Error>(warning)
        })();
        self.committed = result.is_ok();
        self.warning = match result {
            Ok(warning) => {
                self.adapter = adapter;
                warning
            },
            Err(e) => Some(format!("{e:#}")),
        };
        *WARNING.lock().unwrap_or_else(|e| e.into_inner()) = self.warning.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Protection::*;

    fn rule() -> AppRule {
        AppRule {
            id: "synthetic".into(), name: "Synthetic".into(), path: "test.exe".into(),
            networks: vec!["a".into()], folder: false, fallback: false, children: false, enabled: true,
        }
    }

    #[test]
    fn protected_requires_a_committed_filter_for_this_rule_and_a_live_adapter() {
        let r = rule();
        let path = normal(&r.path);
        let mut g = Guard { adapter: 7, committed: true, ..Guard::default() };
        g.table.exact.push((path.clone(), r.clone()));
        assert_eq!(status(&r, None, true, false), Unavailable);
        assert_eq!(status(&r, Some(&g), true, false), Unavailable);
        g.files.insert(path.clone(), r.path.clone());
        assert_eq!(status(&r, Some(&g), true, false), Protected);
        assert_eq!(status(&r, Some(&g), true, true), Requested);
        assert_eq!(status(&r, Some(&g), false, false), Unavailable);
        let changed = AppRule { networks: vec!["b".into()], ..r.clone() };
        assert_eq!(status(&changed, Some(&g), true, false), Requested);
        g.missing.insert(path, r.path.clone());
        assert_eq!(status(&r, Some(&g), true, false), Unavailable);
        g.missing.clear();
        g.committed = false;
        assert_eq!(status(&r, Some(&g), true, false), Unavailable);
        g.committed = true;
        g.adapter = 0;
        assert_eq!(status(&r, Some(&g), true, false), Unavailable);
    }

    #[test]
    fn folders_fallback_and_disabled_rules_never_claim_strict_protection() {
        let mut g = Guard { adapter: 7, committed: true, ..Guard::default() };
        let folder = AppRule { folder: true, ..rule() };
        assert_eq!(status(&folder, Some(&g), true, false), Unavailable);
        g.table.folders.push((normal(&folder.path), folder.clone()));
        assert_eq!(status(&folder, Some(&g), true, false), BestEffort);
        assert_eq!(status(&AppRule { fallback: true, ..rule() }, None, true, false), Fallback);
        assert_eq!(status(&AppRule { enabled: false, ..rule() }, None, false, true), Disabled);
        assert_eq!(serde_json::to_value(BestEffort).unwrap(), "best_effort");
    }
}

#[cfg(windows)]
mod os {
    use anyhow::{ensure, Result};
    use windows_sys::core::GUID;
    use std::collections::BTreeMap;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, FWP_E_FILTER_NOT_FOUND, HANDLE};
    use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;

    const SUBLAYER: GUID = GUID::from_u128(0x7c1f3a52_6b0e_4d8e_9a55_2f6d1b7e9c41);

    pub struct Engine {
        handle: HANDLE,
        filters: BTreeMap<String, (u64, Vec<u64>)>,
    }
    // SAFETY: an engine handle may be used from any thread, and it's only used under GUARD's lock
    unsafe impl Send for Engine {}

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    impl Engine {
        pub fn open() -> Result<Engine> {
            let mut name = wide("TwinTunnel");
            // SAFETY: zeroed structs are these APIs' defaults; the strings outlive the calls, which copy them
            unsafe {
                let mut session: FWPM_SESSION0 = std::mem::zeroed();
                session.flags = FWPM_SESSION_FLAG_DYNAMIC;
                session.displayData.name = name.as_mut_ptr();
                session.txnWaitTimeoutInMSec = 5000;
                let mut handle = std::ptr::null_mut();
                let rc = FwpmEngineOpen0(std::ptr::null(), 10, std::ptr::null(), &session, &mut handle);
                ensure!(rc == 0, "Windows' firewall engine isn't available (error {rc:#x})");
                let e = Engine { handle, filters: BTreeMap::new() };
                let mut layer: FWPM_SUBLAYER0 = std::mem::zeroed();
                layer.subLayerKey = SUBLAYER;
                layer.displayData.name = name.as_mut_ptr();
                layer.weight = 0x8000;
                let rc = FwpmSubLayerAdd0(handle, &layer, std::ptr::null_mut());
                ensure!(rc == 0, "Windows' firewall engine refused a filter (error {rc:#x})");
                Ok(e)
            }
        }

        /// Changes filters in one transaction so protection stays in place.
        pub fn apply(&mut self, adapter: u64, mut files: BTreeMap<String, String>, missing: &BTreeMap<String, String>) -> Result<(BTreeMap<String, String>, Option<String>)> {
            // SAFETY: the engine handle is ours; every transaction is committed or aborted
            unsafe {
                let rc = FwpmTransactionBegin0(self.handle, 0);
                ensure!(rc == 0, "Windows' firewall engine is busy (error {rc:#x})");
                let result = (|| {
                    let mut filters = self.filters.clone();
                    let mut warning = None;
                    for (path, file) in &files {
                        if missing.contains_key(path) || filters.get(path).is_some_and(|(on, _)| *on == adapter) {
                            continue;
                        }
                        let mut added = vec![];
                        if let Some(error) = self.lock(adapter, file, &mut added)? {
                            warning = Some(error);
                        }
                        if !added.is_empty() {
                            filters.insert(path.clone(), (adapter, added));
                        }
                    }
                    for (path, old) in &self.filters {
                        if !files.contains_key(path) || filters.get(path).is_some_and(|now| now.0 != old.0) {
                            for &id in &old.1 {
                                let rc = FwpmFilterDeleteById0(self.handle, id);
                                ensure!(rc == 0 || rc == FWP_E_FILTER_NOT_FOUND as u32, "Windows couldn't remove a firewall filter (error {rc:#x})");
                            }
                            if !files.contains_key(path) {
                                filters.remove(path);
                            }
                        }
                    }
                    let rc = FwpmTransactionCommit0(self.handle);
                    ensure!(rc == 0, "Windows' firewall engine refused the filters (error {rc:#x})");
                    Ok((filters, warning))
                })();
                match result {
                    Ok((filters, warning)) => {
                        self.filters = filters;
                        files.retain(|path, _| self.filters.get(path).is_some_and(|(on, _)| *on == adapter));
                        Ok((files, warning))
                    }
                    Err(e) => {
                        FwpmTransactionAbort0(self.handle);
                        Err(e)
                    }
                }
            }
        }

        /// SAFETY: inside a transaction of ours.
        unsafe fn lock(&self, mut adapter: u64, file: &str, added: &mut Vec<u64>) -> Result<Option<String>> {
            let path = wide(file);
            let mut app: *mut FWP_BYTE_BLOB = std::ptr::null_mut();
            // SAFETY: a NUL-terminated path; the blob is freed below
            let rc = unsafe { FwpmGetAppIdFromFileName0(path.as_ptr(), &mut app) };
            if rc != 0 {
                let code = if rc >> 16 == 0x8007 { rc & 0xffff } else { rc };
                return Ok((!matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND))
                    .then(|| format!("Windows couldn't identify {file} (error {rc:#x})")));
            }
            if app.is_null() {
                return Ok(Some(format!("Windows didn't return a firewall identity for {file}")));
            }
            let cond = |field: GUID, kind: FWP_DATA_TYPE, value: FWP_CONDITION_VALUE0_0, how: FWP_MATCH_TYPE| FWPM_FILTER_CONDITION0 { fieldKey: field, matchType: how, conditionValue: FWP_CONDITION_VALUE0 { r#type: kind, Anonymous: value } };
            let v4 = |a: [u8; 4], bits: u32| FWP_V4_ADDR_AND_MASK { addr: u32::from_be_bytes(a), mask: !0u32 << (32 - bits) };
            let v6 = |first: u8, second: u8, bits: u8| {
                let mut addr = [0u8; 16];
                (addr[0], addr[1]) = (first, second);
                FWP_V6_ADDR_AND_MASK { addr, prefixLength: bits }
            };
            // the same places that are never routed (owner::local_net)
            let mut near4 = [v4([10, 0, 0, 0], 8), v4([172, 16, 0, 0], 12), v4([192, 168, 0, 0], 16), v4([169, 254, 0, 0], 16), v4([224, 0, 0, 0], 4), v4([255, 255, 255, 255], 32)];
            let mut near6 = [v6(0xfe, 0x80, 10), v6(0xfc, 0, 7), v6(0xff, 0, 8)];
            let (ping4, ping6) = (1u8, 58u8);
            let r = (|| {
                for (layer, six) in [(FWPM_LAYER_ALE_AUTH_CONNECT_V4, false), (FWPM_LAYER_ALE_AUTH_CONNECT_V6, true), (FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4, false), (FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6, true)] {
                    let who = || cond(FWPM_CONDITION_ALE_APP_ID, FWP_BYTE_BLOB_TYPE, FWP_CONDITION_VALUE0_0 { byteBlob: app }, FWP_MATCH_EQUAL);
                    // anything else: no
                    self.add(layer, 1, FWP_ACTION_BLOCK, vec![who()], added)?;
                    // several addresses for the same field mean "any of these"
                    let mut near = vec![who()];
                    if six {
                        near.extend(near6.iter_mut().map(|a| cond(FWPM_CONDITION_IP_REMOTE_ADDRESS, FWP_V6_ADDR_MASK, FWP_CONDITION_VALUE0_0 { v6AddrMask: a }, FWP_MATCH_EQUAL)));
                    } else {
                        near.extend(near4.iter_mut().map(|a| cond(FWPM_CONDITION_IP_REMOTE_ADDRESS, FWP_V4_ADDR_MASK, FWP_CONDITION_VALUE0_0 { v4AddrMask: a }, FWP_MATCH_EQUAL)));
                    }
                    self.add(layer, 10, FWP_ACTION_PERMIT, near, added)?;
                    self.add(layer, 11, FWP_ACTION_PERMIT, vec![who(), cond(FWPM_CONDITION_FLAGS, FWP_UINT32, FWP_CONDITION_VALUE0_0 { uint32: FWP_CONDITION_FLAG_IS_LOOPBACK }, FWP_MATCH_FLAGS_ALL_SET)], added)?;
                    // a ping carries no program with it once it's inside our adapter, so it's stopped here
                    let ping = cond(FWPM_CONDITION_IP_PROTOCOL, FWP_UINT8, FWP_CONDITION_VALUE0_0 { uint8: if six { ping6 } else { ping4 } }, FWP_MATCH_EQUAL);
                    self.add(layer, 9, FWP_ACTION_BLOCK, vec![who(), ping], added)?;
                    if adapter != 0 {
                        self.add(layer, 8, FWP_ACTION_PERMIT, vec![who(), cond(FWPM_CONDITION_IP_LOCAL_INTERFACE, FWP_UINT64, FWP_CONDITION_VALUE0_0 { uint64: &mut adapter }, FWP_MATCH_EQUAL)], added)?;
                    }
                }
                Ok(None)
            })();
            // SAFETY: allocated by FwpmGetAppIdFromFileName0
            unsafe { FwpmFreeMemory0(&mut app as *mut _ as *mut *mut core::ffi::c_void) };
            r
        }

        pub fn release(&mut self) -> bool {
            if self.handle.is_null() { return true; }
            // SAFETY: the engine owns the handle for the dynamic session.
            let closed = unsafe { FwpmEngineClose0(self.handle) } == 0;
            if closed { self.handle = std::ptr::null_mut(); }
            closed
        }

        fn add(&self, layer: GUID, weight: u8, action: FWP_ACTION_TYPE, mut conditions: Vec<FWPM_FILTER_CONDITION0>, added: &mut Vec<u64>) -> Result<()> {
            let mut name = wide("TwinTunnel: keep a program on its networks");
            // SAFETY: everything pointed at outlives the call, which copies it
            unsafe {
                let mut f: FWPM_FILTER0 = std::mem::zeroed();
                f.displayData.name = name.as_mut_ptr();
                f.layerKey = layer;
                f.subLayerKey = SUBLAYER;
                f.weight = FWP_VALUE0 { r#type: FWP_UINT8, Anonymous: FWP_VALUE0_0 { uint8: weight } };
                f.numFilterConditions = conditions.len() as u32;
                f.filterCondition = conditions.as_mut_ptr();
                f.action.r#type = action;
                let mut id = 0;
                let rc = FwpmFilterAdd0(self.handle, &f, std::ptr::null_mut(), &mut id);
                ensure!(rc == 0, "Windows' firewall engine refused a filter (error {rc:#x})");
                added.push(id);
            }
            Ok(())
        }
    }

    impl Drop for Engine {
        fn drop(&mut self) {
            self.release();
        }
    }
}

#[cfg(not(windows))]
mod os {
    use std::collections::BTreeMap;
    pub struct Engine;
    impl Engine {
        pub fn release(&mut self) -> bool { true }

        pub fn open() -> anyhow::Result<Engine> {
            Ok(Engine)
        }
        pub fn apply(&mut self, _: u64, _: BTreeMap<String, String>, _: &BTreeMap<String, String>) -> anyhow::Result<(BTreeMap<String, String>, Option<String>)> {
            Ok((BTreeMap::new(), None))
        }
    }
}
