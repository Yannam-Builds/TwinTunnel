//! Downloads: HTTP(S) files split into chunks across the chosen networks, and torrents whose
//! peers spread across the tunnels.

mod extra;
mod fetch;
mod moves;
mod http;
mod torrent;
pub mod udp_tracker;
pub use extra::Extra;
pub(crate) use http::available_name;

pub(crate) const MAX_TORRENT_BYTES: usize = 32 * 1024 * 1024;

pub(crate) fn valid_download_name(name: &str) -> bool {
    http::valid_name(name)
}

use crate::engine::Engine;
use anyhow::{anyhow, bail, Context, Result};
use std::path::Path;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Http,
    Torrent,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Queued,
    Running,
    /// View only. The durable stop intent is Paused (or Done for a finished torrent).
    #[serde(skip_deserializing)]
    Stopping,
    Paused,
    /// Torrent finished and still sharing with other peers.
    Seeding,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Hold {
    Files,
    Folder,
}

/// What is saved to downloads.json.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Record {
    pub id: String,
    pub kind: Kind,
    /// URL, magnet link, or path of a .torrent file.
    pub source: String,
    pub name: String,
    pub dir: String,
    pub total: Option<u64>,
    pub status: Status,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<Hold>,
    /// Networks chosen for this download (link ids); empty = every usable network.
    pub networks: Vec<String>,
    pub added: i64,
    // HTTP only
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub chunk_size: u64,
    #[serde(default)]
    pub chunks_done: Vec<bool>,
    #[serde(default)]
    pub http_finished: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) http_publication: Option<http::Publication>,
    #[serde(default)]
    pub ranges: bool,
    // torrent only
    #[serde(default)]
    pub info_hash: Option<String>,
    /// Per file: 0 skip, 1 normal, 2 high, 3 maximum. Higher downloads first.
    #[serde(default)]
    pub file_prio: Vec<u8>,
    /// This torrent's own speed limits, bytes per second (0 = no limit).
    #[serde(default)]
    pub down_limit: u64,
    #[serde(default)]
    pub up_limit: u64,
    /// None = the global setting; a negative number = share forever.
    #[serde(default)]
    pub ratio_limit: Option<f64>,
    /// Bytes uploaded to other peers, over every session.
    #[serde(default)]
    pub uploaded: u64,
    /// Cookies and referrer from the browser that sent this download (memory only).
    #[serde(skip)]
    pub extra: Option<std::sync::Arc<Extra>>,
    /// Why a queued download isn't running yet (None = waiting for a free slot).
    #[serde(default)]
    pub wait: Option<Wait>,
    /// Failed attempts in a row that made no progress (retries stop after MAX_ATTEMPTS).
    #[serde(default)]
    pub attempts: u32,
    /// The server's strong validator and length when the download began: how a replacement link
    /// is recognised as the same file.
    #[serde(default)]
    pub etag: Option<String>,
    /// SHA-256 the user expects (hex): checked when the file is complete.
    #[serde(default)]
    pub sha256: Option<String>,
    /// The server refused the link (expired or not allowed): it needs a new one.
    #[serde(default)]
    pub needs_link: bool,
    /// Started by hand ("Start now"): runs outside the download window.
    #[serde(default)]
    pub ignore_schedule: bool,
    #[serde(default)]
    pub torrent_destination: Option<PathBuf>,
    #[serde(default)]
    pub contribution: HashMap<String, u64>,
    /// The folder a move is heading for, saved before it starts: a move cut short is finished or
    /// undone at the next start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving_to: Option<String>,
}

impl Record {
    pub(crate) fn recover_http_publication(&mut self) {
        if self.kind != Kind::Http { return; }
        if let Some(pending) = &self.http_publication {
            let folder = Path::new(&self.dir);
            if valid_download_name(&pending.name) && pending.matches(&folder.join(&pending.name)) {
                self.name = pending.name.clone();
                self.total = Some(pending.total);
                self.http_finished = true;
                self.http_publication = None;
            } else if pending.matches(&http::part_path(&folder.join(&self.name))) {
                return;
            }
        }
        if http::finished(self) {
            self.status = Status::Done;
            self.wait = None;
            self.error = None;
        } else if self.http_finished || self.http_publication.is_some() {
            self.status = Status::Paused;
            self.wait = None;
            self.error = Some("The finished download file is missing. Check the download folder".into());
        }
    }

    fn restore_hold(&mut self) {
        if self.kind == Kind::Http && self.status == Status::Paused && self.hold.is_none()
            && self.error.as_deref() == Some("Choose a folder, or press play to save it in the usual one.")
        {
            self.hold = Some(Hold::Folder);
            self.error = None;
        }
    }
}

/// Why a queued download is waiting.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Wait {
    /// none of its networks can carry traffic
    Network,
    /// its networks reached their data limits
    Quota,
    /// outside the download window
    Schedule,
    /// trying again after a failure
    Retry,
}

/// Retries in a row without progress before a download is marked failed.
pub const MAX_ATTEMPTS: u32 = 8;

const MISSING_NETWORKS: &str = "One or more selected networks no longer exist. Choose networks for this download";
const OLD_TORRENT_NETWORK_ERROR: &str = "Torrents use all networks. Press Resume to continue that way.";

/// Downloads that failed because of the link itself, not the network.
#[derive(Debug)]
pub struct LinkRefused(pub String);
impl std::fmt::Display for LinkRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for LinkRefused {}

/// No network this download may use can carry traffic now.
#[derive(Debug)]
pub struct NoRoute(pub Wait);
impl std::fmt::Display for NoRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0 == Wait::Quota { "its networks reached their data limits" } else { "none of its networks is up" })
    }
}
impl std::error::Error for NoRoute {}

/// Hides the query of every http(s) URL in a message (signed links carry their tokens there).
pub fn redact(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len());
    let mut rest = msg;
    while let Some(i) = rest.find("http://").into_iter().chain(rest.find("https://")).min() {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail.find(|c: char| c.is_whitespace() || c == ')' || c == '"' || c == '\'' || c == '>').unwrap_or(tail.len());
        let url = &tail[..end];
        match url.find(['?', '#']) {
            Some(q) => {
                out.push_str(&url[..q]);
                out.push_str("?…");
            }
            None => out.push_str(url),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PauseReason { Manual, PauseAll, LowDisk }

pub struct Item {
    /// Process-local only. Correlate transitions without logging a persistent identifier.
    diagnostic_number: u64,
    pub rec: RwLock<Record>,
    pub done: AtomicU64,
    pub rate: AtomicU64,
    pub peers: AtomicU64,
    pub up_rate: AtomicU64,
    /// librqbit's upload counter when last read (it restarts from 0 when the torrent restarts).
    up_seen: AtomicU64,
    /// Bytes each network delivered (link id -> bytes).
    pub per_link: Mutex<HashMap<String, u64>>,
    cancel: Mutex<Option<CancellationToken>>,
    worker: std::sync::atomic::AtomicBool,
    /// A seeding torrent outlives its download worker.
    announcer: Mutex<Option<tokio::task::JoinHandle<()>>>,
    operation: tokio::sync::Mutex<()>,
    pub http_limit: crate::rate_limit::Bucket,
    last_done: AtomicU64,
    /// When a download waiting to retry may try again.
    retry_at: Mutex<Option<std::time::Instant>>,
}

impl Item {
    fn new(rec: Record) -> Arc<Item> {
        let done = match rec.kind {
            Kind::Http if rec.status == Status::Done || rec.http_finished => rec.total.unwrap_or(0),
            Kind::Http => {
                let total = rec.total.unwrap_or(u64::MAX);
                rec.chunks_done.iter().enumerate().filter(|(_, done)| **done).fold(0u64, |done, (i, _)| {
                    let start = (i as u64).saturating_mul(rec.chunk_size);
                    done.saturating_add(rec.chunk_size.min(total.saturating_sub(start)))
                })
            }
            Kind::Torrent => 0,
        };
        let contribution = rec.contribution.clone();
        let http_limit = crate::rate_limit::Bucket::default();
        http_limit.set_rate(rec.down_limit);
        static NEXT_NUMBER: AtomicU64 = AtomicU64::new(1);
        Arc::new(Item {
            diagnostic_number: NEXT_NUMBER.fetch_add(1, Ordering::Relaxed),
            rec: RwLock::new(rec),
            done: AtomicU64::new(done),
            rate: AtomicU64::new(0),
            peers: AtomicU64::new(0),
            up_rate: AtomicU64::new(0),
            up_seen: AtomicU64::new(0),
            per_link: Mutex::new(contribution),
            cancel: Mutex::new(None),
            worker: false.into(),
            announcer: Default::default(),
            operation: Default::default(),
            http_limit,
            last_done: AtomicU64::new(done),
            retry_at: Mutex::new(None),
        })
    }

    pub fn id(&self) -> String {
        self.rec.read().unwrap().id.clone()
    }

    fn set_status(&self, s: Status, error: Option<String>) {
        let mut r = self.rec.write().unwrap();
        r.status = s;
        r.error = error;
        if r.status != Status::Queued {
            r.wait = None;
        }
    }

    fn set_waiting(&self, w: Option<Wait>, note: Option<String>) {
        let mut r = self.rec.write().unwrap();
        r.status = Status::Queued;
        r.wait = w;
        r.error = note;
    }

    pub fn credit(&self, link: &str, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
        *self.per_link.lock().unwrap().entry(link.to_string()).or_default() += n;
    }

    /// Takes back bytes that didn't end up in the file.
    fn uncredit(&self, link: &str, n: u64) {
        let _ = self.done.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| Some(v.saturating_sub(n)));
        if let Some(v) = self.per_link.lock().unwrap().get_mut(link) {
            *v = v.saturating_sub(n);
        }
    }

    /// Called under the record write lock, including the final sample as a run stops.
    fn account_upload(&self, r: &mut Record, current: u64) -> u64 {
        let seen = self.up_seen.swap(current, Ordering::Relaxed);
        let delta = current.checked_sub(seen).unwrap_or(current);
        r.uploaded = r.uploaded.saturating_add(delta);
        delta
    }

    fn announcing(&self) -> bool {
        self.announcer.lock().unwrap().as_ref().is_some_and(|job| !job.is_finished())
    }

    /// Waits for a stopped download's workers to let go of its files.
    async fn idle(&self, up_to: Duration) -> bool {
        tokio::time::timeout(up_to, async {
            while self.worker.load(Ordering::Acquire)
                || (self.announcing() && self.rec.read().unwrap().status != Status::Seeding)
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .is_ok()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct View {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub source: String,
    pub dir: String,
    pub status: Status,
    pub error: Option<String>,
    pub hold: Option<Hold>,
    pub total: Option<u64>,
    pub done: u64,
    pub rate: u64,
    pub peers: u64,
    pub eta_sec: Option<u64>,
    pub networks: Vec<String>,
    pub per_link: HashMap<String, u64>,
    pub ranges: bool,
    pub added: i64,
    pub up_rate: u64,
    pub uploaded: u64,
    pub ratio: f64,
    pub down_limit: u64,
    pub up_limit: u64,
    pub ratio_limit: Option<f64>,
    /// Place in the waiting line (1 = next), for queued downloads.
    pub queue_pos: Option<usize>,
    pub wait: Option<Wait>,
    /// Seconds until the next try, for downloads waiting to retry.
    pub retry_in: Option<u64>,
    pub attempts: u32,
    pub needs_link: bool,
    pub sha256: Option<String>,
    pub checksum_failed: bool,
    pub ratio_reached: bool,
}

pub struct Downloads {
    pub engine: Arc<Engine>,
    /// Slow mode's limit for link downloads (0 = off), shared by all of them.
    pub slow: crate::rate_limit::Bucket,
    pub temporary_limit: Mutex<Option<(std::time::Instant, u64)>>,
    checking_disk: std::sync::atomic::AtomicBool,
    items: RwLock<Vec<Arc<Item>>>,
    torrents: torrent::Torrents,
    save_lock: Mutex<Option<Vec<Record>>>,
    stopping: std::sync::atomic::AtomicBool,
    /// Torrents "pause all" stopped sharing, for "resume all".
    hushed: Mutex<HashSet<String>>,
}

impl Downloads {
    /// Torrent peer counts for the diagnostics log (None before any torrent ran).
    pub fn torrent_diag(&self) -> Option<String> {
        self.torrents.diag()
    }

    pub async fn start(engine: Arc<Engine>) -> Result<Arc<Downloads>> {
        let saved: Option<Vec<Record>> = crate::store::read_json_checked(&engine.dir.join("downloads.json"))?;
        let mut records = saved.clone().unwrap_or_default();
        let held = engine.frozen.load(Ordering::SeqCst);
        for r in &mut records {
            if !held && r.moving_to.is_some() { moves::settle(r); }
            r.restore_hold();
            if !held { r.recover_http_publication(); }
            let old_network_error = r.kind == Kind::Torrent && r.error.as_deref() == Some(OLD_TORRENT_NETWORK_ERROR);
            let missing_torrent_networks = r.kind == Kind::Torrent && !network_selection_exists(&engine, &r.networks);
            if old_network_error || missing_torrent_networks && matches!(r.status, Status::Running | Status::Queued | Status::Seeding) {
                r.status = Status::Paused;
                r.wait = None;
                r.error = missing_torrent_networks.then(|| MISSING_NETWORKS.into());
                r.ignore_schedule = false;
            } else if r.status == Status::Running {
                r.status = Status::Queued;
                r.wait = None;
            }
        }
        let d = Arc::new(Downloads {
            slow: Default::default(),
            temporary_limit: Default::default(),
            checking_disk: false.into(),
            torrents: torrent::Torrents::new(engine.clone(), &records),
            engine,
            items: RwLock::new(records.into_iter().map(Item::new).collect()),
            save_lock: Mutex::new(saved),
            stopping: false.into(),
            hushed: Default::default(),
        });
        for item in d.items.read().unwrap().iter() {
            let r = item.rec.read().unwrap();
            if r.kind == Kind::Torrent {
                tracing::info!(job = item.diagnostic_number, to = ?r.status, reason = "restore", "torrent state");
            }
        }
        if !held {
            d.kick();
            let torrents: Vec<_> = d.items.read().unwrap().iter().filter(|i| {
                let r = i.rec.read().unwrap();
                r.kind == Kind::Torrent
            }).cloned().collect();
            if !torrents.is_empty() {
                let d2 = d.clone();
                tokio::spawn(async move {
                    if d2.torrents.ensure_session(&d2.default_dir()).await.is_err() { return; }
                    for item in torrents {
                        if !d2.stopping.load(Ordering::Acquire) && item.rec.read().unwrap().status == Status::Seeding {
                            d2.clone().run(item, false);
                        }
                    }
                });
            }
        }
        tokio::spawn(sampler(Arc::downgrade(&d)));
        Ok(d)
    }

    pub fn default_dir(&self) -> PathBuf {
        default_folder(&self.engine.dir, self.engine.settings().download_dir)
    }

    fn http_destination(&self, default_dir: &Path, name: &str) -> PathBuf {
        let settings = self.engine.settings();
        crate::folder_categories::destination(default_dir, name, settings.organize_downloads, &settings.download_categories)
    }

    /// Saves the list. One save at a time, so two can't interleave and lose a change.
    pub fn save(&self) {
        if let Err(e) = self.try_save() {
            tracing::error!("downloads not saved: {e:#}");
        }
    }

    pub(crate) async fn stop_for_shutdown(self: &Arc<Self>) {
        let items = {
            let _save = self.save_lock.lock().unwrap();
            self.stopping.store(true, Ordering::Release);
            let items = self.items.read().unwrap().clone();
            for item in &items {
                if item.rec.read().unwrap().kind == Kind::Torrent {
                    self.torrents.stop_sharing(item);
                } else if let Some(token) = item.cancel.lock().unwrap().as_ref() {
                    token.cancel();
                }
            }
            items
        };
        // Stop every route before waiting. A slow worker must not leave the seeders running.
        let drained = futures_util::future::join_all(items.iter().map(|item| async {
            let torrent = item.rec.read().unwrap().kind == Kind::Torrent;
            if torrent { self.torrents.wait_stopped(item).await } else { item.idle(Duration::from_secs(5)).await }
        })).await;
        tracing::info!(reason = "shutdown", pending = drained.iter().filter(|ok| !**ok).count(), "transfer shutdown");
        let downloads = self.clone();
        let _ = tokio::task::spawn_blocking(move || downloads.save()).await;
    }

    /// Waits for a save that's under way (see `Engine::freeze`).
    pub fn settle_saves(&self) {
        drop(self.save_lock.lock().unwrap());
    }

    pub(crate) fn try_save(&self) -> Result<()> {
        let mut saved = self.save_lock.lock().unwrap();
        let items = self.items.read().unwrap().clone();
        self.save_items(&items, &mut saved)
    }

    fn save_items(&self, items: &[Arc<Item>], saved: &mut Option<Vec<Record>>) -> Result<()> {
        if self.engine.frozen.load(Ordering::SeqCst) {
            return Ok(());
        }
        if saved.as_ref().is_some_and(|records| records.len() == items.len()
            && records.iter().zip(items).all(|(r, i)| r == &*i.rec.read().unwrap()))
        {
            return Ok(());
        }
        self.write_list(items.iter().map(|i| i.rec.read().unwrap().clone()).collect(), saved)
    }

    fn write_list(&self, records: Vec<Record>, saved: &mut Option<Vec<Record>>) -> Result<()> {
        if saved.as_ref() == Some(&records) { return Ok(()); }
        crate::store::write_atomic(&self.engine.dir.join("downloads.json"), &serde_json::to_vec_pretty(&records)?)
            .context("the download list couldn't be saved")?;
        *saved = Some(records);
        Ok(())
    }

    /// Commits a single record before changing what the live list shows.
    fn change_record(&self, item: &Arc<Item>, change: impl FnOnce(&mut Record, &[Arc<Item>]) -> Result<()>) -> Result<()> {
        let mut saved = self.save_lock.lock().unwrap();
        if self.engine.frozen.load(Ordering::SeqCst) { bail!("Restart TwinTunnel to load the restored settings"); }
        let items = self.items.read().unwrap().clone();
        let index = items.iter().position(|other| Arc::ptr_eq(other, item)).ok_or_else(|| anyhow!("Download no longer exists"))?;
        let mut records: Vec<_> = items.iter().map(|i| i.rec.read().unwrap().clone()).collect();
        let before = records[index].clone();
        let mut next = before.clone();
        change(&mut next, &items)?;
        records[index] = next.clone();
        self.write_list(records, &mut saved)?;
        let mut current = item.rec.write().unwrap();
        // Transfer progress can advance while the snapshot is written.
        if next.chunks_done == before.chunks_done {
            next.chunks_done = std::mem::take(&mut current.chunks_done);
        }
        if next.total == before.total { next.total = current.total; }
        if next.torrent_destination == before.torrent_destination {
            next.torrent_destination = current.torrent_destination.take();
        }
        next.uploaded = current.uploaded;
        *current = next;
        Ok(())
    }

    fn save_record_change(&self, item: &Arc<Item>, change: impl FnOnce(&mut Record)) -> Result<()> {
        self.change_record(item, |r, _| { change(r); Ok(()) })
    }

    pub fn list(&self) -> Vec<View> {
        let items = self.items.read().unwrap();
        let positions: HashMap<_, _> = self.queue_line(&items).iter().enumerate()
            .map(|(i, item)| (Arc::as_ptr(item), i + 1)).collect();
        items
            .iter()
            .map(|i| {
                let r = i.rec.read().unwrap();
                let done = i.done.load(Ordering::Relaxed);
                let rate = i.rate.load(Ordering::Relaxed);
                View {
                    id: r.id.clone(),
                    kind: r.kind,
                    name: r.name.clone(),
                    source: r.source.clone(),
                    dir: r.dir.clone(),
                    status: if self.torrents.stopping(i, &r) { Status::Stopping } else { r.status.clone() },
                    error: r.error.clone(),
                    hold: r.hold,
                    total: r.total,
                    done,
                    rate,
                    peers: i.peers.load(Ordering::Relaxed),
                    eta_sec: match (r.total, rate) {
                        (Some(t), r) if r > 0 && t > done => Some((t - done) / r),
                        _ => None,
                    },
                    networks: r.networks.clone(),
                    per_link: i.per_link.lock().unwrap().clone(),
                    ranges: r.ranges,
                    added: r.added,
                    up_rate: i.up_rate.load(Ordering::Relaxed),
                    uploaded: r.uploaded,
                    ratio: match r.total {
                        Some(t) if t > 0 => r.uploaded as f64 / t as f64,
                        _ => 0.0,
                    },
                    down_limit: r.down_limit,
                    up_limit: r.up_limit,
                    ratio_limit: r.ratio_limit,
                    queue_pos: positions.get(&Arc::as_ptr(i)).copied(),
                    wait: r.wait,
                    retry_in: (r.wait == Some(Wait::Retry))
                        .then(|| i.retry_at.lock().unwrap().map(|t| t.saturating_duration_since(std::time::Instant::now()).as_secs()))
                        .flatten(),
                    attempts: r.attempts,
                    needs_link: r.needs_link && !http::checksum_failed(&r),
                    sha256: r.sha256.clone(),
                    checksum_failed: http::checksum_failed(&r),
                    ratio_reached: r.kind == Kind::Torrent && self.record_ratio_reached(&r),
                }
            })
            .collect()
    }

    fn item(&self, id: &str) -> Result<Arc<Item>> {
        self.items.read().unwrap().iter().find(|i| i.id() == id).cloned().ok_or_else(|| anyhow!("no such download"))
    }

    /// Adds a link: http(s) URL or magnet. Returns the new download's id.
    pub async fn add(self: &Arc<Self>, source: &str, networks: Vec<String>, dir: Option<String>, paused: bool) -> Result<String> {
        self.add_with(source, networks, dir, paused, None).await
    }

    /// Browser handoff metadata, before the user chooses the destination.
    pub(crate) async fn probe_browser(&self, source: &str, url: &str, extra: Option<&Extra>) -> Result<Record> {
        Ok(http::prepare_record(self, source, url, &[], &self.default_dir(), extra).await?.0)
    }

    /// Like `add`, with the cookies and referrer of the browser page that started the download.
    pub async fn add_with(self: &Arc<Self>, source: &str, networks: Vec<String>, dir: Option<String>, paused: bool, extra: Option<Extra>) -> Result<String> {
        self.add_named(source, networks, dir, paused, extra, None, false).await
    }

    pub(crate) async fn accept_browser(self: &Arc<Self>, mut rec: Record, extra: Option<Extra>, held: bool) -> Result<(String, bool)> {
        let extra = extra.map(Arc::new);
        anyhow::ensure!(!http::links_for(self, &[], &rec.source, rec.url.as_deref().unwrap_or(&rec.source)).is_empty(),
            "No network can carry this download now");
        let dir = self.http_destination(&self.default_dir(), &rec.name);
        rec.dir = dir.to_string_lossy().into();
        if let Some(id) = self.adopt(&rec, extra.clone(), false, &[], false).await? {
            return Ok((id, false));
        }
        if !held {
            crate::disk::ensure_fits(&dir, rec.total.unwrap_or(0))?;
            std::fs::create_dir_all(&dir)?;
        }
        let id = self.insert(Record { extra, hold: held.then_some(Hold::Folder), ..rec }, held)?;
        Ok((id, held))
    }

    pub fn held_folder(&self, id: &str) -> Option<String> {
        let item = self.item(id).ok()?;
        let r = item.rec.read().unwrap();
        (r.hold == Some(Hold::Folder)).then(|| r.dir.clone())
    }

    pub(crate) fn validate_networks(&self, networks: &[String]) -> Result<()> {
        anyhow::ensure!(network_selection_exists(&self.engine, networks), "{MISSING_NETWORKS}");
        Ok(())
    }

    /// The folder chosen for a held download: it starts there.
    pub async fn start_held(self: &Arc<Self>, id: &str, dir: &str) -> Result<()> {
        let item = self.item(id)?;
        let _operation = item.operation.lock().await;
        let rec = item.rec.read().unwrap().clone();
        if rec.hold != Some(Hold::Folder) { bail!("This download is no longer waiting for a folder"); }
        let dir = Path::new(dir);
        if !dir.is_absolute() { bail!("Choose an absolute folder path"); }
        std::fs::create_dir_all(dir)?;
        self.finish_hold(&item, Record { dir: dir.to_string_lossy().into(), ..rec }, true)
    }

    pub async fn held_folder_error(&self, id: &str, error: &str) -> Result<()> {
        let item = self.item(id)?;
        let _operation = item.operation.lock().await;
        if item.rec.read().unwrap().hold != Some(Hold::Folder) { return Ok(()); }
        self.change_record(&item, |r, _| { r.error = Some(redact(error)); Ok(()) })
    }

    pub async fn confirm_torrent(self: &Arc<Self>, id: &str, priorities: Vec<u8>, start: bool) -> Result<()> {
        let item = self.item(id)?;
        let _operation = item.operation.lock().await;
        let mut rec = item.rec.read().unwrap().clone();
        if rec.hold != Some(Hold::Files) { bail!("This torrent is no longer waiting for files"); }
        if priorities.len() != rec.file_prio.len() || priorities.iter().any(|p| *p > 3) || priorities.iter().all(|p| *p == 0) {
            bail!("Choose at least one file");
        }
        rec.file_prio = priorities;
        rec.total = self.torrents.selected_bytes(&rec).or(rec.total);
        self.finish_hold(&item, rec, start)
    }

    fn finish_hold(self: &Arc<Self>, item: &Arc<Item>, mut rec: Record, start: bool) -> Result<()> {
        rec.hold = None;
        rec.error = None;
        if start {
            self.validate_networks(&rec.networks)?;
            crate::disk::ensure_fits(Path::new(&rec.dir), rec.total.unwrap_or(0))?;
            rec.status = Status::Queued;
        }
        self.change_record(item, |r, items| {
            if r.hold == Some(Hold::Folder) {
                rec.name = available_http_name(items, &rec, Some(item));
            }
            *r = rec;
            Ok(())
        })?;
        if start { self.kick(); }
        Ok(())
    }

    pub async fn preview(&self, source: &str, networks: Vec<String>, dir: Option<&Path>, name: Option<&str>) -> Result<serde_json::Value> {
        if !matches!(url::Url::parse(source).ok().map(|u| u.scheme().to_owned()).as_deref(), Some("http" | "https")) {
            bail!("Enter an HTTP or HTTPS link");
        }
        self.validate_networks(&networks)?;
        let base = dir.map(Path::to_path_buf).unwrap_or_else(|| self.default_dir());
        let (mut rec, routes) = http::prepare_record(self, source, source, &networks, &base, None).await?;
        if let Some(name) = name { rec.name = http::custom_name(name)?; }
        if dir.is_none() {
            rec.dir = self.http_destination(&base, &rec.name).to_string_lossy().into_owned();
        }
        let items = self.items.read().unwrap();
        let name = available_http_name(&items, &rec, None);
        let duplicate = items.iter().any(|i| {
            let r = i.rec.read().unwrap();
            r.kind == Kind::Http && (r.source == rec.source || (rec.etag.is_some() && r.etag == rec.etag && r.total == rec.total && r.url == rec.url))
        });
        let effective: Vec<_> = routes.iter().take(if rec.ranges { routes.len() } else { 1 }).map(|l| l.id()).collect();
        Ok(serde_json::json!({ "name": name, "dir": rec.dir, "size": rec.total, "duplicate": duplicate, "ranges": rec.ranges, "routes": effective }))
    }

    pub async fn add_named(self: &Arc<Self>, source: &str, networks: Vec<String>, dir: Option<String>, paused: bool, extra: Option<Extra>, name: Option<String>, choose_files: bool) -> Result<String> {
        self.add_named_with_checksum(source, networks, dir, paused, extra, name, choose_files, None).await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn add_named_with_checksum(
        self: &Arc<Self>,
        source: &str,
        networks: Vec<String>,
        dir: Option<String>,
        paused: bool,
        extra: Option<Extra>,
        name: Option<String>,
        choose_files: bool,
        sha256: Option<&str>,
    ) -> Result<String> {
        self.validate_networks(&networks)?;
        let explicit_dir = dir.is_some();
        let extra = extra.map(std::sync::Arc::new);
        let source = source.trim();
        let http_link = source.starts_with("http://") || source.starts_with("https://");
        let sha256 = sha256.map(checked_sha256).transpose()?;
        anyhow::ensure!(sha256.is_none() || http_link, "SHA-256 verification requires an HTTP or HTTPS download");
        let base = dir.map(PathBuf::from).unwrap_or_else(|| self.default_dir());
        let rec = if source.starts_with("magnet:") || source.ends_with(".torrent") && !source.starts_with("http") {
            std::fs::create_dir_all(&base)?;
            self.torrents.prepare(source, &base, &networks).await?
        } else if http_link {
            let (mut rec, _) = http::prepare_record(self, source, source, &networks, &base, extra.as_deref()).await?;
            let custom = name.is_some();
            if let Some(name) = name { rec.name = http::custom_name(&name)?; }
            let dir = if explicit_dir { base } else { self.http_destination(&base, &rec.name) };
            rec.dir = dir.to_string_lossy().into_owned();
            rec.sha256 = sha256;
            // A fresh link can continue a download that lost its own.
            if let Some(id) = self.adopt(&rec, extra.clone(), explicit_dir || custom, &networks, paused).await? {
                return Ok(id);
            }
            crate::disk::ensure_fits(&dir, rec.total.unwrap_or(0))?;
            std::fs::create_dir_all(&dir)?;
            rec
        } else {
            return Err(anyhow!("Paste an http(s) link, a magnet link, or open a .torrent file"));
        };
        let hold = (choose_files && rec.kind == Kind::Torrent).then_some(Hold::Files);
        let rec = Record { networks, extra, hold, ..rec };
        if rec.kind == Kind::Torrent {
            self.insert_prepared_torrent(rec, paused).await
        } else {
            self.insert(rec, paused)
        }
    }

    async fn insert_prepared_torrent(self: &Arc<Self>, rec: Record, paused: bool) -> Result<String> {
        let added = self.validate_networks(&rec.networks).and_then(|()| self.insert(rec.clone(), paused));
        if added.is_err() { self.torrents.discard_prepared(&rec).await; }
        added
    }

    /// Automatically reuses a refused link's parts only for the same resource and validator.
    async fn adopt(self: &Arc<Self>, probe: &Record, extra: Option<Arc<Extra>>, exact_destination: bool, networks: &[String], paused: bool) -> Result<Option<String>> {
        let eligible = |r: &Record| {
            (!exact_destination || (r.dir == probe.dir && r.name == probe.name)) && (networks.is_empty() || r.networks == networks)
                && can_adopt(r, probe)
        };
        let item = self.items.read().unwrap().iter().find(|i| eligible(&i.rec.read().unwrap())).cloned();
        let Some(item) = item else { return Ok(None) };
        if !item.idle(Duration::from_secs(5)).await { return Ok(None); }
        let _operation = item.operation.lock().await;
        if item.worker.load(Ordering::Acquire) || !eligible(&item.rec.read().unwrap()) { return Ok(None); }
        let mut adopted = false;
        self.change_record(&item, |r, _| {
            if !eligible(r) { return Ok(()); }
            r.url = probe.url.clone();
            r.source = probe.source.clone();
            r.extra = extra;
            r.etag = probe.etag.clone();
            if let Some(checksum) = &probe.sha256 {
                r.sha256 = Some(checksum.clone());
            }
            r.needs_link = false;
            r.attempts = 0;
            r.error = None;
            r.status = if paused { Status::Paused } else { Status::Queued };
            r.wait = None;
            adopted = true;
            Ok(())
        })?;
        if !adopted { return Ok(None); }
        if !paused { self.clone().run(item.clone(), false); }
        self.engine.emit("info", format!("Updated the link for {}", item.rec.read().unwrap().name));
        Ok(Some(item.id()))
    }

    /// Gives a link download a new URL. Its finished parts are kept only when the new link is
    /// provably the same file: the same resource, strong ETag and length as before, or the
    /// SHA-256 the user expects (checked at the end). Otherwise nothing changes unless `restart`
    /// is set, which starts the file over from the new link.
    pub async fn replace_link(self: &Arc<Self>, id: &str, url: &str, sha256: Option<String>, restart: bool, extra: Option<Extra>) -> Result<serde_json::Value> {
        let item = self.item(id)?;
        let rec = item.rec.read().unwrap().clone();
        if rec.kind != Kind::Http {
            bail!("only link downloads have a link to replace");
        }
        if rec.hold.is_some() { bail!("Choose a download folder first"); }
        if rec.status == Status::Done {
            bail!("this download is already complete");
        }
        if rec.http_publication.is_some() && !restart { bail!("Resume to save the finished file, or start over with the new link"); }
        if !matches!(rec.status, Status::Paused | Status::Failed) { bail!("Pause the download before replacing its link"); }
        let url = url.trim();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            bail!("Paste an http(s) link");
        }
        let sha256 = match sha256.as_deref().filter(|h| !h.trim().is_empty()) {
            Some(h) => Some(checked_sha256(h)?),
            // starting over means another file: the old checksum doesn't apply to it
            None if restart && !http::checksum_failed(&rec) => None,
            None => rec.sha256.clone(),
        };
        // cookies only go along to the same site they came from (or come fresh with the new link)
        let same_origin = |a: &str, b: &str| match (url::Url::parse(a), url::Url::parse(b)) {
            (Ok(a), Ok(b)) => a.origin() == b.origin(),
            _ => false,
        };
        let extra = match extra {
            Some(x) => Some(Arc::new(x)),
            None => rec.extra.clone().filter(|_| same_origin(rec.url.as_deref().unwrap_or(&rec.source), url)),
        };
        let dir = Path::new(&rec.dir);
        let (probe, _) = http::prepare_record(self, url, url, &rec.networks, dir, extra.as_deref()).await?;
        if !item.idle(Duration::from_secs(5)).await { bail!("Pause the download before replacing its link"); }
        let _operation = item.operation.lock().await;
        let current = item.rec.read().unwrap().clone();
        anyhow::ensure!(restart || current.http_publication.is_none(), "Resume to save the finished file, or start over with the new link");
        anyhow::ensure!(!item.worker.load(Ordering::Acquire)
            && matches!(current.status, Status::Paused | Status::Failed)
            && current.dir == rec.dir && current.networks == rec.networks
            && current.source == rec.source && current.url == rec.url && current.sha256 == rec.sha256,
            "The download changed. Try replacing its link again");
        let rec = current;
        let dir = Path::new(&rec.dir);
        let has_parts = rec.chunks_done.contains(&true) || item.done.load(Ordering::Relaxed) > 0;
        let same_size = rec.total.is_some() && probe.total == rec.total && probe.ranges && rec.ranges;
        let same_tag = same_http_resource(&rec, &probe);
        let keep = !restart && has_parts && same_size && (same_tag || sha256.is_some()) && !http::checksum_failed(&rec);
        if !keep && !restart && (has_parts || http::checksum_failed(&rec)) {
            let why = if http::checksum_failed(&rec) {
                "the saved file failed verification"
            } else if !(probe.ranges && rec.ranges) {
                "the server can't send the file in parts, so the finished parts can't be reused"
            } else if probe.total != rec.total {
                "the new link's file is a different size"
            } else {
                "the server gave no way to confirm it's the same file (no matching ETag). Give its SHA-256 to keep the finished parts"
            };
            return Ok(serde_json::json!({ "match": false, "reason": why }));
        }
        self.change_record(&item, |r, items| {
            let name = (!keep && dir.join(&rec.name).exists()).then(|| available_http_name(items, &rec, Some(&item)));
            crate::disk::ensure_fits(dir, http::replacement_space(&rec, &probe, name.is_none()))?;
            r.url = probe.url.clone();
            r.source = url.to_string();
            r.extra = extra;
            r.needs_link = false;
            r.attempts = 0;
            r.sha256 = sha256;
            r.etag = probe.etag.clone();
            r.error = None;
            r.wait = None;
            if !keep {
                if let Some(name) = name { r.name = name; }
                r.total = probe.total;
                r.ranges = probe.ranges;
                r.chunk_size = probe.chunk_size;
                r.chunks_done = probe.chunks_done;
                r.http_finished = false;
                r.http_publication = None;
                r.contribution.clear();
            }
            Ok(())
        })?;
        if !keep {
            item.done.store(0, Ordering::Relaxed);
            item.per_link.lock().unwrap().clear();
        }
        self.save_record_change(&item, |r| r.status = Status::Queued)?;
        self.clone().run(item.clone(), false);
        Ok(serde_json::json!({ "match": true, "kept": keep }))
    }

    /// The same action on several downloads. Each runs on its own; one failing doesn't stop the
    /// rest. `delete_files` only applies to "remove", and only when asked for.
    pub async fn bulk(self: &Arc<Self>, ids: &[String], action: &str, delete_files: bool) -> serde_json::Value {
        let mut done = 0;
        let mut failed = vec![];
        for id in ids {
            let r = match action {
                "pause" => self.pause(id).await,
                "resume" | "retry" => self.resume(id).await,
                "remove" => self.remove(id, delete_files).await,
                other => Err(anyhow!("unknown action {other}")),
            };
            match r {
                Ok(()) => done += 1,
                Err(e) => failed.push(serde_json::json!({ "id": id, "error": format!("{e:#}") })),
            }
        }
        serde_json::json!({ "done": done, "failed": failed })
    }

    pub async fn apply_to_all(self: &Arc<Self>, action: &str) -> Result<serde_json::Value> {
        if action == "pause" {
            let ids: Vec<_> = self.list().into_iter()
                .filter(|item| matches!(item.status, Status::Running | Status::Queued | Status::Seeding | Status::Stopping))
                .map(|item| item.id).collect();
            let mut done = 0;
            let mut failed = vec![];
            for id in &ids {
                let result = self.pause_item(id, PauseReason::PauseAll).await;
                match result {
                    Ok(true) => done += 1,
                    Ok(false) => {}
                    Err(e) => failed.push(serde_json::json!({ "id": id, "error": format!("{e:#}") })),
                }
            }
            return Ok(serde_json::json!({ "done": done, "failed": failed }));
        }
        let status = match action {
            "resume" => Status::Paused,
            "clear" => Status::Done,
            _ => bail!("Unknown download action"),
        };
        let mut ids: Vec<_> = self.list().into_iter().filter(|item| item.status == status && item.hold.is_none()).map(|item| item.id).collect();
        if action == "resume" {
            // finished torrents that "pause all" had stopped sharing go back to it
            let hushed = std::mem::take(&mut *self.hushed.lock().unwrap());
            ids.extend(self.list().into_iter().filter(|i| i.status == Status::Done && hushed.contains(&i.id)).map(|i| i.id));
            let r = self.bulk(&ids, action, false).await;
            // one that couldn't go back yet is remembered for the next time
            let _save = self.save_lock.lock().unwrap();
            let items = self.items.read().unwrap();
            let still = items.iter().filter_map(|i| {
                let r = i.rec.read().unwrap();
                (r.status == Status::Done && hushed.contains(&r.id)).then(|| r.id.clone())
            });
            self.hushed.lock().unwrap().extend(still);
            return Ok(r);
        }
        Ok(self.bulk(&ids, if action == "clear" { "remove" } else { action }, false).await)
    }

    pub fn reorder(&self, id: &str, target: &str) -> Result<()> {
        let mut saved = self.save_lock.lock().unwrap();
        let items = self.items.read().unwrap().clone();
        let position = |id: &str| items.iter().position(|item| {
            let r = item.rec.read().unwrap();
            r.id == id && r.status == Status::Queued && r.wait.is_none()
        });
        let (Some(from), Some(to)) = (position(id), position(target)) else { bail!("Both downloads must still be waiting for a slot"); };
        let mut next = items;
        let item = next.remove(from);
        next.insert(to, item);
        self.save_items(&next, &mut saved)?;
        *self.items.write().unwrap() = next;
        Ok(())
    }

    /// Changes routing for stopped downloads together, preserving their state and progress.
    pub(crate) async fn set_download_networks(&self, ids: &[String], networks: &[String]) -> Result<()> {
        self.validate_networks(networks)?;
        anyhow::ensure!(!ids.is_empty(), "Select at least one download");

        let mut ids = ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        let selected = ids.iter().map(|id| self.item(id)).collect::<Result<Vec<_>>>()?;
        // A consistent lock order prevents two overlapping selections from blocking each other.
        let mut operations = Vec::with_capacity(selected.len());
        for item in &selected {
            operations.push(item.operation.lock().await);
        }
        let stopped = |r: &Record| matches!(r.status, Status::Paused | Status::Failed | Status::Done);
        anyhow::ensure!(
            selected.iter().all(|item| stopped(&item.rec.read().unwrap())),
            "Pause the selected downloads before changing networks"
        );
        let idle = futures_util::future::join_all(selected.iter().map(|item| item.idle(Duration::from_secs(5)))).await;
        anyhow::ensure!(idle.into_iter().all(|idle| idle), "Still pausing. Try again in a moment");

        let mut saved = self.save_lock.lock().unwrap();
        if self.engine.frozen.load(Ordering::SeqCst) { bail!("Restart TwinTunnel to load the restored settings"); }
        self.validate_networks(networks)?;
        let items = self.items.read().unwrap().clone();
        let mut records: Vec<_> = items.iter().map(|item| item.rec.read().unwrap().clone()).collect();
        let indexes = selected.iter().map(|selected| {
            items.iter().position(|item| Arc::ptr_eq(item, selected)).context("Download no longer exists")
        }).collect::<Result<Vec<_>>>()?;
        for &index in &indexes {
            let r = &records[index];
            anyhow::ensure!(stopped(r), "Pause the selected downloads before changing networks");
            if r.kind == Kind::Torrent && r.networks != networks {
                self.torrents.quiesce_for_network_change(r)?;
            }
        }
        let apply = |r: &mut Record| {
            r.networks = networks.to_vec();
            if r.error.as_deref() == Some(MISSING_NETWORKS) { r.error = None; }
        };
        for &index in &indexes {
            apply(&mut records[index]);
        }
        self.write_list(records, &mut saved)?;
        let _list = self.items.write().unwrap();
        for index in indexes {
            apply(&mut items[index].rec.write().unwrap());
        }
        Ok(())
    }

    pub async fn configure_http(self: &Arc<Self>, id: &str, limit: Option<u64>, networks: Option<Vec<String>>) -> Result<()> {
        if let Some(networks) = &networks { self.validate_networks(networks)?; }
        let item = self.item(id)?;
        let _operation = item.operation.lock().await;
        let mut restart = false;
        self.change_record(&item, |r, _| {
            if r.kind != Kind::Http { bail!("This action is for link downloads"); }
            restart = networks.is_some() && r.status == Status::Running;
            if restart && !r.ranges {
                bail!("This server cannot resume a partial file. Change networks while it is stopped");
            }
            if let Some(limit) = limit { r.down_limit = limit; }
            if let Some(networks) = &networks { r.networks = networks.clone(); }
            if restart {
                r.status = Status::Paused;
                r.ignore_schedule = false;
                r.wait = None;
                r.error = None;
            }
            Ok(())
        })?;
        if let Some(limit) = limit { item.http_limit.set_rate(limit); }
        let mut stuck = false;
        if restart {
            if let Some(t) = item.cancel.lock().unwrap().take() { t.cancel(); }
            item.rate.store(0, Ordering::Relaxed);
            stuck = !item.idle(Duration::from_secs(5)).await;
        }
        if stuck {
            // only a disk that has stopped answering gets here: the change is kept, and it says why
            item.rec.write().unwrap().error = Some("The disk is slow to respond. Resume to continue on the chosen networks.".into());
            self.save();
            bail!("The networks were changed, but the disk is slow to respond. The download is paused; resume it in a moment");
        }
        if restart {
            self.save_record_change(&item, |r| r.status = Status::Queued)?;
            self.clone().run(item.clone(), false);
        }
        Ok(())
    }

    pub async fn move_http(&self, id: &str, dir: &str) -> Result<()> {
        let item = self.item(id)?;
        let _operation = item.operation.lock().await;
        let rec = item.rec.read().unwrap().clone();
        if rec.kind != Kind::Http || !matches!(rec.status, Status::Paused | Status::Done | Status::Failed) || item.worker.load(Ordering::Acquire) {
            bail!("Pause the link download before moving it");
        }
        let destination = PathBuf::from(dir);
        if !destination.is_absolute() { bail!("Choose an absolute folder path"); }
        if same_folder(Path::new(&rec.dir), &destination) { return Ok(()); }
        let complete = rec.status == Status::Done || http::finished(&rec);
        {
            let (destination, name) = (destination.clone(), rec.name.clone());
            tokio::task::spawn_blocking(move || -> Result<()> {
                std::fs::create_dir_all(&destination)?;
                let to = destination.join(name);
                if to.exists() || http::part_path(&to).exists() { bail!("The destination already contains a file with that name"); }
                Ok(())
            }).await??;
        }
        // Written down first, so a crash part way can be finished or undone.
        self.change_record(&item, |r, items| {
            let to = destination.join(&rec.name);
            anyhow::ensure!(!http_name_reserved(items, &destination, &rec.name, Some(&item))
                && !to.exists() && !http::part_path(&to).exists(), "The destination already contains a file with that name");
            r.moving_to = Some(dir.into());
            Ok(())
        }).context("Nothing was moved")?;
        let (r, to) = (rec.clone(), destination.clone());
        let moved = tokio::task::spawn_blocking(move || moves::carry(&r, &to, complete)).await;
        let moved = moved.map_err(anyhow::Error::from).and_then(|r| r);
        {
            let mut r = item.rec.write().unwrap();
            r.moving_to = None;
            if moved.is_ok() { r.dir = dir.into(); }
        }
        let saved = self.try_save();
        let copied = moved?;
        // The old copy goes only once the new place is on record.
        if copied && saved.is_ok() {
            let old = rec.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || moves::drop_source(&old, complete)).await? {
                bail!("Moved, but the old copy in {} couldn't be deleted: {e}", rec.dir);
            }
        }
        saved
    }

    /// Adds a .torrent file's contents.
    pub async fn add_torrent_file(self: &Arc<Self>, name: &str, bytes: Vec<u8>, dir: Option<String>, paused: bool) -> Result<String> {
        self.import_torrent_file(name, bytes, dir, paused, false).await
    }

    pub async fn import_torrent_file(self: &Arc<Self>, name: &str, bytes: Vec<u8>, dir: Option<String>, paused: bool, choose_files: bool) -> Result<String> {
        self.import_torrent_file_on(name, bytes, &[], dir, paused, choose_files).await
    }

    pub(crate) async fn import_torrent_file_on(
        self: &Arc<Self>, name: &str, bytes: Vec<u8>, networks: &[String],
        dir: Option<String>, paused: bool, choose_files: bool,
    ) -> Result<String> {
        self.validate_networks(networks)?;
        anyhow::ensure!(bytes.len() <= MAX_TORRENT_BYTES, "The .torrent file is too big");
        let dir = dir.map(PathBuf::from).unwrap_or_else(|| self.default_dir());
        std::fs::create_dir_all(&dir)?;
        let path = self.engine.dir.join("torrents").join(format!("{}.torrent", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(path.parent().unwrap())?;
        let result = async {
            std::fs::write(&path, &bytes)?;
            let mut rec = self.torrents.prepare(
                path.to_str().context("The torrent folder has an invalid path")?, &dir, networks,
            ).await?;
            if rec.name.is_empty() {
                rec.name = name.trim_end_matches(".torrent").to_string();
            }
            rec.hold = choose_files.then_some(Hold::Files);
            self.insert_prepared_torrent(rec, paused).await
        }.await;
        if result.is_err() { let _ = std::fs::remove_file(path); }
        result
    }

    fn insert(self: &Arc<Self>, mut rec: Record, paused: bool) -> Result<String> {
        if self.engine.frozen.load(Ordering::SeqCst) { bail!("Restart TwinTunnel to load the restored settings"); }
        let paused = paused || rec.hold.is_some();
        if paused { rec.status = Status::Paused; }
        let id = rec.id.clone();
        let item = {
            let mut saved = self.save_lock.lock().unwrap();
            if self.engine.frozen.load(Ordering::SeqCst) { bail!("Restart TwinTunnel to load the restored settings"); }
            let mut items = self.items.read().unwrap().clone();
            if rec.kind == Kind::Http {
                rec.name = available_http_name(&items, &rec, None);
            } else if items.iter().any(|item| {
                let r = item.rec.read().unwrap();
                r.kind == Kind::Torrent && r.info_hash.is_some() && r.info_hash == rec.info_hash
            }) {
                bail!("This torrent is already in your downloads");
            }
            let item = Item::new(rec);
            items.insert(0, item.clone());
            // A browser drops its own download once we confirm it was saved.
            self.save_items(&items, &mut saved)?;
            *self.items.write().unwrap() = items;
            item
        };
        if !paused { self.clone().run(item, false); }
        Ok(id)
    }

    /// Downloads waiting for a free slot, next to start first (the list is newest first).
    fn queue_line(&self, items: &[Arc<Item>]) -> Vec<Arc<Item>> {
        items
            .iter()
            .rev()
            .filter(|i| {
                let r = i.rec.read().unwrap();
                r.status == Status::Queued && r.wait.is_none()
            })
            .cloned()
            .collect()
    }

    /// Whether downloads may run now (the download window, if one is set).
    fn window_open(&self) -> bool {
        self.engine.settings().schedule.open_at(chrono::Local::now().naive_local())
    }

    /// Starts waiting downloads while there's room.
    pub fn kick(self: &Arc<Self>) {
        let line = self.queue_line(&self.items.read().unwrap());
        for item in line {
            self.clone().run(item, false);
        }
    }

    fn claim(&self, item: &Arc<Item>, force: bool) -> Option<(Kind, CancellationToken, bool)> {
        let _save = self.save_lock.lock().unwrap();
        let items = self.items.read().unwrap();
        if self.stopping.load(Ordering::Acquire) || self.engine.frozen.load(Ordering::SeqCst) || item.worker.load(Ordering::Acquire)
            || !items.iter().any(|i| Arc::ptr_eq(i, item)) { return None; }
        let mut r = item.rec.write().unwrap();
        let sharing = r.kind == Kind::Torrent && r.status == Status::Seeding;
        if r.kind == Kind::Torrent && item.announcing() { return None; }
        if (!sharing && r.status != Status::Queued) || r.wait.is_some() || r.hold.is_some() { return None; }
        if !network_selection_exists(&self.engine, &r.networks) {
            r.status = Status::Paused;
            r.error = Some(MISSING_NETWORKS.into());
            r.ignore_schedule = false;
            return None;
        }
        if !sharing && !r.ignore_schedule && !self.window_open() {
            r.wait = Some(Wait::Schedule);
            return None;
        }
        let s = self.engine.settings();
        let max = match r.kind {
            Kind::Torrent => s.max_active_torrents,
            Kind::Http => s.max_active_http,
        } as usize;
        if !sharing && !force && max != 0 && items.iter().filter(|i| !Arc::ptr_eq(i, item))
            .filter(|i| i.worker.load(Ordering::Acquire) && { let other = i.rec.read().unwrap(); other.kind == r.kind && other.status != Status::Seeding })
            .count() >= max { return None; }

        let token = CancellationToken::new();
        if let Some(old) = item.cancel.lock().unwrap().replace(token.clone()) { old.cancel(); }
        item.worker.store(true, Ordering::Release);
        if !sharing { r.status = Status::Running; }
        if r.kind == Kind::Torrent {
            tracing::info!(job = item.diagnostic_number, to = ?r.status, reason = "worker_claim", "torrent state");
        }
        r.wait = None;
        r.error = None;
        Some((r.kind, token, sharing))
    }

    fn run(self: Arc<Self>, item: Arc<Item>, force: bool) {
        let Some((kind, token, sharing)) = self.claim(&item, force) else { return };
        let done_before = item.done.load(Ordering::Relaxed);
        tokio::spawn(async move {
            let res = match kind {
                Kind::Http => http::run(&self, &item, token.clone()).await,
                Kind::Torrent => self.torrents.run(&item, token.clone(), sharing).await,
            };
            let mut seed = false;
            {
                let _save = self.save_lock.lock().unwrap();
                let expected = if sharing { Status::Seeding } else { Status::Running };
                if !self.stopping.load(Ordering::Acquire) && !token.is_cancelled() && item.rec.read().unwrap().status == expected {
                    item.rate.store(0, Ordering::Relaxed);
                    match res {
                        Ok(()) => {
                            seed = kind == Kind::Torrent && !self.ratio_reached(&item);
                            {
                                let mut r = item.rec.write().unwrap();
                                r.attempts = 0;
                                r.needs_link = false;
                                r.contribution = item.per_link.lock().unwrap().clone();
                                r.status = if seed { Status::Seeding } else { Status::Done };
                            }
                            if kind == Kind::Torrent {
                                tracing::info!(job = item.diagnostic_number, seeding = seed, reason = if sharing { "sharing_ready" } else { "completed" }, "torrent state");
                            }
                            if seed { self.torrents.announce_sharing(&item); }
                            if !sharing {
                                self.engine.emit("download_complete", item.id());
                                self.engine.emit("info", format!("Finished {}", item.rec.read().unwrap().name));
                            }
                        }
                        Err(e) if sharing => {
                            if let Some(wait) = e.downcast_ref::<NoRoute>() {
                                let mut r = item.rec.write().unwrap();
                                r.wait = Some(wait.0);
                                r.error = Some(format!("Waiting: {wait}"));
                            } else {
                                item.set_status(Status::Paused, Some(redact(&format!("{e:#}"))));
                            }
                        }
                        Err(e) => self.failed(&item, e, item.done.load(Ordering::Relaxed) > done_before),
                    }
                }
            }
            if kind == Kind::Torrent && !seed {
                self.torrents.stop_sharing(&item);
            }
            item.worker.store(false, Ordering::Release);
            self.save();
            self.kick();
        });
    }

    fn finish_http(&self, item: &Arc<Item>, part: &Path, total: u64, cancel: &CancellationToken) -> Result<()> {
        let mut saved = self.save_lock.lock().unwrap();
        let items = self.items.read().unwrap().clone();
        let rec = item.rec.read().unwrap().clone();
        if cancel.is_cancelled() || self.engine.frozen.load(Ordering::SeqCst) || rec.status != Status::Running { return Ok(()); }
        let dir = Path::new(&rec.dir);
        let mut publication = http::Publication::from_part(rec.name.clone(), total, part)?;
        let mut records: Vec<_> = items.iter().map(|i| i.rec.read().unwrap().clone()).collect();
        let index = items.iter().position(|i| Arc::ptr_eq(i, item)).context("Download no longer exists")?;
        for _ in 0..64 {
            let name = if http_name_reserved(&items, dir, &rec.name, Some(item))
                || std::fs::symlink_metadata(dir.join(&rec.name)).is_ok() {
                available_http_name(&items, &rec, Some(item))
            } else {
                rec.name.clone()
            };
            publication.name = name;
            records[index].http_publication = Some(publication.clone());
            self.write_list(records.clone(), &mut saved)?;
            item.rec.write().unwrap().http_publication = Some(publication.clone());
            match crate::disk::rename_new(part, &dir.join(&publication.name)) {
                Ok(()) => {
                    let mut r = item.rec.write().unwrap();
                    r.name = publication.name;
                    r.http_finished = true;
                    r.total = Some(total);
                    r.http_publication = None;
                    drop(r);
                    return self.save_items(&items, &mut saved);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e).context("Couldn't move the finished file into place"),
            }
        }
        bail!("Couldn't find a free name for the finished download")
    }

    /// What a failed run turns into: waiting for a network, a retry later, or failed for good.
    fn failed(&self, item: &Arc<Item>, e: anyhow::Error, progressed: bool) {
        let name = item.rec.read().unwrap().name.clone();
        let msg = redact(&format!("{e:#}"));
        if let Some(r) = e.downcast_ref::<NoRoute>() {
            // not a failure: it starts again by itself once a network can carry it
            item.set_waiting(Some(r.0), Some(format!("Waiting: {r}")));
            return;
        }
        if e.downcast_ref::<LinkRefused>().is_some() {
            item.rec.write().unwrap().needs_link = true;
            self.engine.emit("error", format!("{name}: {msg}"));
            item.set_status(Status::Failed, Some(msg));
            return;
        }
        let attempts = {
            let mut r = item.rec.write().unwrap();
            if progressed && (r.kind == Kind::Torrent || (r.ranges && r.total.is_some())) {
                r.attempts = 0;
            }
            r.attempts = r.attempts.saturating_add(1);
            r.attempts
        };
        if attempts < MAX_ATTEMPTS {
            // 5 s, 10 s, 20 s ... at most 5 minutes
            let wait = Duration::from_secs((5u64 << (attempts - 1).min(6)).min(300));
            *item.retry_at.lock().unwrap() = Some(std::time::Instant::now() + wait);
            tracing::info!(job = item.diagnostic_number, retry_secs = wait.as_secs(), "transfer will retry");
            item.set_waiting(Some(Wait::Retry), Some(msg));
        } else {
            self.engine.emit("error", format!("{name}: {msg}"));
            item.set_status(Status::Failed, Some(msg));
        }
    }

    /// Once a second: the download window, retries that are due, and downloads waiting for a
    /// network that has come back. Missed starts aren't replayed: what should run now runs.
    fn schedule_tick(self: &Arc<Self>) {
        if self.stopping.load(Ordering::Acquire) || self.engine.frozen.load(Ordering::SeqCst) {
            return; // a restore is waiting for the restart
        }
        let save = self.save_lock.lock().unwrap();
        let open = self.window_open();
        let items = self.items.read().unwrap();
        let mut changed = false;
        let mut share_again = Vec::new();
        if self.engine.frozen.load(Ordering::SeqCst) { return; }
        for item in items.iter() {
            let Ok(_operation) = item.operation.try_lock() else { continue };
            let rec = item.rec.read().unwrap();
            let (status, wait, forced) = (rec.status.clone(), rec.wait, rec.ignore_schedule);
            if matches!(status, Status::Queued | Status::Running | Status::Seeding)
                && !network_selection_exists(&self.engine, &rec.networks)
            {
                let torrent = rec.kind == Kind::Torrent;
                drop(rec);
                if let Some(t) = item.cancel.lock().unwrap().take() { t.cancel(); }
                if torrent { self.torrents.stop_sharing(item); }
                item.rate.store(0, Ordering::Relaxed);
                item.up_rate.store(0, Ordering::Relaxed);
                let mut r = item.rec.write().unwrap();
                r.status = Status::Paused;
                r.error = Some(MISSING_NETWORKS.into());
                r.wait = None;
                r.ignore_schedule = false;
                changed = true;
                continue;
            }
            if status == Status::Seeding {
                let unavailable = self.torrents.no_route(&rec.networks);
                drop(rec);
                if unavailable != wait && (unavailable.is_some() || (!item.worker.load(Ordering::Acquire) && !item.announcing())) {
                    if unavailable.is_some() {
                        self.torrents.stop_sharing(item);
                        item.up_rate.store(0, Ordering::Relaxed);
                    } else {
                        share_again.push(item.clone());
                    }
                    let mut r = item.rec.write().unwrap();
                    r.wait = unavailable;
                    r.error = unavailable.map(|why| format!("Waiting: {}", NoRoute(why)));
                    changed = true;
                }
                continue;
            }
            drop(rec);
            match (status, wait) {
                // the window closed: downloads stop and wait for it (sharing finished torrents goes on)
                (Status::Running, _) if !open && !forced => {
                    if let Some(t) = item.cancel.lock().unwrap().take() {
                        t.cancel();
                    }
                    item.rate.store(0, Ordering::Relaxed);
                    item.set_waiting(Some(Wait::Schedule), None);
                    changed = true;
                }
                // waiting in line when the window closes: wait for the window instead
                (Status::Queued, None) if !open && !forced => {
                    item.set_waiting(Some(Wait::Schedule), None);
                    changed = true;
                }
                (Status::Queued, Some(Wait::Schedule)) if open || forced => {
                    item.set_waiting(None, None);
                    changed = true;
                }
                (Status::Queued, Some(Wait::Retry)) => {
                    let due = item.retry_at.lock().unwrap().is_none_or(|t| std::time::Instant::now() >= t);
                    if due && self.has_route(&item.rec.read().unwrap()) {
                        let note = item.rec.read().unwrap().error.clone();
                        item.set_waiting(None, note);
                        changed = true;
                    }
                }
                (Status::Queued, Some(Wait::Network | Wait::Quota)) if self.has_route(&item.rec.read().unwrap()) => {
                    item.set_waiting(None, None);
                    changed = true;
                }
                _ => {}
            }
        }
        drop(items);
        drop(save);
        for item in share_again { self.clone().run(item, false); }
        self.kick();
        if changed { self.save(); }
    }

    /// Whether a download could get anywhere now.
    fn has_route(&self, rec: &Record) -> bool {
        match rec.kind {
            Kind::Torrent => self.torrents.no_route(&rec.networks).is_none(),
            Kind::Http => !http::links_for(self, &rec.networks, &rec.source, rec.url.as_deref().unwrap_or(&rec.source)).is_empty(),
        }
    }

    /// The share ratio this torrent stops at, if any.
    fn ratio_limit(&self, r: &Record) -> Option<f64> {
        match r.ratio_limit {
            Some(x) if x < 0.0 => None,
            Some(x) => Some(x),
            None => self.engine.settings().seed_ratio,
        }
    }

    fn ratio_reached(&self, item: &Item) -> bool {
        self.record_ratio_reached(&item.rec.read().unwrap())
    }

    fn record_ratio_reached(&self, r: &Record) -> bool {
        match (self.ratio_limit(r), r.total) {
            (Some(lim), Some(t)) if t > 0 => r.uploaded as f64 / t as f64 >= lim,
            _ => false,
        }
    }

    pub async fn pause(self: &Arc<Self>, id: &str) -> Result<()> {
        self.pause_item(id, PauseReason::Manual).await.map(|_| ())
    }

    async fn pause_item(self: &Arc<Self>, id: &str, reason: PauseReason) -> Result<bool> {
        let item = self.item(id)?;
        let _operation = item.operation.lock().await;
        let remember = reason == PauseReason::PauseAll;
        // Completion changes Running to Seeding under save_lock. Decide which state
        // to persist here, never from an earlier snapshot of the queue.
        let (torrent, changed, persisted) = {
            let mut saved = self.save_lock.lock().unwrap();
            if self.engine.frozen.load(Ordering::SeqCst) { bail!("Restart TwinTunnel to load the restored settings"); }
            let items = self.items.read().unwrap().clone();
            anyhow::ensure!(items.iter().any(|i| Arc::ptr_eq(i, &item)), "Download no longer exists");
            let mut r = item.rec.write().unwrap();
            if r.hold.is_some() { return Ok(false); }
            let previous = r.status.clone();
            let torrent = r.kind == Kind::Torrent;
            let changed = matches!(previous, Status::Running | Status::Queued | Status::Seeding);
            if previous == Status::Seeding && remember { self.hushed.lock().unwrap().insert(id.to_owned()); }
            if !remember { self.hushed.lock().unwrap().remove(id); }
            if changed {
                r.status = if previous == Status::Seeding { Status::Done } else { Status::Paused };
                r.ignore_schedule = false;
                r.error = None;
                r.wait = None;
            }
            if torrent {
                tracing::info!(job = item.diagnostic_number, from = ?previous, ?reason, "torrent stop requested");
            }
            drop(r);
            // A failed disk write must not leave payload or trackers running.
            if torrent {
                self.torrents.stop_sharing(&item);
            } else if let Some(token) = item.cancel.lock().unwrap().take() {
                token.cancel();
            }
            item.rate.store(0, Ordering::Relaxed);
            item.up_rate.store(0, Ordering::Relaxed);
            (torrent, changed, self.save_items(&items, &mut saved))
        };
        if torrent { self.torrents.drain(&item).await?; }
        if reason == PauseReason::Manual { self.kick(); }
        persisted?;
        Ok(changed)
    }

    pub async fn resume(self: &Arc<Self>, id: &str) -> Result<()> {
        let item = self.item(id)?;
        // An action submitted during teardown must not queue a fresh start behind the pause.
        anyhow::ensure!(!self.torrents.stopping(&item, &item.rec.read().unwrap()), "Still pausing. Try again in a moment");
        let _operation = item.operation.lock().await;
        let (st, kind, wait) = {
            let r = item.rec.read().unwrap();
            if r.hold.is_some() { bail!("Finish choosing the files or folder first"); }
            anyhow::ensure!(!self.torrents.stopping(&item, &r), "Still pausing. Try again in a moment");
            if !matches!(r.status, Status::Running | Status::Seeding) && (r.status != Status::Done || r.kind == Kind::Torrent) {
                self.validate_networks(&r.networks)?;
            }
            (r.status.clone(), r.kind, r.wait)
        };
        if kind == Kind::Torrent && matches!(st, Status::Paused | Status::Done | Status::Failed) {
            tracing::info!(job = item.diagnostic_number, from = ?st, reason = "resume_request", "torrent start requested");
        }
        match st {
            Status::Running | Status::Seeding => return Ok(()),
            Status::Queued => {
                // "Try now" on a download waiting to retry
                if wait == Some(Wait::Retry) {
                    *item.retry_at.lock().unwrap() = None;
                }
                return Ok(());
            }
            Status::Done if kind == Kind::Http => return Ok(()),
            Status::Done => {
                if item.worker.load(Ordering::Acquire) { bail!("Still finishing. Try again in a moment"); }
                // share a finished torrent again
                if self.ratio_reached(&item) { bail!("The share ratio has been reached. Change the limit to share again"); }
                self.save_record_change(&item, |r| { r.status = Status::Seeding; r.error = None; r.wait = None; })?;
                self.clone().run(item.clone(), false);
            }
            _ => {
                {
                    let r = item.rec.read().unwrap();
                    if http::checksum_failed(&r) { bail!("Start over to download and verify the file again"); }
                }
                self.check_space(&item)?;
                if item.worker.load(Ordering::Acquire) { bail!("Still pausing. Try again in a moment"); }
                self.save_record_change(&item, |r| {
                    r.attempts = 0;
                    r.status = Status::Queued;
                    r.wait = None;
                    r.error = None;
                })?;
                self.clone().run(item.clone(), false);
            }
        }
        Ok(())
    }

    /// Torrent space is checked against verified progress after initialization.
    fn check_space(&self, item: &Item) -> Result<()> {
        let (dir, total) = {
            let r = item.rec.read().unwrap();
            if r.kind == Kind::Torrent || r.http_publication.is_some() || r.http_finished { return Ok(()); }
            (PathBuf::from(&r.dir), r.total.unwrap_or(0))
        };
        crate::disk::ensure_fits(&dir, total.saturating_sub(item.done.load(Ordering::Relaxed)))
    }

    /// Starts a waiting download now: ahead of the line, past the limit and outside the window.
    pub fn force_start(self: &Arc<Self>, id: &str) -> Result<()> {
        let item = self.item(id)?;
        let _operation = item.operation.try_lock().map_err(|_| anyhow!("This download is busy. Try again in a moment"))?;
        let st = {
            let r = item.rec.read().unwrap();
            if r.hold.is_some() { bail!("Finish choosing the files or folder first"); }
            anyhow::ensure!(!self.torrents.stopping(&item, &r), "Still pausing. Try again in a moment");
            r.status.clone()
        };
        if !matches!(st, Status::Queued | Status::Paused | Status::Failed) {
            return Ok(());
        }
        {
            let r = item.rec.read().unwrap();
            self.validate_networks(&r.networks)?;
            if http::checksum_failed(&r) { bail!("Start over to download and verify the file again"); }
        }
        self.check_space(&item)?;
        if item.worker.load(Ordering::Acquire) { bail!("Still pausing. Try again in a moment"); }
        self.save_record_change(&item, |r| {
            r.ignore_schedule = true;
            r.status = Status::Queued;
            r.wait = None;
            r.error = None;
        })?;
        if item.rec.read().unwrap().kind == Kind::Torrent {
            tracing::info!(job = item.diagnostic_number, from = ?st, reason = "force_start", "torrent start requested");
        }
        self.clone().run(item.clone(), true);
        Ok(())
    }

    /// Changes a torrent's per-file priorities (0 skip .. 3 maximum).
    pub async fn set_file_priority(&self, id: &str, files: &[usize], prio: u8) -> Result<()> {
        let item = self.item(id)?;
        let _operation = item.operation.lock().await;
        let before = item.rec.read().unwrap().clone();
        if before.kind != Kind::Torrent { bail!("only torrents have files"); }
        let mut rec = before.clone();
        for &f in files {
            if let Some(p) = rec.file_prio.get_mut(f) { *p = prio.min(3); }
        }
        if rec.file_prio.iter().all(|p| *p == 0) { bail!("Keep at least one file, or remove the torrent instead"); }
        let total = self.torrents.selected_bytes(&rec);
        let mut stop = false;
        self.save_record_change(&item, |r| {
            stop = matches!(r.status, Status::Done | Status::Seeding)
                && total.is_some_and(|t| item.done.load(Ordering::Relaxed) < t);
            r.file_prio = rec.file_prio.clone();
            if let Some(t) = total { r.total = Some(t); }
            if stop {
                r.status = Status::Paused;
                r.error = None;
                r.wait = None;
            }
        })?;
        if stop {
            self.torrents.stop_sharing(&item);
            tracing::info!(job = item.diagnostic_number, reason = "file_selection", "torrent stop requested");
            self.torrents.drain(&item).await?;
        }
        self.torrents.apply_files(&rec)?;
        Ok(())
    }

    pub fn set_limits(&self, id: &str, down: u64, up: u64, ratio: Option<f64>) -> Result<()> {
        let item = self.item(id)?;
        self.save_record_change(&item, |r| {
            r.down_limit = down;
            r.up_limit = up;
            r.ratio_limit = ratio;
        })?;
        self.torrents.apply_live(&item.rec.read().unwrap());
        Ok(())
    }

    pub async fn torrent_detail(&self, id: &str) -> Result<serde_json::Value> {
        self.torrent_detail_section(id, None).await
    }

    pub(crate) async fn torrent_detail_section(&self, id: &str, section: Option<&str>) -> Result<serde_json::Value> {
        let item = self.item(id)?;
        let pick_files = section.is_none_or(|s| s == "files") && item.rec.read().unwrap().hold == Some(Hold::Files);
        let _operation = if pick_files { Some(item.operation.lock().await) } else { None };
        let rec = item.rec.read().unwrap().clone();
        if rec.kind != Kind::Torrent {
            return Err(anyhow!("only torrents have details"));
        }
        if pick_files && rec.hold == Some(Hold::Files) {
            self.item(id)?;
            self.validate_networks(&rec.networks)?;
            self.torrents.ensure_handle(&rec).await?;
        }
        let mut v = self.torrents.detail(&rec, section);
        // the file picker shows what's free and warns before anything starts
        if section.is_none() {
            v["freeSpace"] = serde_json::json!(crate::disk::free_space(std::path::Path::new(&rec.dir)));
        }
        v["done"] = serde_json::json!(item.done.load(Ordering::Relaxed));
        Ok(v)
    }

    pub async fn remove(self: &Arc<Self>, id: &str, delete_files: bool) -> Result<()> {
        let item = self.item(id)?;
        let _operation = item.operation.lock().await;
        self.item(id)?; // another remove may have finished first
        self.save_record_change(&item, |r| {
            // Keep it stopped if removing the files fails.
            r.status = match r.status {
                Status::Running | Status::Queued => Status::Paused,
                Status::Seeding => Status::Done,
                _ => r.status.clone(),
            };
            r.wait = None;
        })?;
        if let Some(t) = item.cancel.lock().unwrap().take() { t.cancel(); }
        if !item.idle(Duration::from_secs(5)).await { bail!("Still pausing. Try again in a moment"); }
        let rec = item.rec.read().unwrap().clone();
        match rec.kind {
            Kind::Torrent => {
                if let Err(e) = self.torrents.remove(&rec, delete_files).await {
                    self.save();
                    return Err(e.context("Couldn't delete the torrent's files. It's still in the list"));
                }
            }
            Kind::Http => {
                // the final name is this download's only once it has finished, which it may have done
                // just as it was being stopped
                let done = { let r = item.rec.read().unwrap(); r.status == Status::Done || http::finished(&r) };
                if let Err(e) = moves::remove_http(&rec, done, delete_files) {
                    self.save();
                    bail!("Couldn't delete {}: {e}. It's still in the list", rec.name);
                }
            }
        }
        {
            let mut saved = self.save_lock.lock().unwrap();
            let next: Vec<_> = self.items.read().unwrap().iter().filter(|i| !Arc::ptr_eq(i, &item)).cloned().collect();
            self.save_items(&next, &mut saved)?;
            *self.items.write().unwrap() = next;
        }
        if rec.kind == Kind::Torrent { self.torrents.remove_copy(&rec); }
        self.hushed.lock().unwrap().remove(id);
        self.kick();
        Ok(())
    }

    pub fn has_active_download(&self) -> bool {
        self.items.read().unwrap().iter().any(|item| item.rec.read().unwrap().status == Status::Running)
    }

    /// Taskbar progress for running downloads, weighted by bytes. Some(None) means at
    /// least one download does not have a known nonzero total. Seeding does not count.
    pub fn active_progress(&self) -> Option<Option<u8>> {
        let mut received = 0u128;
        let mut expected = 0u128;
        for item in self.items.read().unwrap().iter() {
            let record = item.rec.read().unwrap();
            if record.status != Status::Running { continue; }
            let Some(size) = record.total.filter(|&size| size > 0) else { return Some(None); };
            received += u128::from(item.done.load(Ordering::Relaxed).min(size));
            expected += u128::from(size);
        }
        (expected > 0).then(|| Some((received * 100 / expected) as u8))
    }

    pub fn completed(&self, id: &str) -> Option<String> {
        let item = self.item(id).ok()?;
        let r = item.rec.read().unwrap();
        matches!(r.status, Status::Done | Status::Seeding).then(|| r.name.clone())
    }

    /// What to show for a download on disk.
    pub fn path_of(&self, id: &str) -> Result<PathBuf> {
        let r = self.item(id)?.rec.read().unwrap().clone();
        if r.kind == Kind::Torrent { return Ok(self.torrents.destination(&r)); }
        Ok(PathBuf::from(r.dir).join(r.name))
    }

    /// The file and folder to offer when a download finishes.
    pub fn completion_paths(&self, id: &str) -> Result<(Option<PathBuf>, PathBuf)> {
        let r = self.item(id)?.rec.read().unwrap().clone();
        if r.kind == Kind::Torrent {
            return Ok((self.torrents.single_selected_file(&r), self.torrents.destination(&r)));
        }
        let folder = PathBuf::from(r.dir);
        let file = folder.join(r.name);
        Ok((file.is_file().then_some(file), folder))
    }

    pub(crate) fn reveal_path(&self, id: &str) -> Result<PathBuf> {
        let r = self.item(id)?.rec.read().unwrap().clone();
        if r.kind == Kind::Torrent { return Ok(self.torrents.destination(&r)); }
        Ok(moves::reveal_http(&r))
    }
}

fn same_http_resource(rec: &Record, probe: &Record) -> bool {
    fn resource(url: &str) -> Option<url::Url> {
        let mut url = url::Url::parse(url).ok()?;
        // What a site changes each time it hands out the same file: signatures, keys, expiry.
        let query = url.query().map(|q| {
            q.split('&').filter(|part| {
                let key = part.split_once('=').map_or(*part, |(key, _)| key).to_ascii_lowercase();
                !key.starts_with("x-amz-") && !key.starts_with("x-goog-") && !matches!(key.as_str(),
                    "token" | "access_token" | "sig" | "sign" | "signature" | "policy" | "key-pair-id"
                    | "exp" | "expire" | "expires" | "expiry")
            }).collect::<Vec<_>>().join("&")
        });
        url.set_query(query.as_deref());
        url.set_fragment(None);
        Some(url)
    }
    let same = |a: &str, b: &str| resource(a).is_some_and(|url| Some(url) == resource(b));
    rec.etag.as_deref().is_some_and(|tag| tag.len() >= 2 && tag.starts_with('"') && tag.ends_with('"'))
        && rec.etag == probe.etag
        && same(&rec.source, &probe.source)
        && same(rec.url.as_deref().unwrap_or(&rec.source), probe.url.as_deref().unwrap_or(&probe.source))
}

fn checked_sha256(checksum: &str) -> Result<String> {
    let checksum = checksum.trim();
    anyhow::ensure!(checksum.len() == 64 && checksum.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "A SHA-256 is 64 hexadecimal characters");
    Ok(checksum.to_ascii_lowercase())
}

fn can_adopt(rec: &Record, probe: &Record) -> bool {
    rec.kind == Kind::Http && rec.hold.is_none() && rec.needs_link && !http::checksum_failed(rec)
        && matches!(rec.status, Status::Failed | Status::Paused)
        && rec.total.is_some() && rec.total == probe.total && rec.ranges && probe.ranges
        && (probe.sha256.is_none() || rec.sha256.is_none() || probe.sha256 == rec.sha256)
        && same_name(&rec.name, &probe.name) && same_http_resource(rec, probe)
}

/// The same file name, whatever number was added to keep it apart from another file.
fn same_name(a: &str, b: &str) -> bool {
    fn plain(name: &str) -> String {
        let (stem, ext) = name.rfind('.').filter(|i| *i > 0).map_or((name, ""), |i| name.split_at(i));
        let stem = stem.strip_suffix(')').and_then(|s| s.rsplit_once(" (")).filter(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).map_or(stem, |(s, _)| s);
        format!("{stem}{ext}")
    }
    plain(a) == plain(b)
}

fn same_folder(a: &Path, b: &Path) -> bool {
    let equal = |a: &Path, b: &Path| a == b || cfg!(windows)
        && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
    equal(a, b) || match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => equal(&a, &b),
        _ => false,
    }
}

fn http_name_reserved(items: &[Arc<Item>], dir: &Path, name: &str, except: Option<&Arc<Item>>) -> bool {
    items.iter().filter(|i| !except.is_some_and(|me| Arc::ptr_eq(i, me))).any(|item| {
        let r = item.rec.read().unwrap();
        let part = format!("{name}.ttpart");
        let other_part = format!("{}.ttpart", r.name);
        let same_name = |a: &str, b: &str| a == b || cfg!(windows) && a.to_lowercase() == b.to_lowercase();
        if r.kind != Kind::Http || !(same_name(&r.name, name) || same_name(&r.name, &part) || same_name(&other_part, name)
            || r.http_publication.as_ref().is_some_and(|p| same_name(&p.name, name) || same_name(&p.name, &part)))
        {
            return false;
        }
        let (folder, moving) = (r.dir.clone(), r.moving_to.clone());
        drop(r);
        same_folder(Path::new(&folder), dir) || moving.is_some_and(|d| same_folder(Path::new(&d), dir))
    })
}

fn network_selection_exists(engine: &Engine, networks: &[String]) -> bool {
    networks.iter().all(|id| !id.is_empty() && engine.link(id).is_some())
}

fn available_http_name(items: &[Arc<Item>], rec: &Record, except: Option<&Arc<Item>>) -> String {
    let dir = Path::new(&rec.dir);
    available_name(dir, &rec.name, |name| http_name_reserved(items, dir, name, except))
}

pub(crate) fn default_folder(data: &Path, configured: Option<String>) -> PathBuf {
    configured.map(PathBuf::from).or_else(dirs_downloads).unwrap_or_else(|| data.join("downloads"))
}

fn dirs_downloads() -> Option<PathBuf> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE");
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME");
    home.map(|h| PathBuf::from(h).join("Downloads"))
}

async fn sampler(d: std::sync::Weak<Downloads>) {
    let mut tick = 0u64;
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let Some(d) = d.upgrade() else { return };
        if d.stopping.load(Ordering::Acquire) {
            return;
        }
        for i in d.items.read().unwrap().iter() {
            let done = i.done.load(Ordering::Relaxed);
            let prev = i.last_done.swap(done, Ordering::Relaxed);
            if i.rec.read().unwrap().kind == Kind::Http {
                i.rate.store(done.saturating_sub(prev), Ordering::Relaxed);
            }
        }
        let items = d.items.read().unwrap().clone();
        // Slow mode: link downloads and torrents together stay under the limit (half each while
        // both kinds run)
        let s = d.engine.settings();
        let running = |k: Kind| items.iter().any(|i| {
            let r = i.rec.read().unwrap();
            r.kind == k && matches!(r.status, Status::Running | Status::Seeding)
        });
        let (http_on, torrent_on) = (running(Kind::Http), running(Kind::Torrent));
        let temporary = d.temporary_limit.lock().unwrap().filter(|(until, _)| *until > std::time::Instant::now()).map(|(_, limit)| limit);
        let limit = temporary.or_else(|| s.slow_mode.then_some(s.slow_limit)).unwrap_or(0);
        let share = if limit > 0 && http_on && torrent_on { (limit / 2).max(1) } else { limit };
        d.slow.set_rate(share);
        d.torrents.slow.store(share, Ordering::Relaxed);
        d.torrents.refresh(&items);
        // finished torrents that reached their share ratio stop sharing
        for i in &items {
            let Ok(_operation) = i.operation.try_lock() else { continue };
            if i.rec.read().unwrap().status == Status::Seeding && d.ratio_reached(i) {
                let r = i.rec.read().unwrap().clone();
                d.torrents.stop_sharing(i);
                i.set_status(Status::Done, None);
                i.up_rate.store(0, Ordering::Relaxed);
                d.engine.emit("info", format!("{} reached its share ratio and stopped sharing", r.name));
                d.save();
            }
        }
        if tick % 10 == 0 {
            let active: Vec<_> = items.iter().filter_map(|item| {
                let r = item.rec.read().unwrap();
                (r.status == Status::Running).then(|| (r.id.clone(), PathBuf::from(&r.dir)))
            }).collect();
            if !active.is_empty() && !d.checking_disk.swap(true, Ordering::AcqRel) {
                let weak = Arc::downgrade(&d);
                tokio::spawn(async move {
                    let low = tokio::task::spawn_blocking(move || active.into_iter().filter(|(_, dir)|
                        crate::disk::free_space(dir).is_some_and(|free| free < 64 * 1024 * 1024)
                    ).collect::<Vec<_>>()).await.unwrap_or_default();
                    if let Some(d) = weak.upgrade() {
                        d.checking_disk.store(false, Ordering::Release);
                        if low.is_empty() { return; }
                        for (id, dir) in low {
                            if let Ok(item) = d.item(&id) {
                                {
                                    let rec = item.rec.read().unwrap();
                                    if rec.status != Status::Running || Path::new(&rec.dir) != dir { continue; }
                                }
                                if d.pause_item(&id, PauseReason::LowDisk).await.is_ok() {
                                    item.rec.write().unwrap().error = Some("Drive space is low. Free space or change the destination before resuming.".into());
                                }
                            }
                        }
                        d.save();
                    }
                });
            }
        }
        d.schedule_tick();
        tick += 1;
        if tick % 5 == 0 {
            // The queue contains only HTTP chunks already synced to disk.
            let _ = tokio::task::spawn_blocking(move || d.save()).await;
        }
    }
}

pub(crate) fn new_record(kind: Kind, source: &str, name: String, dir: &std::path::Path) -> Record {
    Record {
        id: uuid::Uuid::new_v4().to_string(),
        kind,
        source: source.to_string(),
        name,
        dir: dir.to_string_lossy().into(),
        total: None,
        status: Status::Queued,
        error: None,
        hold: None,
        networks: vec![],
        added: chrono::Utc::now().timestamp_millis(),
        url: None,
        chunk_size: 0,
        chunks_done: vec![],
        http_finished: false,
        http_publication: None,
        ranges: false,
        info_hash: None,
        file_prio: vec![],
        down_limit: 0,
        up_limit: 0,
        ratio_limit: None,
        uploaded: 0,
        extra: None,
        wait: None,
        attempts: 0,
        etag: None,
        sha256: None,
        needs_link: false,
        ignore_schedule: false,
        torrent_destination: None,
        contribution: HashMap::new(),
        moving_to: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn test_downloads() -> (Arc<Downloads>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("tt-download-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), r#"{"listen":"127.0.0.1:0","max_active_http":1}"#).unwrap();
        let d = Downloads::start(Engine::start(&dir).await.unwrap()).await.unwrap();
        (d, dir)
    }

    #[tokio::test]
    async fn shutdown_cancels_claimed_downloads_without_spending_an_attempt() {
        let (d, dir) = test_downloads().await;
        let mut saved = new_record(Kind::Http, "https://example.invalid/file", "file".into(), &dir);
        saved.attempts = MAX_ATTEMPTS - 1;
        let item = Item::new(saved);
        let queued = Item::new(new_record(Kind::Http, "https://example.invalid/next", "next".into(), &dir));
        d.items.write().unwrap().extend([item.clone(), queued.clone()]);
        let (_, token, _) = d.claim(&item, false).unwrap();
        let worker = item.clone();
        let wait = token.clone();
        tokio::spawn(async move {
            wait.cancelled().await;
            worker.worker.store(false, Ordering::Release);
        });
        d.stop_for_shutdown().await;
        assert!(token.is_cancelled());
        assert!(d.claim(&queued, false).is_none());
        let saved: Vec<Record> = crate::store::read_json_checked(&dir.join("downloads.json")).unwrap().unwrap();
        assert_eq!(saved[0].attempts, MAX_ATTEMPTS - 1);
        assert_eq!(saved[0].status, Status::Running);
        d.engine.stop_networks();
        drop(d);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn adoption_needs_the_same_resource_even_with_a_checksum() {
        let (d, dir) = test_downloads().await;
        let mut saved = new_record(Kind::Http, "https://a.invalid/file?id=10&X-Amz-Signature=old", "file".into(), &dir);
        saved.status = Status::Failed;
        saved.needs_link = true;
        saved.etag = Some("\"v1\"".into());
        saved.sha256 = Some("0".repeat(64));
        saved.total = Some(8);
        saved.ranges = true;
        let item = Item::new(saved.clone());
        d.items.write().unwrap().push(item.clone());
        let mut probe = saved;
        probe.source = "https://b.invalid/file".into();
        assert_eq!(d.adopt(&probe, None, false, &[], true).await.unwrap(), None);
        probe.source = "https://a.invalid/other".into();
        assert_eq!(d.adopt(&probe, None, false, &[], true).await.unwrap(), None);
        probe.source = "https://a.invalid/file?id=11&X-Amz-Signature=new".into();
        assert_eq!(d.adopt(&probe, None, false, &[], true).await.unwrap(), None);
        probe.source = "https://a.invalid/file?id=10&token=new&X-Amz-Signature=new".into();
        probe.name = "another".into();
        assert_eq!(d.adopt(&probe, None, false, &[], true).await.unwrap(), None, "a key can stand for another file");
        probe.name = "file (2)".into();
        probe.sha256 = Some("1".repeat(64));
        assert_eq!(d.adopt(&probe, None, false, &[], true).await.unwrap(), None);
        probe.sha256 = None;
        assert_eq!(d.adopt(&probe, None, false, &[], true).await.unwrap(), Some(item.id()));
        assert_eq!(d.list()[0].status, Status::Paused);
        assert_eq!(item.rec.read().unwrap().sha256.as_deref(), Some("0".repeat(64).as_str()));
        assert!(!item.worker.load(Ordering::Acquire));
        drop(d);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn expected_sha256_requires_a_complete_hex_digest() {
        let hash = "A1".repeat(32);
        assert_eq!(checked_sha256(&format!(" {hash} ")).unwrap(), hash.to_ascii_lowercase());
        assert!(checked_sha256("").is_err());
        assert!(checked_sha256(&"G0".repeat(32)).is_err());
        assert!(checked_sha256(&"0".repeat(63)).is_err());
    }

    #[tokio::test]
    async fn taskbar_progress_weights_running_jobs_by_known_size() {
        let (downloads, dir) = test_downloads().await;
        assert_eq!(downloads.active_progress(), None);
        let fixture = |name: &str, status, size| {
            let mut record = new_record(Kind::Http, "https://example.invalid/file", name.to_owned(), &dir);
            record.status = status;
            record.total = size;
            Item::new(record)
        };
        let small = fixture("small", Status::Running, Some(100));
        small.done.store(150, Ordering::Relaxed);
        let large = fixture("large", Status::Running, Some(900));
        large.done.store(300, Ordering::Relaxed);
        let paused = fixture("paused", Status::Paused, Some(9000));
        *downloads.items.write().unwrap() = vec![small, large.clone(), paused];
        assert_eq!(downloads.active_progress(), Some(Some(40)));
        large.rec.write().unwrap().total = None;
        assert_eq!(downloads.active_progress(), Some(None));
        large.rec.write().unwrap().status = Status::Paused;
        assert_eq!(downloads.active_progress(), Some(Some(100)));
        drop(downloads);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn saving_an_unchanged_list_keeps_the_previous_backup() {
        let (d, dir) = test_downloads().await;
        d.try_save().unwrap();
        let backup = dir.join("downloads.json.bak");
        std::fs::write(&backup, b"[]").unwrap();
        let marker = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        std::fs::File::options().write(true).open(&backup).unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(marker)).unwrap();
        d.try_save().unwrap();
        assert_eq!(std::fs::metadata(backup).unwrap().modified().unwrap(), marker);
        drop(d);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn stale_chunk_flags_are_saved_before_recreating_a_partial() {
        let (d, dir) = test_downloads().await;
        let part = http::part_path(&dir.join("file.bin"));
        let mut rec = new_record(Kind::Http, "https://example.invalid/file", "file.bin".into(), &dir);
        rec.status = Status::Paused;
        rec.ranges = true;
        rec.total = Some(16);
        rec.chunk_size = 8;
        rec.chunks_done = vec![true, false];
        rec.contribution.insert("fixture".to_owned(), 8);
        let item = Item::new(rec);
        d.items.write().unwrap().push(item.clone());
        d.try_save().unwrap();
        std::fs::write(&part, b"cut").unwrap();

        let list = dir.join("downloads.json");
        let parked = dir.join("downloads-original.json");
        std::fs::rename(&list, &parked).unwrap();
        std::fs::create_dir(&list).unwrap();
        let marker = list.join("keep");
        std::fs::write(&marker, b"occupied").unwrap();
        assert!(http::prepare_part(&d, &item, &part, 16).is_err());
        assert_eq!(std::fs::read(&part).unwrap(), b"cut");
        assert_eq!(item.rec.read().unwrap().chunks_done, [true, false]);
        assert_eq!(item.done.load(Ordering::Relaxed), 8);
        std::fs::remove_file(&part).unwrap();
        assert!(http::prepare_part(&d, &item, &part, 16).is_err());
        assert!(!part.exists());

        std::fs::remove_file(marker).unwrap();
        std::fs::remove_dir(&list).unwrap();
        std::fs::rename(parked, &list).unwrap();
        let file = http::prepare_part(&d, &item, &part, 16).unwrap();
        assert_eq!(file.metadata().unwrap().len(), 16);
        let saved: Vec<Record> = crate::store::read_json_checked(&list).unwrap().unwrap();
        assert_eq!(saved[0].chunks_done, [false, false]);
        assert!(saved[0].contribution.is_empty());
        assert_eq!(item.done.load(Ordering::Relaxed), 0);
        drop(file);
        d.engine.stop_networks();
        drop(d);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_finished_file_keeps_existing_files_and_reserved_names_safe() {
        let (d, dir) = test_downloads().await;
        let old = dir.join("file.bin");
        std::fs::write(&old, b"existing").unwrap();
        let part = http::part_path(&old);
        std::fs::write(&part, b"downloaded").unwrap();
        let mut rec = new_record(Kind::Http, "https://example.invalid/file", "file.bin".into(), &dir);
        rec.status = Status::Running;
        let item = Item::new(rec);
        let reserved = Item::new(new_record(Kind::Http, "https://example.invalid/another", "file (1).bin".into(), &dir));
        d.items.write().unwrap().extend([item.clone(), reserved]);
        d.finish_http(&item, &part, 10, &CancellationToken::new()).unwrap();
        assert_eq!(std::fs::read(old).unwrap(), b"existing");
        assert_eq!(std::fs::read(dir.join("file (2).bin")).unwrap(), b"downloaded");
        let saved: Vec<Record> = crate::store::read_json_checked(&dir.join("downloads.json")).unwrap().unwrap();
        assert_eq!(saved[0].name, "file (2).bin");
        assert!(saved[0].http_finished);
        let mut pending = saved[0].clone();
        pending.name = "file.bin".into();
        pending.http_finished = false;
        pending.status = Status::Running;
        pending.http_publication = Some(http::Publication::from_part("file (2).bin".into(), 10, &dir.join("file (2).bin")).unwrap());
        pending.recover_http_publication();
        assert_eq!(pending.name, "file (2).bin");
        assert_eq!(pending.status, Status::Done);
        drop(d);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_torrent_with_a_missing_saved_network_stays_paused_until_reconfigured() {
        let (d, dir) = test_downloads().await;
        let hash = "0000000000000000000000000000000000000000";
        let magnet = format!("magnet:?xt=urn:btih:{hash}");
        let missing = vec!["missing".into()];
        assert!(d.add(&magnet, missing.clone(), Some(dir.to_string_lossy().into_owned()), true).await.is_err());
        let mut saved = new_record(Kind::Torrent, &magnet, "file".into(), &dir);
        saved.info_hash = Some(hash.into());
        saved.networks = missing.clone();
        saved.status = Status::Seeding;
        let id = saved.id.clone();
        std::fs::write(dir.join("downloads.json"), serde_json::to_vec(&vec![saved]).unwrap()).unwrap();
        let reopened = Downloads::start(d.engine.clone()).await.unwrap();
        assert_eq!(reopened.list()[0].status, Status::Paused);
        assert_eq!(reopened.list()[0].error.as_deref(), Some(MISSING_NETWORKS));
        assert!(reopened.force_start(&id).is_err());
        assert!(reopened.resume(&id).await.is_err());
        assert_eq!(reopened.list()[0].networks, missing);
        reopened.set_download_networks(&[id], &[]).await.unwrap();
        assert_eq!(reopened.list()[0].status, Status::Paused);
        assert!(reopened.list()[0].error.is_none());
        assert!(reopened.list()[0].networks.is_empty());
        drop(reopened);
        drop(d);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn bulk_routing_preserves_a_held_torrent_and_stopped_http_settings() {
        let dir = std::env::temp_dir().join(format!("tt-download-routing-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let settings = serde_json::json!({ "listen": "127.0.0.1:0", "links": [
            { "id": "wifi", "name": "Wi-Fi", "adapter": "fixture-wifi", "vpn": null, "weight": 1.0, "color": "#60a5fa", "enabled": false },
            { "id": "wired", "name": "Wired", "adapter": "fixture-wired", "vpn": null, "weight": 1.0, "color": "#34d399", "enabled": false },
        ] });
        std::fs::write(dir.join("settings.json"), settings.to_string()).unwrap();
        let engine = Engine::start(&dir).await.unwrap();
        let d = Downloads::start(engine.clone()).await.unwrap();
        let target = dir.join("destination");
        let fixture = dir.join("test.bin");
        std::fs::write(&fixture, b"offline test").unwrap();
        let torrent = librqbit::create_torrent(&fixture, Default::default(), &librqbit::spawn_utils::BlockingSpawner::new(1)).await.unwrap();
        let wifi = vec!["wifi".into()];
        let wired = vec!["wired".into()];
        let torrent_id = d.import_torrent_file_on(
            "test.torrent", torrent.as_bytes().unwrap().to_vec(), &wifi, Some(target.to_string_lossy().into_owned()), false, true,
        ).await.unwrap();
        assert_eq!(d.item(&torrent_id).unwrap().rec.read().unwrap().networks, wifi);

        let mut http = new_record(Kind::Http, "https://example.invalid/test", "http.bin".into(), &target);
        http.down_limit = 42_000;
        http.networks = wifi.clone();
        let http_id = d.insert(http, true).unwrap();
        let http_item = d.item(&http_id).unwrap();
        let ids = [http_id.clone(), torrent_id.clone()];
        d.save_record_change(&http_item, |r| r.status = Status::Queued).unwrap();
        assert!(d.set_download_networks(&ids, &wired).await.is_err());
        assert_eq!(d.item(&torrent_id).unwrap().rec.read().unwrap().networks, wifi);
        d.save_record_change(&http_item, |r| r.status = Status::Paused).unwrap();
        assert!(d.set_download_networks(&[torrent_id.clone(), "missing".into()], &wired).await.is_err());
        assert!(d.set_download_networks(&ids, &["missing".into()]).await.is_err());
        assert_eq!(http_item.rec.read().unwrap().networks, wifi);
        let list = dir.join("downloads.json");
        let saved = dir.join("downloads-original.json");
        std::fs::rename(&list, &saved).unwrap();
        std::fs::create_dir(&list).unwrap();
        std::fs::write(list.join("keep"), b"occupied").unwrap();
        assert!(d.set_download_networks(&ids, &wired).await.is_err());
        assert_eq!(http_item.rec.read().unwrap().networks, wifi);
        assert_eq!(d.item(&torrent_id).unwrap().rec.read().unwrap().networks, wifi);
        std::fs::remove_file(list.join("keep")).unwrap();
        std::fs::remove_dir(&list).unwrap();
        std::fs::rename(saved, list).unwrap();
        d.set_download_networks(&ids, &wired).await.unwrap();

        assert_eq!(http_item.rec.read().unwrap().down_limit, 42_000);
        assert_eq!(http_item.rec.read().unwrap().status, Status::Paused);
        // Follow the app's restart boundary. A held import can still be writing
        // its initial piece map even though no download worker has been claimed.
        d.stop_for_shutdown().await;
        let held = d.item(&torrent_id).unwrap();
        assert!(matches!(futures_util::poll!(Box::pin(d.torrents.wait_stopped(&held))), std::task::Poll::Ready(true)));
        drop(d);
        let reopened = Downloads::start(engine).await.unwrap();
        let torrent_item = reopened.item(&torrent_id).unwrap();
        {
            let r = torrent_item.rec.read().unwrap();
            assert_eq!(r.hold, Some(Hold::Files));
            assert_eq!(r.status, Status::Paused);
            assert_eq!(r.networks, wired);
        }
        assert_eq!(reopened.item(&http_id).unwrap().rec.read().unwrap().networks, wired);

        reopened.confirm_torrent(&torrent_id, vec![1], true).await.unwrap();
        assert!(torrent_item.idle(Duration::from_secs(5)).await);
        {
            let r = torrent_item.rec.read().unwrap();
            assert_eq!(r.status, Status::Queued);
            assert_eq!(r.wait, Some(Wait::Network), "unexpected fixture error: {:?}", r.error);
            assert_eq!(r.networks, wired);
            assert_eq!(r.attempts, 0);
        }
        reopened.pause(&torrent_id).await.unwrap();
        reopened.resume(&torrent_id).await.unwrap();
        assert!(torrent_item.idle(Duration::from_secs(5)).await);
        assert_eq!(torrent_item.rec.read().unwrap().networks, wired);
        assert_eq!(torrent_item.rec.read().unwrap().wait, Some(Wait::Network));
        drop(reopened);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_whole_file_retry_does_not_count_bytes_it_will_download_again() {
        let (d, dir) = test_downloads().await;
        let item = Item::new(new_record(Kind::Http, "https://example.invalid/file", "file".into(), &dir));
        item.rec.write().unwrap().attempts = MAX_ATTEMPTS - 1;
        d.failed(&item, anyhow!("connection dropped"), true);
        let rec = item.rec.read().unwrap();
        assert_eq!(rec.status, Status::Failed);
        assert_eq!(rec.attempts, MAX_ATTEMPTS);
        drop(rec);
        drop(d);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_missing_session_handle_can_be_rebuilt_for_picking_files_and_sharing() {
        let (d, dir) = test_downloads().await;
        let mut records = Vec::new();
        for (name, hold) in [("waiting.bin", Some(Hold::Files)), ("ready.bin", None)] {
            let path = dir.join(name);
            std::fs::write(&path, name).unwrap();
            let torrent = librqbit::create_torrent(&path, Default::default(), &librqbit::spawn_utils::BlockingSpawner::new(1)).await.unwrap();
            let source = dir.join(format!("{name}.torrent"));
            std::fs::write(&source, torrent.as_bytes().unwrap()).unwrap();
            let mut record = new_record(Kind::Torrent, source.to_str().unwrap(), name.into(), &dir);
            record.info_hash = Some(torrent.info_hash().as_string());
            record.torrent_destination = Some(dir.clone());
            record.file_prio = vec![1];
            record.hold = hold;
            record.status = if hold.is_some() { Status::Paused } else { Status::Done };
            records.push(record);
        }
        std::fs::write(dir.join("downloads.json"), serde_json::to_vec(&records).unwrap()).unwrap();
        let reopened = Downloads::start(d.engine.clone()).await.unwrap();
        for record in records {
            let item = reopened.item(&record.id).unwrap();
            if record.hold.is_some() {
                let detail = reopened.torrent_detail(&record.id).await.unwrap();
                assert_eq!(detail["files"][0]["path"], record.name);
            } else {
                reopened.resume(&record.id).await.unwrap();
                assert!(item.idle(Duration::from_secs(5)).await);
                assert_eq!(item.rec.read().unwrap().status, Status::Seeding);
                reopened.torrents.stop_sharing(&item);
            }
        }
        drop(reopened);
        drop(d);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn stale_queue_entries_and_concurrent_claims_cannot_start_extra_workers() {
        let (d, dir) = test_downloads().await;
        let a = Item::new(new_record(Kind::Http, "https://example.invalid/a", "a".into(), &dir));
        d.items.write().unwrap().push(a.clone());
        let queued = d.queue_line(&d.items.read().unwrap());
        assert!(d.pause_item(&a.id(), PauseReason::PauseAll).await.unwrap());
        assert!(d.claim(&queued[0], false).is_none());
        d.remove(&a.id(), false).await.unwrap();
        a.set_status(Status::Queued, None);
        assert!(d.claim(&queued[0], false).is_none());

        let b = Item::new(new_record(Kind::Http, "https://example.invalid/b", "b".into(), &dir));
        let c = Item::new(new_record(Kind::Http, "https://example.invalid/c", "c".into(), &dir));
        d.items.write().unwrap().extend([b.clone(), c.clone()]);
        let (b, c) = std::thread::scope(|scope| {
            let one = scope.spawn(|| d.claim(&b, false).is_some());
            let two = scope.spawn(|| d.claim(&c, false).is_some());
            (one.join().unwrap(), two.join().unwrap())
        });
        assert_ne!(b, c);
        drop(d);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn download_confirmation_survives_reload() {
        let mut torrent = new_record(Kind::Torrent, "example.torrent", "Example".into(), Path::new("."));
        torrent.status = Status::Paused;
        torrent.hold = Some(Hold::Files);
        let saved = serde_json::to_value(&torrent).unwrap();
        let restored: Record = serde_json::from_value(saved).unwrap();
        assert_eq!(restored.status, Status::Paused);
        assert_eq!(restored.hold, Some(Hold::Files));

        let mut link = new_record(Kind::Http, "https://example.invalid/file", "file".into(), Path::new("."));
        link.status = Status::Paused;
        let saved = serde_json::to_value(&link).unwrap();
        assert!(saved.get("hold").is_none());
        let mut old: Record = serde_json::from_value(saved).unwrap();
        old.restore_hold();
        assert_eq!(old.hold, None);
        old.error = Some("Choose a folder, or press play to save it in the usual one.".into());
        old.restore_hold();
        assert_eq!(old.hold, Some(Hold::Folder));
    }
}
