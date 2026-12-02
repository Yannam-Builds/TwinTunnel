//! Torrents, with librqbit (vendored, see vendor/librqbit/PATCHED.md).
//!
//! Every peer connection and HTTP tracker request goes through the app's own SOCKS5 proxy, so
//! peers spread across the tunnels. UDP trackers are announced by the app itself through a tunnel
//! (librqbit's own UDP client would go around the proxy), and DHT and local discovery are off
//! for the same reason.

use super::udp_tracker::{self, Announce};
use super::{new_record, Item, Kind, Record, Status};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::sync::Mutex;
use std::time::Instant;
use crate::engine::Engine;
use anyhow::{anyhow, bail, Context, Result};
use librqbit::api::TorrentIdOrHash;
use librqbit::{AddTorrent, AddTorrentOptions, ConnectionOptions, Session, SessionOptions, SessionPersistenceConfig};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

pub(super) struct Torrents {
    engine: Arc<Engine>,
    session: OnceCell<Arc<Session>>,
    /// Last UDP announce result per torrent (info hash) and tracker URL.
    trackers: Trackers,
    /// Previous per-peer byte counters, to show each peer's speed: key "hash addr".
    peer_prev: Mutex<HashMap<String, (Instant, u64, u64)>>,
}

pub(super) type Trackers = Arc<Mutex<HashMap<String, HashMap<String, TrackerInfo>>>>;

#[derive(Clone, Default, serde::Serialize)]
pub(super) struct TrackerInfo {
    pub status: String,
    pub peers: usize,
    pub via: Option<String>,
    pub at: i64,
}

/// Every tracker named by a magnet link or a .torrent file, in order.
fn all_trackers(source: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    if source.starts_with("magnet:") {
        if let Ok(u) = url::Url::parse(source) {
            out.extend(u.query_pairs().filter(|(k, _)| k == "tr").map(|(_, v)| v.to_string()));
        }
    } else if let Ok(bytes) = std::fs::read(source) {
        if let Ok(t) = librqbit::torrent_from_bytes(&bytes) {
            if let Some(a) = &t.announce {
                out.push(String::from_utf8_lossy(a.as_ref()).into());
            }
            for tier in &t.announce_list {
                for a in tier {
                    out.push(String::from_utf8_lossy(a.as_ref()).into());
                }
            }
        }
    }
    let mut seen = HashSet::new();
    out.retain(|t| seen.insert(t.clone()));
    out
}

fn nz(bps: u64) -> Option<NonZeroU32> {
    NonZeroU32::new(bps.min(u32::MAX as u64) as u32)
}

/// Download order for librqbit: higher priority first, then by name like librqbit does.
fn file_order(prio: &[u8], names: &[String]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..names.len()).collect();
    idx.sort_by(|a, b| {
        let pa = prio.get(*a).copied().unwrap_or(1);
        let pb = prio.get(*b).copied().unwrap_or(1);
        pb.cmp(&pa).then_with(|| names[*a].cmp(&names[*b]))
    });
    idx
}

fn hex20(h: &str) -> Option<[u8; 20]> {
    let b = hex::decode(h).ok()?;
    b.try_into().ok()
}

fn new_peer_id() -> [u8; 20] {
    let mut peer_id = *b"-TT0100-000000000000";
    for b in peer_id[8..].iter_mut() {
        *b = b"0123456789abcdef"[rand::random::<u8>() as usize % 16];
    }
    peer_id
}

/// Asks every udp tracker at once (each through the network the balancer picks) for peers.
async fn udp_peers(engine: &Arc<Engine>, trackers: &[url::Url], info_hash: [u8; 20]) -> Vec<std::net::SocketAddr> {
    let a = Announce { info_hash, peer_id: new_peer_id(), downloaded: 0, left: 1, uploaded: 0 };
    let asks = trackers.iter().filter(|t| t.scheme() == "udp").map(|t| {
        let (engine, a) = (engine.clone(), &a);
        async move {
            let link = engine.pick(&[])?;
            match tokio::time::timeout(Duration::from_secs(12), udp_tracker::announce(&link, t, a)).await {
                Ok(Ok((peers, _))) => Some(peers),
                Ok(Err(e)) => {
                    tracing::info!("udp tracker {t} via {}: {e:#}", link.name());
                    None
                }
                Err(_) => {
                    tracing::info!("udp tracker {t} via {}: no answer in 12 s", link.name());
                    None
                }
            }
        }
    });
    let mut out: Vec<std::net::SocketAddr> = futures_util::future::join_all(asks).await.into_iter().flatten().flatten().collect();
    out.sort();
    out.dedup();
    out
}

/// udp:// trackers named by a magnet link or a .torrent file.
fn udp_trackers(source: &str) -> Vec<url::Url> {
    let mut out = vec![];
    if source.starts_with("magnet:") {
        if let Ok(u) = url::Url::parse(source) {
            out.extend(u.query_pairs().filter(|(k, _)| k == "tr").filter_map(|(_, v)| url::Url::parse(&v).ok()));
        }
    } else if let Ok(bytes) = std::fs::read(source) {
        if let Ok(t) = librqbit::torrent_from_bytes(&bytes) {
            let mut urls: Vec<String> = vec![];
            if let Some(a) = &t.announce {
                urls.push(String::from_utf8_lossy(a.as_ref()).into());
            }
            {
                for tier in &t.announce_list {
                    for a in tier {
                        urls.push(String::from_utf8_lossy(a.as_ref()).into());
                    }
                }
            }
            out.extend(urls.iter().filter_map(|s| url::Url::parse(s).ok()));
        }
    }
    out.retain(|u| u.scheme() == "udp");
    out.dedup();
    out
}

impl Torrents {
    pub fn new(engine: Arc<Engine>) -> Torrents {
        Torrents { engine, session: OnceCell::new(), trackers: Arc::default(), peer_prev: Mutex::new(HashMap::new()) }
    }

    async fn session(&self, dir: &Path) -> Result<Arc<Session>> {
        self.session
            .get_or_try_init(|| async {
                let listen = self.engine.settings().listen;
                let opts = SessionOptions {
                    dht: None,
                    disable_local_service_discovery: true,
                    skip_udp_trackers: true,
                    listen: None, // nobody could reach us through the tunnels anyway
                    connect: Some(ConnectionOptions {
                        proxy_url: Some(format!("socks5://{listen}")),
                        enable_tcp: true,
                        peer_opts: None,
                    }),
                    fastresume: true,
                    persistence: Some(SessionPersistenceConfig::Json { folder: Some(self.engine.dir.join("torrents-state")) }),
                    ..Default::default()
                };
                let cfg = self.engine.settings();
                let opts = SessionOptions {
                    ratelimits: librqbit::limits::LimitsConfig { download_bps: nz(cfg.torrent_down_limit), upload_bps: nz(cfg.torrent_up_limit) },
                    ..opts
                };
                Session::new_with_opts(dir.to_path_buf(), opts).await.context("could not start the torrent engine")
            })
            .await
            .cloned()
    }

    /// Adds the torrent paused, to learn its name and size before the download is listed.
    pub async fn prepare(&self, source: &str, dir: &Path) -> Result<Record> {
        let session = self.session(dir).await?;
        let add = if source.starts_with("magnet:") {
            AddTorrent::from_url(source.to_string())
        } else {
            AddTorrent::from_bytes(std::fs::read(source).context("could not read the .torrent file")?)
        };
        // UDP trackers are skipped inside librqbit (they would leave outside the tunnels) and DHT is
        // off, so a magnet whose trackers are all udp:// would find no peer to get its file list
        // from. Ask those trackers through the tunnels first and hand librqbit the peers.
        let initial_peers = match librqbit::Magnet::parse(source).ok().and_then(|m| m.as_id20()) {
            Some(h) if source.starts_with("magnet:") => {
                let peers = udp_peers(&self.engine, &udp_trackers(source), h.0).await;
                tracing::info!("magnet: {} peer(s) from udp trackers before fetching the file list", peers.len());
                (!peers.is_empty()).then_some(peers)
            }
            _ => None,
        };
        let opts = AddTorrentOptions {
            paused: true,
            initial_peers,
            // multi-file torrents get their own folder, like other torrent apps
            output_root: Some(dir.to_string_lossy().into()),
            // nothing picked yet: no file gets its full size reserved on disk before the user
            // has chosen (a 50 GB pack shouldn't need 50 GB free to show its file list)
            only_files: Some(vec![]),
            overwrite: true,
            ..Default::default()
        };
        let handle = tokio::time::timeout(Duration::from_secs(90), session.add_torrent(add, Some(opts)))
            .await
            .map_err(|_| anyhow!("couldn't get this magnet link's details from any peer (90 s). Check that a network is up"))??
            .into_handle()
            .ok_or_else(|| anyhow!("librqbit returned no torrent"))?;
        let name = handle.name().unwrap_or_else(|| "torrent".into());
        let mut rec = new_record(Kind::Torrent, source, name, dir);
        rec.info_hash = Some(handle.info_hash().as_string());
        rec.total = handle.with_metadata(|m| m.file_infos.iter().map(|f| f.len).sum::<u64>()).ok();
        rec.file_prio = vec![1; handle.with_metadata(|m| m.file_infos.len()).unwrap_or(0)];
        Ok(rec)
    }

    pub async fn ensure_session(&self, dir: &Path) -> Result<()> {
        self.session(dir).await.map(|_| ())
    }

    fn names(h: &librqbit::ManagedTorrent) -> Vec<String> {
        h.with_metadata(|m| m.file_infos.iter().map(|f| f.relative_filename.to_string_lossy().replace('\\', "/")).collect())
            .unwrap_or_default()
    }

    /// Tells librqbit which files to skip, from the record's priorities.
    pub async fn apply_files(&self, rec: &Record) -> Result<()> {
        let (Some(session), Some(h)) = (self.session.get(), self.handle(rec)) else { return Ok(()) };
        let want: HashSet<usize> = rec.file_prio.iter().enumerate().filter(|(_, p)| **p > 0).map(|(i, _)| i).collect();
        if want.is_empty() {
            return Ok(());
        }
        let now: HashSet<usize> = match h.only_files() {
            Some(v) => v.into_iter().collect(),
            None => (0..rec.file_prio.len()).collect(),
        };
        if now != want {
            // librqbit refuses while it's still checking what's on disk
            tokio::time::timeout(Duration::from_secs(120), h.wait_until_initialized())
                .await
                .map_err(|_| anyhow!("still checking the files on disk; try again in a moment"))??;
            session.update_only_files(&h, &want).await.context("couldn't change which files download")?;
        }
        if let Some(live) = h.live() {
            live.set_file_order(file_order(&rec.file_prio, &Self::names(&h)));
        }
        Ok(())
    }

    /// Puts this torrent's own speed limits and file order on its running state right away.
    pub fn apply_live(&self, rec: &Record) {
        let Some(h) = self.handle(rec) else { return };
        let Some(l) = h.live() else { return };
        l.ratelimits().set_download_bps(nz(rec.down_limit));
        l.ratelimits().set_upload_bps(nz(rec.up_limit));
        if !rec.file_prio.is_empty() {
            l.set_file_order(file_order(&rec.file_prio, &Self::names(&h)));
        }
    }

    /// librqbit creates every file of a torrent, picked or not. Removes the skipped ones that are
    /// still empty (and folders left empty), so only what was picked shows up on disk.
    pub fn tidy(&self, rec: &Record) -> bool {
        let Some(h) = self.handle(rec) else { return false };
        if h.live().is_none() || !rec.file_prio.contains(&0) {
            return h.live().is_some();
        }
        let root = h.output_folder().to_path_buf();
        let progress = h.stats().file_progress;
        let paths: Vec<std::path::PathBuf> = h
            .with_metadata(|m| {
                m.file_infos
                    .iter()
                    .enumerate()
                    // skipped, and none of its pieces are here
                    .filter(|(i, f)| rec.file_prio.get(*i) == Some(&0) && !f.attrs.padding && progress.get(*i).copied().unwrap_or(1) == 0)
                    .map(|(_, f)| root.join(&f.relative_filename))
                    .collect()
            })
            .unwrap_or_default();
        for p in paths {
            if std::fs::remove_file(&p).is_ok() {
                let mut dir = p.parent();
                while let Some(d) = dir {
                    if d == root || !d.starts_with(&root) || std::fs::remove_dir(d).is_err() {
                        break;
                    }
                    dir = d.parent();
                }
            }
        }
        true
    }

    /// Restarts a running torrent in librqbit so files it had skipped are opened again.
    pub async fn reopen(&self, rec: &Record) -> Result<()> {
        let (Some(s), Some(h)) = (self.session.get(), self.handle(rec)) else { return Ok(()) };
        if h.is_paused() {
            return Ok(());
        }
        s.pause(&h).await?;
        s.unpause(&h).await?;
        h.wait_until_initialized().await?;
        self.apply_live(rec);
        Ok(())
    }

    /// Bytes of the files that are not skipped.
    pub fn selected_bytes(&self, rec: &Record) -> Option<u64> {
        let h = self.handle(rec)?;
        h.with_metadata(|m| {
            m.file_infos.iter().enumerate().filter(|(i, _)| rec.file_prio.get(*i).copied().unwrap_or(1) > 0).map(|(_, f)| f.len).sum()
        })
        .ok()
    }

    /// Pauses a finished torrent in librqbit so it stops sharing, and stops announcing it.
    pub async fn stop_sharing(&self, item: &Item) {
        if let Some(t) = item.cancel.lock().unwrap().take() {
            t.cancel();
        }
        let rec = item.rec.read().unwrap().clone();
        if let (Some(s), Some(h)) = (self.session.get(), self.handle(&rec)) {
            if !h.is_paused() {
                let _ = s.pause(&h).await;
            }
        }
    }

    /// Shares a finished torrent again: unpauses it and announces to its trackers.
    pub async fn start_sharing(&self, item: &Item) -> Result<()> {
        let rec = item.rec.read().unwrap().clone();
        let session = self.session(Path::new(&rec.dir)).await?;
        let h = self.handle(&rec).ok_or_else(|| anyhow!("the torrent engine doesn't know this torrent any more; remove it and add it again"))?;
        h.wait_until_initialized().await?;
        if h.is_paused() {
            session.unpause(&h).await?;
        }
        self.apply_live(&rec);
        let token = CancellationToken::new();
        if let Some(old) = item.cancel.lock().unwrap().replace(token.clone()) {
            old.cancel();
        }
        tokio::spawn(announce_loop(self.engine.clone(), h, udp_trackers(&rec.source), self.trackers.clone(), token));
        Ok(())
    }

    /// Everything the details panel shows.
    pub fn detail(&self, rec: &Record) -> Value {
        let hash = rec.info_hash.clone().unwrap_or_default();
        let Some(h) = self.handle(rec) else {
            return json!({ "files": [], "peers": [], "trackers": self.tracker_rows(rec), "pieces": null, "pieceCount": 0 });
        };
        let st = h.stats();
        let files: Vec<Value> = h
            .with_metadata(|m| {
                m.file_infos
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        json!({
                            "index": i,
                            "path": f.relative_filename.to_string_lossy().replace('\\', "/"),
                            "size": f.len,
                            "done": st.file_progress.get(i).copied().unwrap_or(0),
                            "priority": rec.file_prio.get(i).copied().unwrap_or(1),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let live = h.live();
        let mut peers: Vec<Value> = vec![];
        let mut pieces: Option<Vec<f32>> = None;
        let mut piece_count = 0usize;
        if let Some(live) = &live {
            let snap = serde_json::to_value(live.per_peer_stats_snapshot(Default::default())).unwrap_or_default();
            let routes = self.engine.routes.lock().unwrap().clone();
            let now = Instant::now();
            let mut prev = self.peer_prev.lock().unwrap();
            if let Some(map) = snap.get("peers").and_then(|p| p.as_object()) {
                for (addr, p) in map {
                    let c = &p["counters"];
                    let got = c["fetched_bytes"].as_u64().unwrap_or(0);
                    let sent = c["uploaded_bytes"].as_u64().unwrap_or(0);
                    let key = format!("{hash} {addr}");
                    let (down, up) = match prev.insert(key, (now, got, sent)) {
                        Some((t, g, s)) => {
                            let secs = now.duration_since(t).as_secs_f64().max(0.2);
                            ((got.saturating_sub(g) as f64 / secs) as u64, (sent.saturating_sub(s) as f64 / secs) as u64)
                        }
                        None => (0, 0),
                    };
                    peers.push(json!({
                        "addr": addr,
                        "client": p["client_name"],
                        "downloaded": got,
                        "uploaded": sent,
                        "down": down,
                        "up": up,
                        "pieces": c["downloaded_and_checked_pieces"],
                        "via": routes.get(addr),
                    }));
                }
            }
            prev.retain(|_, (t, _, _)| now.duration_since(*t) < Duration::from_secs(30));
            peers.sort_by_key(|p| std::cmp::Reverse(p["down"].as_u64().unwrap_or(0) + p["downloaded"].as_u64().unwrap_or(0) / 1000));
            if let Some(have) = live.have_pieces() {
                piece_count = have.len();
                let buckets = have.len().min(240).max(1);
                let mut v = vec![0f32; buckets];
                for (b, slot) in v.iter_mut().enumerate() {
                    let lo = b * have.len() / buckets;
                    let hi = ((b + 1) * have.len() / buckets).max(lo + 1).min(have.len());
                    let n = hi.saturating_sub(lo).max(1);
                    *slot = have[lo..hi].iter().filter(|x| **x).count() as f32 / n as f32;
                }
                pieces = Some(v);
            }
        }
        json!({
            "files": files,
            "peers": peers,
            "trackers": self.tracker_rows(rec),
            "pieces": pieces,
            "pieceCount": piece_count,
            "pieceSize": h.with_metadata(|m| m.info.lengths().default_piece_length()).ok(),
            "infoHash": hash,
            "savePath": rec.dir,
        })
    }

    fn tracker_rows(&self, rec: &Record) -> Vec<Value> {
        let hash = rec.info_hash.clone().unwrap_or_default();
        let known = self.trackers.lock().unwrap().get(&hash).cloned().unwrap_or_default();
        all_trackers(&rec.source)
            .into_iter()
            .map(|url| {
                let udp = url.starts_with("udp://");
                match known.get(&url) {
                    Some(t) => json!({ "url": url, "status": t.status, "peers": t.peers, "via": t.via, "at": t.at }),
                    None if udp => json!({ "url": url, "status": "Not contacted yet", "peers": null, "via": null, "at": null }),
                    None => json!({ "url": url, "status": "Handled by the torrent engine, through the tunnels", "peers": null, "via": null, "at": null }),
                }
            })
            .collect()
    }

    fn handle(&self, rec: &Record) -> Option<Arc<librqbit::ManagedTorrent>> {
        let s = self.session.get()?;
        let h = librqbit::dht::Id20::from_bytes(&hex20(rec.info_hash.as_ref()?)?).ok()?;
        s.get(TorrentIdOrHash::Hash(h))
    }

    pub async fn run(&self, item: &Arc<Item>, cancel: CancellationToken) -> Result<()> {
        let rec = item.rec.read().unwrap().clone();
        let session = self.session(Path::new(&rec.dir)).await?;
        let handle = match self.handle(&rec) {
            Some(h) => h,
            None => {
                // not in librqbit's own records (e.g. its state folder was cleared): add again
                let add = if rec.source.starts_with("magnet:") {
                    AddTorrent::from_url(rec.source.clone())
                } else {
                    AddTorrent::from_bytes(std::fs::read(&rec.source).context("the .torrent file is gone")?)
                };
                let opts = AddTorrentOptions {
                    output_root: Some(rec.dir.clone()),
                    overwrite: true,
                    only_files: (!rec.file_prio.is_empty() && rec.file_prio.contains(&0))
                        .then(|| rec.file_prio.iter().enumerate().filter(|(_, p)| **p > 0).map(|(i, _)| i).collect()),
                    ..Default::default()
                };
                session.add_torrent(add, Some(opts)).await?.into_handle().ok_or_else(|| anyhow!("librqbit returned no torrent"))?
            }
        };
        // It was added paused (to show its name and size first). Let librqbit finish checking
        // what's already on disk, which ends in the paused state, and then start it.
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            r = handle.wait_until_initialized() => r?,
        }
        self.apply_files(&rec).await?;
        if handle.is_paused() {
            session.unpause(&handle).await?;
        }
        self.apply_live(&rec);
        tokio::spawn(announce_loop(self.engine.clone(), handle.clone(), udp_trackers(&rec.source), self.trackers.clone(), cancel.clone()));
        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = session.pause(&handle).await;
                    return Ok(());
                }
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
            let st = handle.stats();
            if let Some(e) = st.error {
                bail!(e);
            }
            if st.finished {
                item.done.store(st.total_bytes, Ordering::Relaxed);
                return Ok(());
            }
        }
    }

    /// Copies librqbit's progress into the items once a second.
    pub fn refresh(&self, items: &[Arc<Item>]) {
        if let Some(s) = self.session.get() {
            let cfg = self.engine.settings();
            if s.ratelimits.get_download_bps() != nz(cfg.torrent_down_limit) {
                s.ratelimits.set_download_bps(nz(cfg.torrent_down_limit));
            }
            if s.ratelimits.get_upload_bps() != nz(cfg.torrent_up_limit) {
                s.ratelimits.set_upload_bps(nz(cfg.torrent_up_limit));
            }
        }
        for item in items {
            let rec = item.rec.read().unwrap();
            if rec.kind != Kind::Torrent {
                continue;
            }
            let Some(h) = self.handle(&rec) else { continue };
            drop(rec);
            if !item.tidy.load(Ordering::Relaxed) && self.tidy(&item.rec.read().unwrap()) {
                item.tidy.store(true, Ordering::Relaxed);
            }
            let st = h.stats();
            item.done.store(st.progress_bytes, Ordering::Relaxed);
            let (status, down_limit, up_limit, prio) = {
                let r = item.rec.read().unwrap();
                (r.status.clone(), r.down_limit, r.up_limit, r.file_prio.clone())
            };
            let active = matches!(status, Status::Running | Status::Seeding);
            // uploads add up over restarts; librqbit's own counter starts again at 0
            let cur = st.uploaded_bytes;
            let seen = item.up_seen.swap(cur, Ordering::Relaxed);
            let delta = if cur >= seen { cur - seen } else { cur };
            if delta > 0 {
                item.rec.write().unwrap().uploaded += delta;
            }
            match (&st.live, active) {
                (Some(live), true) => {
                    item.rate.store(if status == Status::Running { (live.download_speed.mbps * 1024.0 * 1024.0) as u64 } else { 0 }, Ordering::Relaxed);
                    item.up_rate.store((live.upload_speed.mbps * 1024.0 * 1024.0) as u64, Ordering::Relaxed);
                    item.peers.store(live.snapshot.peer_stats.live as u64, Ordering::Relaxed);
                }
                _ => {
                    item.rate.store(0, Ordering::Relaxed);
                    item.up_rate.store(0, Ordering::Relaxed);
                    item.peers.store(0, Ordering::Relaxed);
                }
            }
            // a restarted torrent gets fresh limits and file order from librqbit: put ours back
            if let Some(l) = h.live() {
                let lim = l.ratelimits();
                if lim.get_download_bps() != nz(down_limit) {
                    lim.set_download_bps(nz(down_limit));
                }
                if lim.get_upload_bps() != nz(up_limit) {
                    lim.set_upload_bps(nz(up_limit));
                }
                if !prio.is_empty() {
                    let order = file_order(&prio, &Self::names(&h));
                    if l.file_order() != order {
                        l.set_file_order(order);
                    }
                }
            }
            if item.rec.read().unwrap().total != Some(st.total_bytes) && st.total_bytes > 0 {
                item.rec.write().unwrap().total = Some(st.total_bytes);
            }
        }
    }

    pub async fn remove(&self, rec: &Record, delete_files: bool) {
        if let (Some(s), Some(h)) = (self.session.get(), self.handle(rec)) {
            let _ = s.delete(TorrentIdOrHash::Hash(h.info_hash()), delete_files).await;
        }
        if !rec.source.starts_with("magnet:") && rec.source.contains("torrents") {
            let _ = std::fs::remove_file(PathBuf::from(&rec.source));
        }
    }
}

/// Announces to the torrent's UDP trackers through the tunnels and hands the peers to librqbit.
async fn announce_loop(engine: Arc<Engine>, handle: Arc<librqbit::ManagedTorrent>, trackers: Vec<url::Url>, status: Trackers, cancel: CancellationToken) {
    let hash = handle.info_hash().as_string();
    let note = |url: &url::Url, info: TrackerInfo| {
        status.lock().unwrap().entry(hash.clone()).or_default().insert(url.to_string(), info);
    };
    tracing::debug!("{} udp tracker(s) to announce to through the tunnels", trackers.len());
    if trackers.is_empty() {
        return;
    }
    let info_hash = handle.info_hash().0;
    let peer_id = new_peer_id();
    loop {
        // Peers can only be handed over once librqbit has the torrent running (it checks the
        // files first), so wait for that rather than announcing into the void.
        let mut waited = 0u32;
        let live = loop {
            if let Some(l) = handle.live() {
                break l;
            }
            waited += 1;
            if waited % 10 == 0 {
                tracing::debug!("waiting for the torrent to start: {:?}", handle.stats().state);
            }
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
        };
        let mut next = Duration::from_secs(1800);
        let mut delivered = false;
        for t in &trackers {
            let Some(link) = engine.pick(&[]) else {
                note(t, TrackerInfo { status: "Waiting for a network".into(), at: chrono::Utc::now().timestamp_millis(), ..Default::default() });
                break;
            };
            let st = handle.stats();
            let a = Announce {
                info_hash,
                peer_id,
                downloaded: st.progress_bytes,
                left: st.total_bytes.saturating_sub(st.progress_bytes),
                uploaded: st.uploaded_bytes,
            };
            match tokio::time::timeout(Duration::from_secs(20), udp_tracker::announce(&link, t, &a)).await {
                Ok(Ok((peers, interval))) => {
                    tracing::debug!("udp tracker {t} via {}: {} peer(s)", link.name(), peers.len());
                    note(t, TrackerInfo { status: "Working".into(), peers: peers.len(), via: Some(link.name()), at: chrono::Utc::now().timestamp_millis() });
                    next = next.min(interval);
                    delivered |= !peers.is_empty();
                    for p in peers {
                        let _ = live.add_peer_if_not_seen(p);
                    }
                }
                Ok(Err(e)) => {
                    tracing::debug!("udp tracker {t}: {e:#}");
                    note(t, TrackerInfo { status: format!("Error: {e:#}"), via: Some(link.name()), at: chrono::Utc::now().timestamp_millis(), ..Default::default() });
                }
                Err(_) => {
                    tracing::debug!("udp tracker {t}: timed out");
                    note(t, TrackerInfo { status: "Didn't answer in 20 s".into(), via: Some(link.name()), at: chrono::Utc::now().timestamp_millis(), ..Default::default() });
                }
            }
        }
        if !delivered {
            next = Duration::from_secs(20); // no network up yet, or trackers silent: try again soon
        }
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(next) => {}
        }
    }
}
