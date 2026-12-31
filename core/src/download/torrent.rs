//! Torrents, with librqbit (vendored, see vendor/librqbit/PATCHED.md).
//!
//! Peers connect directly through the job's networks. HTTP trackers use the internal SOCKS5
//! proxy with credentials scoped to the job's current run. The app announces UDP trackers
//! itself, and disables the library's UDP trackers, DHT and local discovery.

use super::udp_tracker::{self, Announce};
use super::{new_record, Item, Kind, NoRoute, Record, Status, Wait, MAX_TORRENT_BYTES};
use crate::engine::{Engine, TorrentRoute};
use librqbit::dht::Id20;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use std::sync::Mutex;
use std::time::Instant;
use anyhow::{bail, Context, Result};
use librqbit::api::TorrentIdOrHash;
use librqbit::{AddTorrent, AddTorrentOptions, ConnectionOptions, Session, SessionOptions, SessionPersistenceConfig};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

// Older saved torrents could exceed the limit for new imports.
const SAVED_TORRENT_BYTES: usize = 64 * 1024 * 1024;

pub(super) struct Torrents {
    engine: Arc<Engine>,
    session: OnceCell<Arc<Session>>,
    restore: Mutex<HashMap<Id20, (Vec<PathBuf>, Option<Vec<usize>>)>>,
    routes: Arc<TorrentRoutes>,
    /// Last UDP announce result per torrent (info hash) and tracker URL.
    trackers: Trackers,
    /// Previous per-peer byte counters, to show each peer's speed: key "hash addr".
    peer_prev: Mutex<HashMap<String, (Instant, u64, u64)>>,
    /// Slow mode's limit for all torrents, bytes per second (0 = off). The tighter of this and the
    /// torrent limits in Settings applies.
    pub slow: std::sync::atomic::AtomicU64,
    /// Files that couldn't be deleted with their torrent, by download id, for another try.
    leftover: Mutex<HashMap<String, Vec<PathBuf>>>,
}

/// The tighter of two limits, where 0 means none.
fn tighter(a: u64, b: u64) -> u64 {
    match (a, b) {
        (0, x) | (x, 0) => x,
        (a, b) => a.min(b),
    }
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
fn all_trackers(source: &str) -> Vec<(String, url::Url)> {
    let mut out: Vec<String> = vec![];
    if source.starts_with("magnet:") {
        if let Ok(u) = url::Url::parse(source) {
            out.extend(u.query_pairs().filter(|(k, _)| k == "tr").map(|(_, v)| v.to_string()));
        }
    } else if let Ok(bytes) = crate::disk::read_limited(Path::new(source), SAVED_TORRENT_BYTES) {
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
    out.into_iter().filter_map(|text| {
        let url = url::Url::parse(&text).ok()?;
        seen.insert(url.clone()).then_some((text, url))
    }).collect()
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

fn tracker_host_kind(url: &url::Url) -> &'static str {
    match url.host() {
        Some(url::Host::Ipv4(_)) => "IPv4",
        Some(url::Host::Ipv6(_)) => "IPv6",
        Some(url::Host::Domain(_)) => "domain",
        None => "unknown",
    }
}

/// Asks every udp tracker at once (each through the network the balancer picks) for peers. With
/// `quick`, waits only a moment longer once one has answered: dead trackers are common, and enough
/// peers to get going matter more than all of them.
async fn udp_peers(engine: &Engine, route: &TorrentRoute, trackers: &[url::Url], info_hash: [u8; 20], quick: bool) -> Vec<SocketAddr> {
    let a = Announce { info_hash, peer_id: new_peer_id(), downloaded: 0, left: 1, uploaded: 0 };
    let asks = trackers.iter().filter(|t| t.scheme() == "udp").map(|t| {
        let a = &a;
        async move {
            let link = engine.pick_torrent_link(&route.networks)?;
            let result = tokio::select! {
                biased;
                _ = route.cancel.cancelled() => return None,
                result = tokio::time::timeout(Duration::from_secs(12), announce_udp(engine, route, &link, t, a)) => result,
            };
            match result {
                Ok(Ok((peers, _))) => Some(peers),
                Ok(Err(_)) => {
                    tracing::info!("udp tracker {}: announce failed", tracker_host_kind(t));
                    None
                }
                Err(_) => {
                    tracing::info!("udp tracker {}: no answer in 12 s", tracker_host_kind(t));
                    None
                }
            }
        }
    });
    let mut asks: futures_util::stream::FuturesUnordered<_> = asks.collect();
    let mut out: Vec<SocketAddr> = vec![];
    let mut until = tokio::time::Instant::now() + Duration::from_secs(15);
    while let Ok(Some(got)) = tokio::time::timeout_at(until, futures_util::StreamExt::next(&mut asks)).await {
        let first = out.is_empty();
        out.extend(got.into_iter().flatten());
        if quick && first && !out.is_empty() {
            until = tokio::time::Instant::now() + Duration::from_millis(700);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// udp:// trackers named by a magnet link or a .torrent file.
fn udp_trackers(source: &str) -> Vec<url::Url> {
    all_trackers(source).into_iter().map(|(_, url)| url).filter(|url| url.scheme() == "udp").collect()
}

fn info_hash(rec: &Record) -> Option<Id20> {
    Id20::from_bytes(&hex20(rec.info_hash.as_ref()?)?).ok()
}

fn read_source(source: &str, limit: usize) -> Result<(Id20, AddTorrent<'_>)> {
    if source.starts_with("magnet:") {
        let hash = librqbit::Magnet::parse(source)?.as_id20().context("This magnet has no supported info hash")?;
        Ok((hash, AddTorrent::from_url(source)))
    } else {
        let bytes = crate::disk::read_limited(Path::new(source), limit).context("Couldn't read the .torrent file")?;
        let hash = librqbit::torrent_from_bytes(&bytes).context("Couldn't read the .torrent file")?.info_hash;
        Ok((hash, AddTorrent::from_bytes(bytes)))
    }
}

fn selected_files(rec: &Record) -> Option<Vec<usize>> {
    if rec.hold == Some(super::Hold::Files) {
        return Some(vec![]);
    }
    rec.file_prio.contains(&0).then(|| rec.file_prio.iter().enumerate()
        .filter(|(_, p)| **p > 0).map(|(i, _)| i).collect())
}

fn restore_folders(rec: &Record) -> Vec<PathBuf> {
    if let Some(dir) = &rec.torrent_destination {
        return vec![dir.clone()];
    }
    let dir = PathBuf::from(&rec.dir);
    // Older records lack an explicit output folder.
    if super::valid_download_name(&rec.name) {
        vec![dir.join(&rec.name), dir]
    } else {
        vec![dir]
    }
}

#[derive(Default)]
struct TorrentRoutes(Mutex<HashMap<Id20, TorrentOwners>>);

#[derive(Default)]
struct TorrentOwners {
    ids: Vec<String>,
    active: Option<Arc<TorrentRoute>>,
}

impl TorrentRoutes {
    fn owner<'a>(jobs: &'a mut HashMap<Id20, TorrentOwners>, hash: Id20, id: &str) -> Result<&'a mut TorrentOwners> {
        let job = jobs.get_mut(&hash).context("The torrent has no saved route")?;
        anyhow::ensure!(job.ids.len() == 1 && job.ids[0] == id, "This torrent is already in your downloads");
        Ok(job)
    }

    fn check_owner(&self, hash: Id20, id: &str) -> Result<()> {
        Self::owner(&mut self.0.lock().unwrap(), hash, id).map(|_| ())
    }

    fn reserve(&self, hash: Id20, id: &str) -> Result<Reservation<'_>> {
        let mut jobs = self.0.lock().unwrap();
        anyhow::ensure!(!jobs.contains_key(&hash), "This torrent is already in your downloads");
        jobs.insert(hash, TorrentOwners { ids: vec![id.to_owned()], active: None });
        Ok(Reservation { routes: self, hash, id: id.to_owned(), keep: false })
    }

    fn start(&self, engine: &Engine, hash: Id20, id: &str, networks: &[String]) -> Result<Arc<TorrentRoute>> {
        let mut jobs = self.0.lock().unwrap();
        let job = Self::owner(&mut jobs, hash, id)?;
        anyhow::ensure!(job.active.as_ref().is_none_or(|route| route.cancel.is_cancelled()), "This torrent's network is already active");
        let route = engine.new_torrent_route(networks);
        job.active = Some(route.clone());
        Ok(route)
    }

    fn active(&self, hash: Id20) -> Option<Arc<TorrentRoute>> {
        let jobs = self.0.lock().unwrap();
        let job = jobs.get(&hash).filter(|job| job.ids.len() == 1)?;
        job.active.as_ref().filter(|route| !route.cancel.is_cancelled()).cloned()
    }

    fn revoke(&self, hash: Id20, id: &str) -> Result<()> {
        let mut jobs = self.0.lock().unwrap();
        if let Some(route) = Self::owner(&mut jobs, hash, id)?.active.take() {
            route.cancel.cancel();
        }
        Ok(())
    }

    fn remove(&self, hash: Id20, id: &str) {
        let mut jobs = self.0.lock().unwrap();
        let Some(job) = jobs.get_mut(&hash) else { return };
        let Some(index) = job.ids.iter().position(|owner| owner == id) else { return };
        job.ids.swap_remove(index);
        if let Some(route) = job.active.take() {
            route.cancel.cancel();
        }
        if job.ids.is_empty() {
            jobs.remove(&hash);
        }
    }
}

struct Reservation<'a> {
    routes: &'a TorrentRoutes,
    hash: Id20,
    id: String,
    keep: bool,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.keep {
            self.routes.remove(self.hash, &self.id);
        }
    }
}

/// I/O from a cancelled run cannot use its old route while peer tasks are winding down.
struct RoutedPeer<T> {
    io: T,
    cancellation: Option<Pin<Box<tokio_util::sync::WaitForCancellationFutureOwned>>>,
}

impl<T> RoutedPeer<T> {
    fn new(io: T, route: &TorrentRoute) -> Self {
        Self { io, cancellation: Some(Box::pin(route.cancel.clone().cancelled_owned())) }
    }

    fn check(&mut self, cx: &mut TaskContext<'_>) -> io::Result<()> {
        if self.cancellation.as_mut().is_none_or(|cancelled| cancelled.as_mut().poll(cx).is_ready()) {
            self.cancellation = None;
            return Err(io::Error::other("Torrent route expired"));
        }
        Ok(())
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for RoutedPeer<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for RoutedPeer<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.check(cx)?;
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// Opens torrent peer connections straight into the selected networks as background traffic.
struct TunnelPeers {
    engine: std::sync::Weak<Engine>,
    routes: Arc<TorrentRoutes>,
}

impl librqbit::PeerConnector for TunnelPeers {
    fn connect_for_torrent(
        &self,
        info_hash: Id20,
        addr: SocketAddr,
        lifetime: Option<&CancellationToken>,
    ) -> futures_util::future::BoxFuture<'static, io::Result<(librqbit::BoxPeerRead, librqbit::BoxPeerWrite)>> {
        let (engine, routes, lifetime) = (self.engine.clone(), self.routes.clone(), lifetime.cloned());
        Box::pin(async move {
            let engine = engine.upgrade().ok_or_else(|| io::Error::other("the app is closing"))?;
            let route = routes.active(info_hash).ok_or_else(|| io::Error::other("the torrent has no active route"))?;
            let stopped = async {
                match lifetime.as_ref() {
                    Some(token) => token.cancelled().await,
                    None => std::future::pending().await,
                }
            };
            let ip = addr.ip().to_string();
            let conn = tokio::select! {
                biased;
                _ = stopped => return Err(io::Error::other("Torrent paused")),
                _ = route.cancel.cancelled() => return Err(io::Error::other("Torrent route expired")),
                result = engine.open_torrent(&route.networks, &ip, addr.port()) => result.map_err(io::Error::other)?,
            };
            let (r, w) = tokio::io::split(conn);
            Ok((Box::new(RoutedPeer::new(r, &route)) as librqbit::BoxPeerRead,
                Box::new(RoutedPeer::new(w, &route)) as librqbit::BoxPeerWrite))
        })
    }
}

impl Torrents {
    pub fn new(engine: Arc<Engine>, records: &[Record]) -> Torrents {
        let mut jobs = HashMap::<_, TorrentOwners>::new();
        for r in records.iter().filter(|r| r.kind == Kind::Torrent) {
            if let Some(hash) = info_hash(r) {
                jobs.entry(hash).or_default().ids.push(r.id.clone());
            }
        }
        let restore = records.iter().filter(|r| r.kind == Kind::Torrent).filter_map(|r| {
            let hash = info_hash(r)?;
            (jobs.get(&hash)?.ids.len() == 1).then(|| (hash, (restore_folders(r), selected_files(r))))
        }).collect();
        Torrents {
            engine,
            session: OnceCell::new(),
            restore: Mutex::new(restore),
            routes: Arc::new(TorrentRoutes(Mutex::new(jobs))),
            trackers: Arc::default(),
            peer_prev: Mutex::new(HashMap::new()),
            slow: Default::default(),
            leftover: Default::default(),
        }
    }

    async fn session(&self, dir: &Path) -> Result<Arc<Session>> {
        self.session
            .get_or_try_init(|| async {
                let engine = Arc::downgrade(&self.engine);
                let routes = self.routes.clone();
                let opts = SessionOptions {
                    dht: None,
                    disable_local_service_discovery: true,
                    skip_udp_trackers: true,
                    listen: None, // incoming connections have no job route
                    connect: Some(ConnectionOptions {
                        connector: Some(Arc::new(TunnelPeers { engine: engine.clone(), routes: routes.clone() })),
                        ..Default::default()
                    }),
                    tracker_proxy: Some(Arc::new(move |hash| {
                        let engine = engine.upgrade().context("The app is closing")?;
                        let route = routes.active(hash).context("The torrent has no active route")?;
                        engine.torrent_tracker_proxy(&route)
                    })),
                    fastresume: true,
                    restore_torrents: Some(self.restore.lock().unwrap().clone()),
                    persistence: Some(SessionPersistenceConfig::Json { folder: Some(self.engine.dir.join("torrents-state")) }),
                    ..Default::default()
                };
                let cfg = self.engine.settings();
                let opts = SessionOptions {
                    ratelimits: librqbit::limits::LimitsConfig { download_bps: nz(cfg.torrent_down_limit), upload_bps: nz(cfg.torrent_up_limit) },
                    ..opts
                };
                let session = tokio::time::timeout(Duration::from_secs(600), Session::new_with_opts(dir.to_path_buf(), opts))
                    .await?.context("Could not start the torrent engine")?;
                self.restore.lock().unwrap().clear();
                Ok::<_, anyhow::Error>(session)
            })
            .await
            .cloned()
    }

    /// Adds the torrent paused, to learn its name and size before the download is listed.
    pub async fn prepare(&self, source: &str, dir: &Path, networks: &[String]) -> Result<Record> {
        let (hash, input) = read_source(source, MAX_TORRENT_BYTES)?;
        let mut rec = new_record(Kind::Torrent, source, String::new(), dir);
        let mut reservation = self.routes.reserve(hash, &rec.id)?;
        rec.networks = networks.to_vec();
        let session = self.session(dir).await?;
        anyhow::ensure!(session.get(TorrentIdOrHash::Hash(hash)).is_none(), "This torrent is already in your downloads");
        let opts = || AddTorrentOptions {
            paused: true,
            output_root: Some(dir.to_string_lossy().into()),
            folder_for_single_file: true,
            // No file gets its full size reserved before the user chooses.
            only_files: Some(vec![]),
            overwrite: true,
            expected_info_hash: Some(hash),
            ..Default::default()
        };
        let handle = self.add_paused(&session, &rec, hash, input, opts).await?;
        rec.name = handle.name().filter(|n| super::valid_download_name(n)).or_else(|| {
            handle.output_folder().file_name().and_then(|n| n.to_str()).filter(|n| super::valid_download_name(n)).map(str::to_owned)
        }).unwrap_or_else(|| "torrent".into());
        rec.torrent_destination = Some(handle.output_folder().to_path_buf());
        rec.info_hash = Some(handle.info_hash().as_string());
        rec.total = handle.with_metadata(|m| m.file_infos.iter().map(|f| f.len).sum::<u64>()).ok();
        rec.file_prio = vec![1; handle.with_metadata(|m| m.file_infos.len()).unwrap_or(0)];
        reservation.keep = true;
        Ok(rec)
    }

    /// A magnet needs a temporary route for discovery, even when reloading a missing cache.
    async fn add_paused(
        &self,
        session: &Arc<Session>,
        rec: &Record,
        hash: Id20,
        input: AddTorrent<'_>,
        options: impl Fn() -> AddTorrentOptions + Send,
    ) -> Result<Arc<librqbit::ManagedTorrent>> {
        fn added(result: librqbit::AddTorrentResponse) -> Result<Arc<librqbit::ManagedTorrent>> {
            match result {
                librqbit::AddTorrentResponse::Added(_, handle) => Ok(handle),
                librqbit::AddTorrentResponse::AlreadyManaged(_, _) => bail!("This torrent is already in your downloads"),
                _ => bail!("librqbit returned no torrent"),
            }
        }
        let AddTorrent::Url(url) = input else {
            return added(tokio::time::timeout(Duration::from_secs(120), session.add_torrent(input, Some(options()))).await??);
        };
        if let Some(wait) = self.no_route(&rec.networks) {
            return Err(NoRoute(wait).into());
        }
        let route = self.routes.start(&self.engine, hash, &rec.id, &rec.networks)?;
        let _revoke = route.cancel.clone().drop_guard();
        let udp = udp_trackers(&rec.source);
        for quick in [true, false] {
            let mut opts = options();
            if !udp.is_empty() {
                let peers = udp_peers(&self.engine, &route, &udp, hash.0, quick).await;
                opts.initial_peers = (!peers.is_empty()).then_some(peers);
            }
            let quick = quick && !udp.is_empty();
            let got = tokio::select! {
                biased;
                _ = route.cancel.cancelled() => bail!("The torrent's route changed"),
                result = tokio::time::timeout(Duration::from_secs(if quick { 30 } else { 90 }),
                    session.add_torrent(AddTorrent::Url(url.clone()), Some(opts))) => result,
            };
            match got {
                Ok(Ok(response)) => return added(response),
                _ if quick => continue,
                failed => {
                    if let Some(wait) = self.no_route(&rec.networks) {
                        return Err(NoRoute(wait).into());
                    }
                    match failed {
                        Ok(Err(e)) => return Err(e),
                        _ => bail!("Couldn't get this magnet link's details from any peer"),
                    }
                }
            }
        }
        unreachable!()
    }

    pub(super) fn destination(&self, rec: &Record) -> PathBuf {
        self.handle(rec).map(|handle| handle.output_folder().to_path_buf()).or_else(|| rec.torrent_destination.clone()).unwrap_or_else(|| PathBuf::from(&rec.dir))
    }

    pub(super) fn single_selected_file(&self, rec: &Record) -> Option<PathBuf> {
        let h = self.handle(rec)?;
        h.with_metadata(|m| {
            let mut selected = m.file_infos.iter().enumerate()
                .filter(|(i, f)| !f.attrs.padding && rec.file_prio.get(*i).copied().unwrap_or(1) > 0);
            let (_, file) = selected.next()?;
            if selected.next().is_some() { return None; }
            let path = h.output_folder().join(&file.relative_filename);
            path.is_file().then_some(path)
        }).ok().flatten()
    }

    pub async fn ensure_session(&self, dir: &Path) -> Result<()> {
        self.session(dir).await.map(|_| ())
    }

    fn names(h: &librqbit::ManagedTorrent) -> Vec<String> {
        h.with_metadata(|m| m.file_infos.iter().map(|f| f.relative_filename.to_string_lossy().replace('\\', "/")).collect())
            .unwrap_or_default()
    }

    /// Tells librqbit which files to skip, from the record's priorities.
    pub fn apply_files(&self, rec: &Record) -> Result<()> {
        if rec.hold == Some(super::Hold::Files) { return Ok(()); }
        let Some(h) = self.handle(rec) else { return Ok(()) };
        let count = h.with_metadata(|m| m.file_infos.len())?;
        anyhow::ensure!(rec.file_prio.is_empty() || rec.file_prio.len() == count, "The saved torrent file selection is invalid");
        let want: HashSet<usize> = selected_files(rec).unwrap_or_else(|| (0..count).collect()).into_iter().collect();
        anyhow::ensure!(!want.is_empty(), "Choose at least one torrent file");
        let now: HashSet<usize> = h.only_files().unwrap_or_else(|| (0..count).collect()).into_iter().collect();
        if now != want {
            h.update_only_files(&want).context("Couldn't change which files download")?;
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

    /// Empty selected files have no first write to create them.
    fn create_empty_files(&self, rec: &Record, h: &librqbit::ManagedTorrent) {
        let root = h.output_folder();
        let paths = h.with_metadata(|m| m.file_infos.iter().enumerate()
            .filter(|(i, f)| f.len == 0 && !f.attrs.padding && rec.file_prio.get(*i).copied().unwrap_or(1) > 0)
            .map(|(_, f)| root.join(&f.relative_filename)).collect::<Vec<_>>()).unwrap_or_default();
        for path in paths {
            if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
            let _ = std::fs::OpenOptions::new().create_new(true).write(true).open(path);
        }
    }

    /// Bytes of the files that are not skipped.
    pub fn selected_bytes(&self, rec: &Record) -> Option<u64> {
        let h = self.handle(rec)?;
        h.with_metadata(|m| {
            m.file_infos.iter().enumerate().filter(|(i, _)| rec.file_prio.get(*i).copied().unwrap_or(1) > 0).map(|(_, f)| f.len).sum()
        })
        .ok()
    }

    fn pause_handle(item: &Item, handle: &librqbit::ManagedTorrent) {
        // Serialize the last sample with refresh. A paused handle reports zero,
        // and the next live handle starts a new counter.
        let mut r = item.rec.write().unwrap();
        let live = handle.live();
        if handle.pause().is_err() && live.is_some() {
            tracing::warn!(job = item.diagnostic_number, "torrent handle did not pause");
            return;
        }
        if let Some(live) = live {
            let final_bytes = item.account_upload(&mut r, live.get_uploaded_bytes());
            item.up_seen.store(0, Ordering::Relaxed);
            tracing::info!(job = item.diagnostic_number, final_bytes, "torrent final upload accounting");
        }
    }

    /// Stop the download or seeding worker, revoke the route and pause the handle.
    pub fn stop_sharing(&self, item: &Item) {
        if let Some(t) = item.cancel.lock().unwrap().take() {
            t.cancel();
        }
        let rec = item.rec.read().unwrap().clone();
        self.revoke_route(&rec);
        if let Some(handle) = self.handle(&rec) { Self::pause_handle(item, &handle); }
        item.peers.store(0, Ordering::Relaxed);
        item.rate.store(0, Ordering::Relaxed);
        item.up_rate.store(0, Ordering::Relaxed);
    }

    pub(super) fn stopping(&self, item: &Item, rec: &Record) -> bool {
        rec.kind == Kind::Torrent && rec.hold.is_none() && matches!(rec.status, Status::Paused | Status::Done)
            && (item.worker.load(Ordering::Acquire) || item.announcing()
                || info_hash(rec).is_some_and(|hash| self.routes.active(hash).is_some())
                || self.handle(rec).is_some_and(|handle| handle.live().is_some()))
    }

    /// librqbit starts its disk check independently, even for an import held
    /// at the file picker. It can still own the fast-resume file after our
    /// worker exits. A paused or failed check also signals that it has settled.
    pub(super) async fn wait_stopped(&self, item: &Item) -> bool {
        tokio::time::timeout(Duration::from_secs(5), async {
            while item.worker.load(Ordering::Acquire) || item.announcing() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let handle = self.handle(&item.rec.read().unwrap());
            if let Some(handle) = handle {
                let _ = handle.wait_until_initialized().await;
                return handle.live().is_none();
            }
            true
        }).await.unwrap_or(false)
    }

    /// The caller holds item.operation. Cancellation also interrupts a worker
    /// waiting for that lock, so it can release its handle before we return.
    pub(super) async fn drain(&self, item: &Item) -> Result<()> {
        if !self.wait_stopped(item).await || self.stopping(item, &item.rec.read().unwrap()) {
            tracing::warn!(job = item.diagnostic_number, "torrent stop pending");
            bail!("The torrent is still stopping. Try again in a moment");
        }
        tracing::info!(job = item.diagnostic_number, "torrent stopped");
        Ok(())
    }

    fn revoke_route(&self, rec: &Record) {
        if let Some(hash) = info_hash(rec) {
            let _ = self.routes.revoke(hash, &rec.id);
        }
    }

    pub(super) fn announce_sharing(&self, item: &Item) {
        let rec = item.rec.read().unwrap().clone();
        let Some(h) = self.handle(&rec) else { return };
        let Some(route) = self.routes.active(h.info_hash()) else { return };
        let token = CancellationToken::new();
        if let Some(old) = item.cancel.lock().unwrap().replace(token.clone()) {
            old.cancel();
        }
        let (engine, trackers) = (self.engine.clone(), self.trackers.clone());
        *item.announcer.lock().unwrap() = Some(tokio::spawn(async move {
            if !token.is_cancelled() {
                announce_loop(engine, route, h, udp_trackers(&rec.source), trackers, token).await;
            }
        }));
    }

    pub(super) fn no_route(&self, networks: &[String]) -> Option<Wait> {
        if self.engine.usable().iter().any(|link| networks.is_empty() || networks.contains(&link.id())) {
            return None;
        }
        let capped = self.engine.links().into_iter()
            .any(|link| link.enabled() && link.capped() && (networks.is_empty() || networks.contains(&link.id())));
        Some(if capped { Wait::Quota } else { Wait::Network })
    }

    /// Revoke an idle job's old transport before saving a different network selection.
    pub(super) fn quiesce_for_network_change(&self, rec: &Record) -> Result<()> {
        let hash = info_hash(rec).context("The saved torrent has no valid info hash")?;
        self.routes.check_owner(hash, &rec.id)?;
        anyhow::ensure!(
            self.handle(rec).is_none_or(|handle| handle.live().is_none()),
            "Pause the torrent before changing its networks"
        );
        self.routes.revoke(hash, &rec.id)
    }

    /// Everything the details panel shows.
    pub fn detail(&self, rec: &Record, section: Option<&str>) -> Value {
        let include = |name| {
            section.is_none_or(|selected| {
                selected == name || selected == "overview" && matches!(name, "peers" | "pieces")
            })
        };
        let trackers = if include("trackers") { self.tracker_rows(rec) } else { Vec::new() };
        let hash = rec.info_hash.clone().unwrap_or_default();
        let Some(h) = self.handle(rec) else {
            return json!({ "files": [], "peers": [], "trackers": trackers, "pieces": null, "pieceCount": 0 });
        };
        let files: Vec<Value> = if include("files") {
            let st = h.stats();
            h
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
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let live = h.live();
        let mut peers: Vec<Value> = vec![];
        let mut pieces: Option<Vec<f32>> = None;
        let mut piece_count = 0usize;
        if let Some(live) = live.as_ref().filter(|_| include("peers")) {
            let snap = serde_json::to_value(live.per_peer_stats_snapshot(Default::default())).unwrap_or_default();
            let routes = self.engine.routes.lock().unwrap().clone();
            let now = Instant::now();
            let mut prev = self.peer_prev.lock().unwrap();
            let still_managed = self.handle(rec).is_some_and(|current| Arc::ptr_eq(&current, &h));
            if let Some(map) = snap.get("peers").and_then(|p| p.as_object()) {
                for (addr, p) in map {
                    let c = &p["counters"];
                    let got = c["fetched_bytes"].as_u64().unwrap_or(0);
                    let sent = c["uploaded_bytes"].as_u64().unwrap_or(0);
                    let key = format!("{hash} {addr}");
                    let (down, up) = match still_managed.then(|| prev.insert(key, (now, got, sent))).flatten() {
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
                        "via": routes.get(addr).and_then(|networks| {
                            if networks.len() > 1 { Some("Multiple networks") } else { networks.keys().next().map(String::as_str) }
                        }),
                    }));
                }
            }
            prev.retain(|_, (t, _, _)| now.duration_since(*t) < Duration::from_secs(30));
            peers.sort_by_key(|p| std::cmp::Reverse(p["down"].as_u64().unwrap_or(0) + p["downloaded"].as_u64().unwrap_or(0) / 1000));
        }
        if let Some(live) = live.as_ref().filter(|_| include("pieces")) {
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
            "trackers": trackers,
            "pieces": pieces,
            "pieceCount": piece_count,
            "pieceSize": h.with_metadata(|m| m.info.lengths().default_piece_length()).ok(),
            "infoHash": hash,
            "savePath": self.destination(rec),
        })
    }

    fn tracker_rows(&self, rec: &Record) -> Vec<Value> {
        let hash = rec.info_hash.clone().unwrap_or_default();
        let known = self.trackers.lock().unwrap().get(&hash).cloned().unwrap_or_default();
        all_trackers(&rec.source)
            .into_iter()
            .map(|(url, parsed)| {
                let udp = parsed.scheme() == "udp";
                match known.get(parsed.as_str()) {
                    Some(t) => json!({ "url": url, "status": t.status, "peers": t.peers, "via": t.via, "at": t.at }),
                    None if udp => json!({ "url": url, "status": "Not contacted yet", "peers": null, "via": null, "at": null }),
                    None => json!({ "url": url, "status": "Handled by the torrent engine, through the tunnels", "peers": null, "via": null, "at": null }),
                }
            })
            .collect()
    }

    pub fn diag(&self) -> Option<String> {
        let s = self.session.get()?;
        let hs: Vec<_> = s.with_torrents(|ts| ts.map(|(_, h)| h.clone()).collect());
        let (mut q, mut c, mut l, mut d, mut seen, mut down) = (0, 0, 0, 0, 0, 0u64);
        for h in &hs {
            if let Some(live) = h.stats_with_files(false).live {
                let p = live.snapshot.peer_stats;
                (q, c, l, d, seen) = (q + p.queued, c + p.connecting, l + p.live, d + p.dead, seen + p.seen);
                down += live.snapshot.fetched_bytes;
            }
        }
        let n = hs.len();
        Some(format!("diag torrents n={n} peers queued={q} connecting={c} live={l} dead={d} seen={seen} fetched={} MiB", down >> 20))
    }

    fn handle(&self, rec: &Record) -> Option<Arc<librqbit::ManagedTorrent>> {
        let s = self.session.get()?;
        let hash = info_hash(rec)?;
        self.routes.check_owner(hash, &rec.id).ok()?;
        let h = s.get(TorrentIdOrHash::Hash(hash))?;
        Self::matches_folder(&h, rec).then_some(h)
    }

    fn matches_folder(h: &librqbit::ManagedTorrent, rec: &Record) -> bool {
        match &rec.torrent_destination {
            Some(expected) => h.output_folder() == expected,
            None => restore_folders(rec).iter().any(|expected| h.output_folder() == expected),
        }
    }

    pub async fn ensure_handle(&self, rec: &Record) -> Result<Arc<librqbit::ManagedTorrent>> {
        let hash = info_hash(rec).context("The saved torrent has no valid info hash")?;
        self.routes.check_owner(hash, &rec.id)?;
        let session = self.session(Path::new(&rec.dir)).await?;
        if let Some(handle) = self.handle(rec) {
            return Ok(handle);
        }
        anyhow::ensure!(session.get(TorrentIdOrHash::Hash(hash)).is_none(), "The torrent engine has this torrent in a different folder");
        let (source_hash, input) = read_source(&rec.source, SAVED_TORRENT_BYTES)?;
        anyhow::ensure!(source_hash == hash, "This torrent's info hash has changed");
        let opts = || AddTorrentOptions {
            paused: true,
            output_root: Some(rec.dir.clone()),
            output_folder: rec.torrent_destination.as_ref().map(|dir| dir.to_string_lossy().into_owned()),
            overwrite: true,
            only_files: selected_files(rec),
            expected_info_hash: Some(hash),
            ..Default::default()
        };
        tokio::time::timeout(Duration::from_secs(160), self.add_paused(&session, rec, hash, input, opts)).await??;
        self.handle(rec).context("The torrent engine has this torrent in a different folder")
    }

    pub async fn run(&self, item: &Arc<Item>, cancel: CancellationToken, sharing: bool) -> Result<()> {
        let rec = item.rec.read().unwrap().clone();
        let handle = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(()),
            result = self.ensure_handle(&rec) => result?,
        };
        let session = self.session.get().context("The torrent engine is unavailable")?;
        let tracker_cancel = cancel.child_token();
        let trackers = tracker_cancel.clone().drop_guard();
        let mut announcing = None;
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Ok(()),
            result = async {
                session.check_paused(&handle).await?;
                handle.wait_until_initialized().await?;
                let selected = item.rec.read().unwrap().clone();
                self.apply_files(&selected)?;
                let stats = handle.stats_with_files(false);
                if !sharing {
                    crate::disk::ensure_fits(Path::new(&selected.dir), stats.total_bytes.saturating_sub(stats.progress_bytes))?;
                }
                let (current, route) = {
                    let _operation = item.operation.lock().await;
                    let current = item.rec.read().unwrap().clone();
                    self.apply_files(&current)?;
                    let finished = handle.stats_with_files(false).finished;
                    if sharing {
                        anyhow::ensure!(finished, "The selected files are incomplete. Press Resume to finish them");
                    }
                    if !finished || sharing && !current.networks.is_empty() {
                        if let Some(wait) = self.no_route(&current.networks) {
                            return Err(NoRoute(wait).into());
                        }
                    }
                    let route = self.routes.start(&self.engine, handle.info_hash(), &current.id, &current.networks)?;
                    if handle.is_paused() { session.start_peers(&handle)?; }
                    self.apply_live(&current);
                    item.rec.write().unwrap().torrent_destination = Some(handle.output_folder().to_path_buf());
                    (current, route)
                };
                self.create_empty_files(&current, &handle);
                if sharing { return Ok(()); }
                announcing = Some(tokio::spawn(announce_loop(self.engine.clone(), route, handle.clone(), udp_trackers(&current.source), self.trackers.clone(), tracker_cancel)));
                loop {
                    let st = handle.stats_with_files(false);
                    if let Some(e) = st.error { bail!(e); }
                    if st.finished {
                        item.done.store(st.total_bytes, Ordering::Relaxed);
                        return Ok(());
                    }
                    if let Some(wait) = self.no_route(&current.networks) {
                        return Err(NoRoute(wait).into());
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            } => result,
        };
        drop(trackers);
        if let Some(task) = announcing { let _ = task.await; }
        if cancel.is_cancelled() || result.is_err() {
            self.revoke_route(&rec);
            Self::pause_handle(item, &handle);
        }
        result
    }

    /// Copies librqbit's progress into the items once a second.
    pub fn refresh(&self, items: &[Arc<Item>]) {
        let Some(s) = self.session.get() else { return };
        let handles: HashMap<_, _> = s.with_torrents(|ts| ts.map(|(_, h)| (h.info_hash(), h.clone())).collect());
        {
            let cfg = self.engine.settings();
            let slow = self.slow.load(Ordering::Relaxed);
            let (down, up) = (tighter(cfg.torrent_down_limit, slow), tighter(cfg.torrent_up_limit, slow));
            if s.ratelimits.get_download_bps() != nz(down) {
                s.ratelimits.set_download_bps(nz(down));
            }
            if s.ratelimits.get_upload_bps() != nz(up) {
                s.ratelimits.set_upload_bps(nz(up));
            }
        }
        for item in items {
            let h = {
                let r = item.rec.read().unwrap();
                if r.kind != Kind::Torrent { continue; }
                let Some(hash) = info_hash(&r) else { continue };
                if self.routes.check_owner(hash, &r.id).is_err() { continue; }
                let Some(h) = handles.get(&hash) else { continue };
                if !Self::matches_folder(h, &r) { continue; }
                h
            };
            let mut r = item.rec.write().unwrap();
            let st = h.stats_with_files(false);
            item.done.store(st.progress_bytes, Ordering::Relaxed);
            if !matches!(st.state, librqbit::TorrentStatsState::Initializing { .. }) && st.total_bytes > 0 {
                r.total = Some(st.total_bytes);
            }
            let status = r.status.clone();
            let active = matches!(status, Status::Running | Status::Seeding);
            if st.live.is_some() {
                item.account_upload(&mut r, st.uploaded_bytes);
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
        }
    }

    pub async fn remove(&self, rec: &Record, delete_files: bool) -> Result<()> {
        self.revoke_route(rec);
        let loaded = self.ensure_session(Path::new(&rec.dir)).await;
        if delete_files { loaded?; }
        if !delete_files { self.leftover.lock().unwrap().remove(&rec.id); }
        if let (Some(s), Some(h)) = (self.session.get(), self.handle(rec)) {
            // the same files the engine deletes: the picked ones, and skipped ones it put data in
            let got = h.stats().file_progress;
            let ours = |i: usize| rec.file_prio.get(i).is_none_or(|p| *p > 0) || got.get(i).is_some_and(|n| *n > 0);
            let files: Vec<PathBuf> = h.with_metadata(|m| m.file_infos.iter().enumerate().filter(|(i, f)| !f.attrs.padding && ours(*i))
                .map(|(_, f)| h.output_folder().join(&f.relative_filename)).collect()).unwrap_or_default();
            if let Err(e) = s.delete(TorrentIdOrHash::Hash(h.info_hash()), delete_files).await {
                // the engine has let go of it now, so trying again is up to us; only what's still there,
                // since a new file may take the place of one that went
                if delete_files {
                    self.leftover.lock().unwrap().insert(rec.id.clone(), files.into_iter().filter(|f| f.exists()).collect());
                }
                return Err(e);
            }
            return Ok(());
        }
        let files = if delete_files { self.leftover.lock().unwrap().remove(&rec.id) } else { None };
        if let Some(files) = files {
            let mut stuck = vec![];
            for f in &files {
                match std::fs::remove_file(f) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => stuck.push(f.clone()),
                    _ => {
                        // its folders too, once they're empty, up to the download folder
                        for dir in f.ancestors().skip(1).take_while(|d| *d != Path::new(&rec.dir)) {
                            if !dir.starts_with(&rec.dir) || std::fs::remove_dir(dir).is_err() {
                                break;
                            }
                        }
                    }
                }
            }
            if !stuck.is_empty() {
                let names: Vec<_> = stuck.iter().map(|f| f.display().to_string()).collect();
                self.leftover.lock().unwrap().insert(rec.id.clone(), stuck);
                bail!("Files still on disk: {}", names.join(", "));
            }
        } else if delete_files {
            bail!("The torrent engine has no file list. Check the files in {}", self.destination(rec).display());
        }
        Ok(())
    }

    pub(super) async fn discard_prepared(&self, rec: &Record) {
        let _ = self.remove(rec, false).await;
        if let Some(hash) = info_hash(rec) {
            self.routes.remove(hash, &rec.id);
        }
    }

    pub fn remove_copy(&self, rec: &Record) {
        if let Some(hash) = info_hash(rec) {
            self.routes.remove(hash, &rec.id);
        }
        if let Some(hash) = &rec.info_hash {
            self.trackers.lock().unwrap().remove(hash);
            let prefix = format!("{hash} ");
            self.peer_prev.lock().unwrap().retain(|key, _| !key.starts_with(&prefix));
        }
        self.leftover.lock().unwrap().remove(&rec.id);
        let path = Path::new(&rec.source);
        if path.parent().is_some_and(|dir| dir == self.engine.dir.join("torrents")) {
            let _ = std::fs::remove_file(path);
        }
    }
}

async fn announce_udp(
    engine: &Engine,
    route: &TorrentRoute,
    link: &Arc<crate::link::Link>,
    tracker: &url::Url,
    announce: &Announce,
) -> Result<(Vec<SocketAddr>, Duration)> {
    let host = tracker.host_str().context("Tracker has no host")?;
    let port = tracker.port().context("UDP tracker needs a port")?;
    let ip = engine.resolve_torrent_host(link, host, !route.networks.is_empty()).await?;
    udp_tracker::announce(link, SocketAddr::new(ip, port), announce).await
}

/// Announces to the torrent's UDP trackers through the selected networks and gives librqbit the peers.
async fn announce_loop(engine: Arc<Engine>, route: Arc<TorrentRoute>, handle: Arc<librqbit::ManagedTorrent>, trackers: Vec<url::Url>, status: Trackers, cancel: CancellationToken) {
    let hash = handle.info_hash().as_string();
    let note = |url: &url::Url, info: TrackerInfo| {
        let mut status = status.lock().unwrap();
        if !cancel.is_cancelled() && !route.cancel.is_cancelled() {
            status.entry(hash.clone()).or_default().insert(url.to_string(), info);
        }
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
            if waited >= 240 || handle.with_state(|s| matches!(s, librqbit::ManagedTorrentState::Error(_))) { return; }
            if waited % 10 == 0 {
                tracing::debug!("waiting for the torrent to start: {:?}", handle.stats().state);
            }
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = route.cancel.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
        };
        let mut next = Duration::from_secs(1800);
        let mut delivered = false;
        for t in &trackers {
            let Some(link) = engine.pick_torrent_link(&route.networks) else {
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
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                _ = route.cancel.cancelled() => return,
                result = tokio::time::timeout(Duration::from_secs(20), announce_udp(&engine, &route, &link, t, &a)) => result,
            };
            match result {
                Ok(Ok((peers, interval))) => {
                    tracing::debug!("udp tracker {}: {} peer(s)", tracker_host_kind(t), peers.len());
                    note(t, TrackerInfo { status: "Working".into(), peers: peers.len(), via: Some(link.name()), at: chrono::Utc::now().timestamp_millis() });
                    next = next.min(interval);
                    delivered |= !peers.is_empty();
                    for p in peers {
                        let _ = live.add_announced_peer(p);
                    }
                }
                Ok(Err(e)) => {
                    tracing::debug!("udp tracker {}: announce failed", tracker_host_kind(t));
                    note(t, TrackerInfo { status: format!("Error: {e:#}"), via: Some(link.name()), at: chrono::Utc::now().timestamp_millis(), ..Default::default() });
                }
                Err(_) => {
                    tracing::debug!("udp tracker {}: timed out", tracker_host_kind(t));
                    note(t, TrackerInfo { status: "Didn't answer in 20 s".into(), via: Some(link.name()), at: chrono::Utc::now().timestamp_millis(), ..Default::default() });
                }
            }
        }
        if !delivered {
            next = Duration::from_secs(20); // no network up yet, or trackers silent: try again soon
        }
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = route.cancel.cancelled() => return,
            _ = tokio::time::sleep(next) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn removing_a_torrent_clears_its_tracker_entries() {
        let dir = std::env::temp_dir().join(format!("tt-torrent-cleanup-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), r#"{"listen":"127.0.0.1:0"}"#).unwrap();
        let torrents = Torrents::new(Engine::start(&dir).await.unwrap(), &[]);
        let mut rec = new_record(Kind::Torrent, "magnet:?xt=x", "file".into(), &dir);
        rec.info_hash = Some("0000000000000000000000000000000000000000".into());
        let hash = rec.info_hash.as_ref().unwrap();
        torrents.trackers.lock().unwrap().insert(hash.clone(), HashMap::new());
        torrents.remove_copy(&rec);
        assert!(torrents.trackers.lock().unwrap().is_empty());
        drop(torrents);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tracker_diagnostics_omit_the_endpoint() {
        let url = url::Url::parse("https://user:pass@[2001:db8::1]:8443/private/announce?key=secret").unwrap();
        assert_eq!(tracker_host_kind(&url), "IPv6");
    }


    #[tokio::test]
    async fn magnet_tracker_redirect_keeps_the_scoped_remote_dns_proxy() {
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_url = format!("socks5h://torrent:test-route@{}", proxy.local_addr().unwrap());
        let hash = Id20::new([1; 20]);
        let dir = std::env::temp_dir().join(format!("tt-tracker-{}", uuid::Uuid::new_v4()));
        let session = Session::new_with_opts(dir.clone(), SessionOptions {
            dht: None,
            disable_local_service_discovery: true,
            skip_udp_trackers: true,
            listen: None,
            tracker_proxy: Some(Arc::new(move |got| {
                assert_eq!(got, hash);
                Ok(proxy_url.clone())
            })),
            ..Default::default()
        }).await.unwrap();
        let source = format!("magnet:?xt=urn:btih:{}&tr=http%3A%2F%2Ftracker.invalid%2Fannounce", hash.as_string());
        let add = session.add_torrent(AddTorrent::from_url(source), Some(AddTorrentOptions {
            paused: true,
            ..Default::default()
        }));
        let verify_requests = async {
            for (host, response) in [
                ("tracker.invalid", "HTTP/1.1 302 Found\r\nLocation: http://second.invalid/redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                ("second.invalid", "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
            ] {
                let (mut stream, _) = proxy.accept().await.unwrap();
                assert_eq!(stream.read_u8().await.unwrap(), 5);
                let mut methods = vec![0; stream.read_u8().await.unwrap() as usize];
                stream.read_exact(&mut methods).await.unwrap();
                assert!(methods.contains(&2));
                stream.write_all(&[5, 2]).await.unwrap();
                let mut credentials = [0; 20];
                stream.read_exact(&mut credentials).await.unwrap();
                assert_eq!(&credentials, b"\x01\x07torrent\x0atest-route");
                stream.write_all(&[1, 0]).await.unwrap();
                let mut head = [0; 5];
                stream.read_exact(&mut head).await.unwrap();
                assert_eq!(head, [5, 1, 0, 3, host.len() as u8]);
                let mut hostname = vec![0; host.len()];
                stream.read_exact(&mut hostname).await.unwrap();
                assert_eq!(&hostname, host.as_bytes());
                assert_eq!(stream.read_u16().await.unwrap(), 80);
                stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    assert!(request.len() < 4096);
                    request.push(stream.read_u8().await.unwrap());
                }
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                _ = verify_requests => {}
                _ = add => panic!("magnet stopped before following its tracker redirect"),
            }
        }).await.unwrap();
        session.stop().await;
    }

    #[tokio::test]
    async fn paused_torrent_revokes_its_tracker_credentials_and_keeps_its_owner() {
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream};

        let dir = std::env::temp_dir().join(format!("tt-route-revoke-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), r#"{"listen":"127.0.0.1:0"}"#).unwrap();
        let mut rec = new_record(Kind::Torrent, "", "test".into(), &dir);
        let hash = Id20::new([1; 20]);
        rec.info_hash = Some(hash.as_string());
        rec.networks = vec!["first".into()];
        let engine = Engine::start(&dir).await.unwrap();
        let torrents = Torrents::new(engine.clone(), &[rec.clone()]);
        let route = torrents.routes.start(&engine, hash, &rec.id, &rec.networks).unwrap();
        let proxy = url::Url::parse(&engine.torrent_tracker_proxy(&route).unwrap()).unwrap();
        async fn authenticate(listen: &str, password: &str) -> [u8; 2] {
            let mut socket = TcpStream::connect(listen).await.unwrap();
            socket.write_all(&[5, 2, 0, 2]).await.unwrap();
            let mut reply = [0; 2];
            socket.read_exact(&mut reply).await.unwrap();
            assert_eq!(reply, [5, 2]);
            let mut auth = b"\x01\x07torrent".to_vec();
            auth.push(password.len() as u8);
            auth.extend_from_slice(password.as_bytes());
            socket.write_all(&auth).await.unwrap();
            socket.read_exact(&mut reply).await.unwrap();
            reply
        }
        let listen = engine.internal_proxy_addr().unwrap();
        let password = proxy.password().unwrap();
        assert_eq!(authenticate(listen, password).await, [1, 0]);
        torrents.quiesce_for_network_change(&rec).unwrap();
        assert_eq!(authenticate(listen, password).await, [1, 1]);
        assert!(torrents.routes.active(hash).is_none());
        assert!(torrents.routes.reserve(hash, "another job").is_err());
        let replacement = torrents.routes.start(&engine, hash, &rec.id, &["second".into()]).unwrap();
        assert_eq!(replacement.networks, ["second"]);
        assert_eq!(authenticate(listen, password).await, [1, 1]);
        assert!(route.cancel.is_cancelled());
        engine.stop_networks();
        drop(torrents);
        drop(engine);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn saved_route_is_used_with_and_without_cached_torrent_metadata() {
        let dir = std::env::temp_dir().join(format!("tt-torrent-cache-{}", uuid::Uuid::new_v4()));
        let engine = Engine::load(&dir).unwrap();
        let data = dir.join("data");
        std::fs::create_dir(&data).unwrap();
        let payload = data.join("payload.bin");
        std::fs::write(&payload, b"offline payload").unwrap();
        let metainfo = librqbit::create_torrent(
            &payload, Default::default(), &librqbit::spawn_utils::BlockingSpawner::new(1),
        ).await.unwrap();
        let bytes = metainfo.as_bytes().unwrap();
        let source = dir.join("payload.torrent");
        std::fs::write(&source, &bytes).unwrap();
        let mut rec = new_record(Kind::Torrent, source.to_str().unwrap(), "payload.bin".into(), &data);
        rec.info_hash = Some(metainfo.info_hash().as_string());
        rec.torrent_destination = Some(data);
        rec.file_prio = vec![1];
        rec.networks = vec!["a saved network".into()];
        let hash = info_hash(&rec).unwrap();

        for pass in 0..3 {
            if pass == 1 {
                // With a valid librqbit cache the original .torrent isn't needed.
                std::fs::remove_file(&source).unwrap();
            }
            if pass == 2 {
                // After cache loss the job can recover from its original .torrent.
                std::fs::write(&source, &bytes).unwrap();
                std::fs::remove_dir_all(dir.join("torrents-state")).unwrap();
            }
            let torrents = Torrents::new(engine.clone(), &[rec.clone()]);
            let item = Item::new(rec.clone());
            torrents.run(&item, CancellationToken::new(), false).await.unwrap();
            let route = torrents.routes.active(hash).unwrap();
            assert_eq!(route.networks, rec.networks);
            torrents.stop_sharing(&item);
            assert!(route.cancel.is_cancelled());
            torrents.session.get().unwrap().stop().await;
        }
        let mut duplicate = rec.clone();
        duplicate.networks.clear();
        let conflict = Torrents::new(engine.clone(), &[rec.clone(), duplicate]);
        assert!(conflict.ensure_handle(&rec).await.is_err());
        assert!(!conflict.restore.lock().unwrap().contains_key(&hash));
        assert!(conflict.routes.active(hash).is_none());
        drop(conflict);
        drop(engine);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A finished payload entirely on disk. No WARP account, adapters, DHT,
    /// Internet trackers or listener are needed to exercise a real live handle.
    async fn local_torrent() -> (Arc<super::super::Downloads>, Arc<Item>, Id20, PathBuf) {
        let dir = std::env::temp_dir().join(format!("tt-stop-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), json!({"download_dir":dir}).to_string()).unwrap();
        let data = dir.join("data");
        std::fs::create_dir(&data).unwrap();
        let payload = data.join("payload.bin");
        std::fs::write(&payload, b"offline payload").unwrap();
        let torrent = librqbit::create_torrent(&payload, Default::default(), &librqbit::spawn_utils::BlockingSpawner::new(1)).await.unwrap();
        let source = dir.join("fixture.torrent");
        std::fs::write(&source, torrent.as_bytes().unwrap()).unwrap();
        let mut rec = new_record(Kind::Torrent, source.to_str().unwrap(), "payload.bin".into(), &data);
        rec.info_hash = Some(torrent.info_hash().as_string());
        rec.torrent_destination = Some(data);
        rec.file_prio = vec![1];
        rec.status = Status::Paused;
        rec.uploaded = 17;
        let hash = info_hash(&rec).unwrap();
        std::fs::write(dir.join("downloads.json"), serde_json::to_vec(&[&rec]).unwrap()).unwrap();
        let d = super::super::Downloads::start(Engine::load(&dir).unwrap()).await.unwrap();
        let item = d.item(&rec.id).unwrap();
        d.torrents.ensure_session(&dir).await.unwrap();
        (d, item, hash, dir)
    }

    #[tokio::test]
    async fn pause_waits_for_worker_and_restores_no_active_transport() {
        let (d, item, hash, dir) = local_torrent().await;
        let id = item.id();
        d.resume(&id).await.unwrap();
        // On this single-thread runtime the claimed worker has not run yet.
        assert!(item.worker.load(Ordering::Acquire));
        let mut pause = Box::pin(d.pause(&id));
        assert!(futures_util::poll!(&mut pause).is_pending());
        assert_eq!(d.list()[0].status, Status::Stopping);
        assert!(tokio::time::timeout(Duration::from_secs(1), d.resume(&id)).await.unwrap().is_err());
        assert!(d.force_start(&id).is_err());
        pause.await.unwrap();
        assert_eq!(d.list()[0].status, Status::Paused);
        assert!(!item.worker.load(Ordering::Acquire));
        assert!(d.torrents.routes.active(hash).is_none());
        d.resume(&id).await.unwrap();
        assert!(item.idle(Duration::from_secs(5)).await);
        assert_eq!(d.list()[0].status, Status::Seeding);
        let route = d.torrents.routes.active(hash).unwrap();
        // Inconsistent saved file count makes the live update fail after the
        // new selection has forced the completed job back to Paused.
        item.rec.write().unwrap().file_prio.push(1);
        item.done.store(0, Ordering::Relaxed);
        let error = d.set_file_priority(&id, &[0], 2).await.unwrap_err();
        assert!(error.to_string().contains("file selection is invalid"));
        assert!(route.cancel.is_cancelled());
        assert!(d.torrents.handle(&item.rec.read().unwrap()).unwrap().live().is_none());
        assert_eq!(d.list()[0].status, Status::Paused);
        item.rec.write().unwrap().file_prio.pop();
        d.stop_for_shutdown().await;
        d.torrents.session.get().unwrap().stop().await;
        let restored = super::super::Downloads::start(Engine::load(&dir).unwrap()).await.unwrap();
        restored.torrents.ensure_session(&dir).await.unwrap();
        let restored_item = restored.item(&id).unwrap();
        let h = restored.torrents.handle(&restored_item.rec.read().unwrap()).unwrap();
        for _ in 0..3 {
            restored.kick();
            restored.schedule_tick();
            restored.torrents.refresh(std::slice::from_ref(&restored_item));
            tokio::task::yield_now().await;
            assert_eq!(restored.list()[0].status, Status::Paused);
            assert_eq!(restored.list()[0].uploaded, 17);
            assert!(h.is_paused() && h.live().is_none());
            assert!(restored.torrents.routes.active(hash).is_none());
            assert!(!restored_item.announcing());
        }
        restored.torrents.session.get().unwrap().stop().await;
        drop(h);
        drop(restored);
        drop(d);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn pause_all_catches_completion_and_waits_for_the_last_announce() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::UdpSocket;

        let (d, item, hash, dir) = local_torrent().await;
        d.resume(&item.id()).await.unwrap();
        assert!(item.idle(Duration::from_secs(5)).await);
        assert_eq!(d.list()[0].status, Status::Seeding);
        let route = d.torrents.routes.active(hash).unwrap();
        let (local, mut peer) = tokio::io::duplex(16);
        let mut stream = RoutedPeer::new(local, &route);
        stream.write_all(b"before").await.unwrap();
        let mut bytes = [0; 6];
        peer.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"before");

        // Exercise the BEP 15 client on loopback. Keep the announce in flight
        // while pausing and let the task unwind only after checking Stopping.
        let tracker = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let to = tracker.local_addr().unwrap();
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let token = item.cancel.lock().unwrap().clone().unwrap();
        *item.announcer.lock().unwrap() = Some(tokio::spawn(async move {
            let socket = crate::link::Datagram::Direct(sender, None, CancellationToken::new());
            let announce = Announce { info_hash: hash.0, peer_id: new_peer_id(), downloaded: 0, left: 0, uploaded: 0 };
            tokio::select! {
                _ = token.cancelled() => {}
                _ = udp_tracker::announce_on(socket, to, &announce) => panic!("unexpected tracker completion"),
            }
            wait.await.unwrap();
        }));
        let mut buf = [0; 128];
        let (n, from) = tokio::time::timeout(Duration::from_secs(2), tracker.recv_from(&mut buf)).await.unwrap().unwrap();
        assert_eq!(n, 16);
        assert_eq!(buf[8..12], 0u32.to_be_bytes());
        let mut reply = [0; 16];
        reply[4..8].copy_from_slice(&buf[12..16]);
        reply[8..].copy_from_slice(&1u64.to_be_bytes());
        tracker.send_to(&reply, from).await.unwrap();
        let (n, source) = tokio::time::timeout(Duration::from_secs(2), tracker.recv_from(&mut buf)).await.unwrap().unwrap();
        assert_eq!(source, from);
        assert_eq!(n, 98);
        assert_eq!(buf[8..12], 1u32.to_be_bytes());
        assert_eq!(buf[16..36], hash.0);
        let operation = item.operation.lock().await;
        item.set_status(Status::Running, None);
        let mut pause = Box::pin(d.apply_to_all("pause"));
        assert!(futures_util::poll!(&mut pause).is_pending());
        // The worker completed between the bulk snapshot and operation lock.
        item.set_status(Status::Seeding, None);
        drop(operation);
        assert!(futures_util::poll!(&mut pause).is_pending());
        assert_eq!(d.list()[0].status, Status::Stopping);
        assert_eq!(d.apply_to_all("resume").await.unwrap()["done"], 0);
        assert!(route.cancel.is_cancelled());
        release.send(()).unwrap();
        let result = pause.await.unwrap();
        assert_eq!(result, json!({"done":1,"failed":[]}));
        assert_eq!(d.list()[0].status, Status::Done);
        assert!(!item.announcing());
        assert!(d.torrents.routes.active(hash).is_none());
        assert!(stream.write_all(b"after").await.is_err());
        drop(stream);
        assert_eq!(peer.read(&mut bytes).await.unwrap(), 0);
        assert!(tokio::time::timeout(Duration::from_millis(50), tracker.recv(&mut buf)).await.is_err());
        assert_eq!(d.apply_to_all("resume").await.unwrap()["done"], 1);
        assert!(item.idle(Duration::from_secs(5)).await);
        assert!(d.torrents.routes.active(hash).is_some());
        assert!(route.cancel.is_cancelled());
        d.stop_for_shutdown().await;
        assert!(d.torrents.routes.active(hash).is_none());
        d.torrents.session.get().unwrap().stop().await;
        drop(d);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn revoked_peer_io_cannot_write() {
        use tokio::io::AsyncWriteExt;
        let dir = std::env::temp_dir().join(format!("tt-peer-{}", uuid::Uuid::new_v4()));
        let engine = Engine::load(&dir).unwrap();
        let route = engine.new_torrent_route(&["selected".into()]);
        let (mut local, _remote) = tokio::io::duplex(16);
        let mut peer = RoutedPeer::new(&mut local, &route);
        peer.write_all(b"before").await.unwrap();
        route.cancel.cancel();
        assert!(peer.write_all(b"after").await.is_err());
        assert!(peer.flush().await.is_err());
        drop(engine);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn udp_trackers_are_unique_in_original_order() {
        let source = "magnet:?tr=udp://a.invalid:80&tr=https://b.invalid&tr=udp://b.invalid:80&tr=udp://a.invalid:80";
        let urls: Vec<_> = udp_trackers(source).into_iter().map(|url| url.to_string()).collect();
        assert_eq!(urls, ["udp://a.invalid:80", "udp://b.invalid:80"]);
    }
}
