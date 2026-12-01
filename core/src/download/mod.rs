//! Downloads: HTTP(S) files split into chunks across the chosen networks, and torrents whose
//! peers spread across the tunnels.

mod extra;
mod http;
mod torrent;
pub mod udp_tracker;
pub use extra::Extra;

use crate::engine::Engine;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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
    Paused,
    /// Torrent finished and still sharing with other peers.
    Seeding,
    Done,
    Failed,
}

/// What is saved to downloads.json.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
}

pub struct Item {
    pub rec: RwLock<Record>,
    pub done: AtomicU64,
    pub rate: AtomicU64,
    pub peers: AtomicU64,
    pub up_rate: AtomicU64,
    /// librqbit's upload counter when last read (it restarts from 0 when the torrent restarts).
    up_seen: AtomicU64,
    /// Skipped files already cleared off the disk (see Torrents::tidy).
    tidy: std::sync::atomic::AtomicBool,
    /// Bytes each network delivered (link id -> bytes).
    pub per_link: Mutex<HashMap<String, u64>>,
    cancel: Mutex<Option<CancellationToken>>,
    last_done: AtomicU64,
}

impl Item {
    fn new(rec: Record) -> Arc<Item> {
        let done = match rec.kind {
            Kind::Http => {
                let n = rec.chunks_done.iter().filter(|d| **d).count() as u64;
                (n * rec.chunk_size).min(rec.total.unwrap_or(u64::MAX))
            }
            Kind::Torrent => 0,
        };
        Arc::new(Item {
            rec: RwLock::new(rec),
            done: AtomicU64::new(done),
            rate: AtomicU64::new(0),
            peers: AtomicU64::new(0),
            up_rate: AtomicU64::new(0),
            up_seen: AtomicU64::new(0),
            tidy: std::sync::atomic::AtomicBool::new(false),
            per_link: Mutex::new(HashMap::new()),
            cancel: Mutex::new(None),
            last_done: AtomicU64::new(done),
        })
    }

    pub fn id(&self) -> String {
        self.rec.read().unwrap().id.clone()
    }

    fn set_status(&self, s: Status, error: Option<String>) {
        let mut r = self.rec.write().unwrap();
        r.status = s;
        r.error = error;
    }

    pub fn credit(&self, link: &str, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
        *self.per_link.lock().unwrap().entry(link.to_string()).or_default() += n;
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
    /// Place in the waiting line (1 = next), for queued torrents.
    pub queue_pos: Option<usize>,
}

pub struct Downloads {
    pub engine: Arc<Engine>,
    items: RwLock<Vec<Arc<Item>>>,
    torrents: torrent::Torrents,
    save_lock: Mutex<()>,
}

impl Downloads {
    pub async fn start(engine: Arc<Engine>) -> Result<Arc<Downloads>> {
        let records: Vec<Record> = crate::store::read_json(&engine.dir.join("downloads.json")).unwrap_or_default();
        let d = Arc::new(Downloads {
            torrents: torrent::Torrents::new(engine.clone()),
            engine,
            items: RwLock::new(records.into_iter().map(Item::new).collect()),
            save_lock: Mutex::new(()),
        });
        // Anything that was running when the app closed carries on; paused stays paused.
        for item in d.items.read().unwrap().clone() {
            let st = item.rec.read().unwrap().status.clone();
            if matches!(st, Status::Running | Status::Queued) {
                d.clone().run(item);
            }
        }
        // Finished torrents: share again the ones that were sharing, and make sure the rest stay
        // quiet (librqbit restores every torrent it knew, sharing or not).
        let finished: Vec<Arc<Item>> = d
            .items
            .read()
            .unwrap()
            .iter()
            .filter(|i| {
                let r = i.rec.read().unwrap();
                r.kind == Kind::Torrent && matches!(r.status, Status::Seeding | Status::Done | Status::Paused | Status::Failed | Status::Queued)
            })
            .cloned()
            .collect();
        if !finished.is_empty() {
            let d2 = d.clone();
            tokio::spawn(async move {
                // the torrent engine starts on first use; start it now so it can be told
                if d2.torrents.ensure_session(&d2.default_dir()).await.is_err() {
                    return;
                }
                for i in finished {
                    let st = i.rec.read().unwrap().status.clone();
                    // it may have been started from the queue meanwhile; leave those alone
                    if matches!(st, Status::Running) {
                        continue;
                    }
                    let seeding = st == Status::Seeding;
                    let res = if seeding { d2.torrents.start_sharing(&i).await } else { d2.torrents.stop_sharing(&i).await; Ok(()) };
                    if let Err(e) = res {
                        tracing::warn!("{}: {e:#}", i.rec.read().unwrap().name);
                    }
                }
            });
        }
        tokio::spawn(sampler(Arc::downgrade(&d)));
        Ok(d)
    }

    pub fn default_dir(&self) -> PathBuf {
        self.engine
            .settings()
            .download_dir
            .map(PathBuf::from)
            .or_else(|| dirs_downloads())
            .unwrap_or_else(|| self.engine.dir.join("downloads"))
    }

    /// Saves the list. One save at a time, so two can't interleave and lose a change.
    pub fn save(&self) {
        let _g = self.save_lock.lock().unwrap();
        if self.engine.frozen.load(Ordering::SeqCst) {
            return;
        }
        let recs: Vec<Record> = self.items.read().unwrap().iter().map(|i| i.rec.read().unwrap().clone()).collect();
        let bytes = serde_json::to_vec_pretty(&recs).unwrap_or_default();
        if let Err(e) = crate::store::write_atomic(&self.engine.dir.join("downloads.json"), &bytes) {
            tracing::error!("downloads not saved: {e:#}");
        }
    }

    pub fn list(&self) -> Vec<View> {
        let items = self.items.read().unwrap();
        let line = self.queue_line(&items);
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
                    status: r.status.clone(),
                    error: r.error.clone(),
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
                    queue_pos: line.iter().position(|q| Arc::ptr_eq(q, i)).map(|p| p + 1),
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

    /// Size of a link's file as the server reports it (None = unknown), asked through a network.
    pub async fn probe(&self, url: &str, extra: Option<&Extra>) -> Result<Option<u64>> {
        Ok(http::prepare(self, url, &[], &self.default_dir(), extra).await?.total)
    }

    /// Like `add`, with the cookies and referrer of the browser page that started the download.
    pub async fn add_with(self: &Arc<Self>, source: &str, networks: Vec<String>, dir: Option<String>, paused: bool, extra: Option<Extra>) -> Result<String> {
        let extra = extra.map(std::sync::Arc::new);
        let source = source.trim();
        let dir = dir.map(PathBuf::from).unwrap_or_else(|| self.default_dir());
        std::fs::create_dir_all(&dir)?;
        let rec = if source.starts_with("magnet:") || source.ends_with(".torrent") && !source.starts_with("http") {
            self.torrents.prepare(source, &dir).await?
        } else if source.starts_with("http://") || source.starts_with("https://") {
            http::prepare(self, source, &networks, &dir, extra.as_deref()).await?
        } else {
            return Err(anyhow!("Paste an http(s) link, a magnet link, or open a .torrent file"));
        };
        let rec = Record { networks, extra, ..rec };
        Ok(self.insert(rec, paused))
    }

    /// Adds a .torrent file's contents.
    pub async fn add_torrent_file(self: &Arc<Self>, name: &str, bytes: Vec<u8>, dir: Option<String>, paused: bool) -> Result<String> {
        let dir = dir.map(PathBuf::from).unwrap_or_else(|| self.default_dir());
        std::fs::create_dir_all(&dir)?;
        let path = self.engine.dir.join("torrents").join(format!("{}.torrent", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(&path, &bytes)?;
        let mut rec = self.torrents.prepare(path.to_str().unwrap(), &dir).await?;
        if rec.name.is_empty() {
            rec.name = name.trim_end_matches(".torrent").to_string();
        }
        Ok(self.insert(rec, paused))
    }

    fn insert(self: &Arc<Self>, rec: Record, paused: bool) -> String {
        let id = rec.id.clone();
        let item = Item::new(rec);
        self.items.write().unwrap().insert(0, item.clone());
        if paused {
            item.set_status(Status::Paused, None);
        } else {
            self.clone().run(item);
        }
        self.save();
        id
    }

    /// Queued torrents, next to start first (the list is newest first).
    fn queue_line(&self, items: &[Arc<Item>]) -> Vec<Arc<Item>> {
        items
            .iter()
            .rev()
            .filter(|i| {
                let r = i.rec.read().unwrap();
                r.kind == Kind::Torrent && r.status == Status::Queued
            })
            .cloned()
            .collect()
    }

    /// Whether another torrent may download now.
    fn torrent_slot_free(&self, me: &Arc<Item>) -> bool {
        let max = self.engine.settings().max_active_torrents as usize;
        if max == 0 {
            return true;
        }
        let running = self
            .items
            .read()
            .unwrap()
            .iter()
            .filter(|i| !Arc::ptr_eq(i, me))
            .filter(|i| {
                let r = i.rec.read().unwrap();
                r.kind == Kind::Torrent && r.status == Status::Running
            })
            .count();
        running < max
    }

    /// Starts waiting torrents while there's room.
    pub fn kick(self: &Arc<Self>) {
        let line = self.queue_line(&self.items.read().unwrap());
        for item in line {
            if !self.torrent_slot_free(&item) {
                break;
            }
            self.clone().run(item);
        }
        self.save();
    }

    fn run(self: Arc<Self>, item: Arc<Item>) {
        let kind = item.rec.read().unwrap().kind;
        if kind == Kind::Torrent && !self.torrent_slot_free(&item) {
            item.set_status(Status::Queued, None);
            return;
        }
        self.run_now(item);
    }

    fn run_now(self: Arc<Self>, item: Arc<Item>) {
        let kind = item.rec.read().unwrap().kind;
        let token = CancellationToken::new();
        *item.cancel.lock().unwrap() = Some(token.clone());
        item.tidy.store(false, Ordering::Relaxed);
        item.set_status(Status::Running, None);
        tokio::spawn(async move {
            let res = match kind {
                Kind::Http => http::run(&self, &item, token.clone()).await,
                Kind::Torrent => self.torrents.run(&item, token.clone()).await,
            };
            if token.is_cancelled() {
                self.save();
                return; // paused or removed: the caller set the status
            }
            match res {
                Ok(()) => {
                    let seed = kind == Kind::Torrent && !self.ratio_reached(&item);
                    if kind == Kind::Torrent && !seed {
                        self.torrents.stop_sharing(&item).await;
                    }
                    item.set_status(if seed { Status::Seeding } else { Status::Done }, None);
                    self.engine.emit("info", format!("Finished {}", item.rec.read().unwrap().name));
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    self.engine.emit("error", format!("{}: {msg}", item.rec.read().unwrap().name));
                    item.set_status(Status::Failed, Some(msg));
                }
            }
            item.rate.store(0, Ordering::Relaxed);
            self.save();
            if kind == Kind::Torrent {
                self.kick();
            }
        });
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
        let r = item.rec.read().unwrap();
        match (self.ratio_limit(&r), r.total) {
            (Some(lim), Some(t)) if t > 0 => r.uploaded as f64 / t as f64 >= lim,
            _ => false,
        }
    }

    pub async fn pause(self: &Arc<Self>, id: &str) -> Result<()> {
        let item = self.item(id)?;
        let st = item.rec.read().unwrap().status.clone();
        if st == Status::Seeding {
            // "Stop sharing": it stays finished
            self.torrents.stop_sharing(&item).await;
            item.set_status(Status::Done, None);
            item.up_rate.store(0, Ordering::Relaxed);
            self.save();
            return Ok(());
        }
        if let Some(t) = item.cancel.lock().unwrap().take() {
            t.cancel();
        }
        item.set_status(Status::Paused, None);
        item.rate.store(0, Ordering::Relaxed);
        item.up_rate.store(0, Ordering::Relaxed);
        self.save();
        if item.rec.read().unwrap().kind == Kind::Torrent {
            self.kick();
        }
        Ok(())
    }

    pub async fn resume(self: &Arc<Self>, id: &str) -> Result<()> {
        let item = self.item(id)?;
        let (st, kind) = {
            let r = item.rec.read().unwrap();
            (r.status.clone(), r.kind)
        };
        match st {
            Status::Running | Status::Seeding | Status::Queued => return Ok(()),
            Status::Done if kind == Kind::Http => return Ok(()),
            Status::Done => {
                // share a finished torrent again
                self.torrents.start_sharing(&item).await?;
                item.set_status(Status::Seeding, None);
            }
            _ => self.clone().run(item),
        }
        self.save();
        Ok(())
    }

    /// Starts a queued torrent now, ahead of the line and past the limit.
    pub fn force_start(self: &Arc<Self>, id: &str) -> Result<()> {
        let item = self.item(id)?;
        if item.rec.read().unwrap().status != Status::Queued {
            return Ok(());
        }
        self.clone().run_now(item);
        Ok(())
    }

    /// Changes a torrent's per-file priorities (0 skip .. 3 maximum).
    pub async fn set_file_priority(&self, id: &str, files: &[usize], prio: u8) -> Result<()> {
        let item = self.item(id)?;
        let unskipped;
        let rec = {
            let mut r = item.rec.write().unwrap();
            if r.kind != Kind::Torrent {
                return Err(anyhow!("only torrents have files"));
            }
            let n = r.file_prio.len();
            let mut next = r.file_prio.clone();
            for &f in files {
                if f < n {
                    next[f] = prio.min(3);
                }
            }
            unskipped = next.iter().zip(&r.file_prio).any(|(n, o)| *o == 0 && *n > 0);
            if next.iter().all(|p| *p == 0) {
                return Err(anyhow!("Keep at least one file, or remove the torrent instead"));
            }
            r.file_prio = next;
            r.clone()
        };
        self.torrents.apply_files(&rec).await?;
        if unskipped && item.rec.read().unwrap().status == Status::Running {
            // its file may have been cleared off the disk: have librqbit open it again
            self.torrents.reopen(&rec).await?;
        }
        item.tidy.store(false, Ordering::Relaxed);
        // skipping files can make a running torrent finished, and un-skipping a finished one not
        let total = self.torrents.selected_bytes(&rec);
        if let Some(t) = total {
            item.rec.write().unwrap().total = Some(t);
        }
        let st = item.rec.read().unwrap().status.clone();
        if matches!(st, Status::Done | Status::Seeding) && total.is_some_and(|t| item.done.load(Ordering::Relaxed) < t) {
            self.torrents.stop_sharing(&item).await;
            item.set_status(Status::Paused, None);
        }
        self.save();
        Ok(())
    }

    pub fn set_limits(&self, id: &str, down: u64, up: u64, ratio: Option<f64>) -> Result<()> {
        let item = self.item(id)?;
        {
            let mut r = item.rec.write().unwrap();
            r.down_limit = down;
            r.up_limit = up;
            r.ratio_limit = ratio;
        }
        self.torrents.apply_live(&item.rec.read().unwrap());
        self.save();
        Ok(())
    }

    pub fn torrent_detail(&self, id: &str) -> Result<serde_json::Value> {
        let item = self.item(id)?;
        let rec = item.rec.read().unwrap().clone();
        if rec.kind != Kind::Torrent {
            return Err(anyhow!("only torrents have details"));
        }
        Ok(self.torrents.detail(&rec))
    }

    pub async fn remove(self: &Arc<Self>, id: &str, delete_files: bool) -> Result<()> {
        let item = self.item(id)?;
        if let Some(t) = item.cancel.lock().unwrap().take() {
            t.cancel();
        }
        let rec = item.rec.read().unwrap().clone();
        match rec.kind {
            Kind::Torrent => self.torrents.remove(&rec, delete_files).await,
            Kind::Http => {
                let path = PathBuf::from(&rec.dir).join(&rec.name);
                let _ = std::fs::remove_file(http::part_path(&path));
                if delete_files {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        self.items.write().unwrap().retain(|i| i.id() != id);
        self.save();
        if rec.kind == Kind::Torrent {
            self.kick();
        }
        Ok(())
    }

    /// Where a finished download is on disk.
    pub fn path_of(&self, id: &str) -> Result<PathBuf> {
        let r = self.item(id)?.rec.read().unwrap().clone();
        Ok(PathBuf::from(r.dir).join(r.name))
    }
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
        for i in d.items.read().unwrap().iter() {
            let done = i.done.load(Ordering::Relaxed);
            let prev = i.last_done.swap(done, Ordering::Relaxed);
            if i.rec.read().unwrap().kind == Kind::Http {
                i.rate.store(done.saturating_sub(prev), Ordering::Relaxed);
            }
        }
        let items = d.items.read().unwrap().clone();
        d.torrents.refresh(&items);
        // finished torrents that reached their share ratio stop sharing
        for i in &items {
            if i.rec.read().unwrap().status == Status::Seeding && d.ratio_reached(i) {
                let r = i.rec.read().unwrap().clone();
                d.torrents.stop_sharing(i).await;
                i.set_status(Status::Done, None);
                i.up_rate.store(0, Ordering::Relaxed);
                d.engine.emit("info", format!("{} reached its share ratio and stopped sharing", r.name));
                d.save();
            }
        }
        tick += 1;
        if tick % 5 == 0 {
            d.save(); // HTTP chunk progress, so a crash loses at most a few seconds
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
        networks: vec![],
        added: chrono::Utc::now().timestamp_millis(),
        url: None,
        chunk_size: 0,
        chunks_done: vec![],
        ranges: false,
        info_hash: None,
        file_prio: vec![],
        down_limit: 0,
        up_limit: 0,
        ratio_limit: None,
        uploaded: 0,
        extra: None,
    }
}
