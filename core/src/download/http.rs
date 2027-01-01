//! HTTP(S) downloads split across networks: the file is cut into chunks, each network runs a few
//! streams that take the next chunk as they finish, so a faster network does more of the file.
//! Near the end an idle stream may re-fetch a slow network's chunk; the first copy wins.

use super::fetch;
use super::{new_record, redact, Downloads, Extra, Item, Kind, LinkRefused, NoRoute, Record, Wait};
use crate::link::Link;
use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use std::collections::{HashMap, VecDeque};
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

/// Most streams one network runs for one download. Each network starts with START_STREAMS and
/// adds one at a time while that makes it faster (see Lane).
const STREAMS_PER_NETWORK: usize = 4;
const START_STREAMS: usize = 2;
const MIN_CHUNK: u64 = 1 << 20;
const MAX_CHUNK: u64 = 8 << 20;
// The work queue also needs one index per chunk.
const MAX_CHUNKS: u64 = 1 << 20;

pub(super) fn part_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".ttpart");
    PathBuf::from(p)
}

// A partial may have been replaced while the download was paused.
fn open_part(path: &Path, create: bool, truncate: bool) -> Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    anyhow::ensure!(file.metadata()?.is_file(), "The partial download is not a regular file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        anyhow::ensure!(file.metadata()?.nlink() == 1, "The partial download has another name on disk");
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle};
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        anyhow::ensure!(info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 && info.nNumberOfLinks == 1,
            "The partial download points to another file");
    }
    if truncate { file.set_len(0)?; }
    Ok(file)
}

/// How much is gathered before a write to disk.
const WRITE_BATCH: usize = 256 << 10;

/// Connections are opened straight into that network's tunnel (no hop through the proxy).
fn client_for(d: &Downloads, link: &Arc<Link>, networks: &[String], source: &str, extra: Option<&Extra>) -> Result<fetch::Client> {
    fetch::Client::new(&d.engine, link, networks, source, extra.and_then(|x| x.user_agent.as_deref()).unwrap_or("Mozilla/5.0 (Windows NT 10.0; Win64; x64) TwinTunnel/1.0"))
}

/// The networks a download uses now: the ones it was given (that can carry traffic), or the
/// automatic choice (balanced networks; backups only while no balanced one is up).
pub(super) fn links_for(d: &Downloads, networks: &[String], source: &str, url: &str) -> Vec<Arc<Link>> {
    if let Some((id, fallback)) = pin_for(d, source, url) {
        // both the download's own choice and the site's rule hold
        if !networks.is_empty() && !networks.contains(&id) {
            return if fallback { d.engine.usable().into_iter().filter(|l| networks.contains(&l.id())).collect() } else { vec![] };
        }
        if let Some(link) = d.engine.usable().into_iter().find(|l| l.id() == id) {
            return vec![link];
        }
        if !fallback {
            return vec![];
        }
    }
    if networks.is_empty() {
        let auto = d.engine.auto_links();
        // while a call or game runs on a network, new downloads use the others if there are any
        let quiet: Vec<Arc<Link>> = auto.iter().filter(|l| !d.engine.realtime_on(l)).cloned().collect();
        return if quiet.is_empty() { auto } else { quiet };
    }
    d.engine.usable().into_iter().filter(|l| networks.contains(&l.id())).collect()
}

fn pin_for(d: &Downloads, source: &str, url: &str) -> Option<(String, bool)> {
    let url = url::Url::parse(url).ok()?;
    let origin = url::Url::parse(source).ok();
    d.engine.site_pin(url.host_str()?, origin.as_ref().and_then(|u| u.host_str()))
}

/// Why a download has no network: its networks hit their data limits, or they're just down.
fn no_route(d: &Downloads, networks: &[String], source: &str, url: &str) -> anyhow::Error {
    let pin = pin_for(d, source, url).filter(|(_, fallback)| !fallback).map(|(id, _)| [id]);
    let networks = pin.as_ref().map_or(networks, |id| id.as_slice());
    let capped = d.engine.links().iter().filter(|l| networks.is_empty() || networks.contains(&l.id())).any(|l| l.enabled() && l.capped());
    let up = d.engine.links().iter().filter(|l| networks.is_empty() || networks.contains(&l.id())).any(|l| l.enabled() && !l.capped() && matches!(l.state(), crate::link::LinkState::Up | crate::link::LinkState::NoInternet));
    anyhow::Error::new(NoRoute(if capped && !up { Wait::Quota } else { Wait::Network }))
}

/// A server answer that means the link itself is no good (expired, not allowed, gone).
fn refused(status: http::StatusCode) -> Option<anyhow::Error> {
    use http::StatusCode as S;
    matches!(status, S::UNAUTHORIZED | S::FORBIDDEN | S::NOT_FOUND | S::GONE)
        .then(|| anyhow::Error::new(LinkRefused(format!("the server refused the link ({status}). It may have expired: replace it with a fresh one"))))
}

/// The server's strong validator (ETag), if it sent one: weak ones can't identify a byte range.
fn strong_etag(resp: &fetch::Response) -> Option<String> {
    let v = resp.headers().get(http::header::ETAG)?.to_str().ok()?.trim();
    (v.len() >= 2 && v.starts_with('"') && v.ends_with('"')).then(|| v.to_string())
}

fn file_name(resp: &fetch::Response) -> String {
    resp.headers().get(http::header::CONTENT_DISPOSITION)
        .and_then(|v| std::str::from_utf8(v.as_bytes()).ok())
        .and_then(disposition_name)
        .or_else(|| {
            let last = resp.url().path_segments()?.next_back()?;
            safe_server_name(&percent_decode(last))
        })
        .unwrap_or_else(|| "download".into())
}

/// Prefer RFC 6266's extended value when it decodes to a usable name.
/// Some servers send malformed UTF-8 or an unknown encoding, along with a basic fallback.
fn disposition_name(header: &str) -> Option<String> {
    let (mut quoted, mut escaped) = (false, false);
    let params = header.split(|c| {
        if escaped {
            escaped = false;
        } else if c == '"' {
            quoted = !quoted;
        } else if c == '\\' && quoted {
            escaped = true;
        } else if c == ';' && !quoted {
            return true;
        }
        false
    });
    let mut basic = None;
    for (name, value) in params.skip(1).filter_map(|s| s.split_once('=')) {
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("filename*") {
            if let Some(decoded) = extended_name(value).and_then(|name| safe_server_name(&name)) {
                return Some(decoded);
            }
        } else if name.eq_ignore_ascii_case("filename") && basic.is_none() {
            if let Some(rest) = value.strip_prefix('"') {
                if let Some(inner) = rest.strip_suffix('"') {
                    let mut chars = inner.chars();
                    let mut name = String::new();
                    while let Some(c) = chars.next() {
                        if c == '\\' {
                            let Some(escaped) = chars.next() else { break };
                            name.push(escaped);
                        } else {
                            name.push(c);
                        }
                    }
                    basic = safe_server_name(&name);
                }
            } else {
                basic = safe_server_name(value);
            }
        }
    }
    basic
}

fn extended_name(value: &str) -> Option<String> {
    let (charset, rest) = value.split_once('\'')?;
    let (_, mut encoded) = rest.split_once('\'')?;
    let mut bytes = Vec::with_capacity(encoded.len());
    while let Some(&next) = encoded.as_bytes().first() {
        if next == b'%' {
            let hex = encoded.get(1..3)?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            encoded = &encoded[3..];
        } else if next.is_ascii_alphanumeric() || b"!#$&+-.^_\x60|~".contains(&next) {
            bytes.push(next);
            encoded = &encoded[1..];
        } else {
            return None;
        }
    }
    if charset.eq_ignore_ascii_case("UTF-8") {
        String::from_utf8(bytes).ok()
    } else if charset.eq_ignore_ascii_case("ISO-8859-1") {
        Some(bytes.into_iter().map(char::from).collect())
    } else {
        None
    }
}

fn safe_server_name(name: &str) -> Option<String> {
    // Never let a server pick a path: keep only a plain file name.
    let clean: String = name.chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { '_' } else { c })
        .collect();
    let clean = clean.trim().trim_matches('.').trim();
    valid_name(clean).then(|| clean.to_owned())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into()
}

/// "name.ext" -> "name (1).ext" until nothing is in the way.
pub(crate) fn available_name(dir: &Path, name: &str, reserved: impl Fn(&str) -> bool) -> String {
    let free = |name: &str| {
        let path = dir.join(name);
        !reserved(name) && std::fs::symlink_metadata(&path).is_err()
            && std::fs::symlink_metadata(part_path(&path)).is_err()
    };
    if free(name) { return name.to_string(); }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|n| free(n.as_str()))
        .unwrap()
}

pub(super) fn custom_name(name: &str) -> Result<String> {
    let name = name.trim();
    if !valid_name(name) { bail!("Enter a valid filename without folders"); }
    Ok(name.to_owned())
}

pub(in crate::download) fn valid_name(name: &str) -> bool {
    let reserved = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(reserved.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || reserved.strip_prefix("COM").or_else(|| reserved.strip_prefix("LPT"))
            .is_some_and(|n| matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}"));
    !name.is_empty() && name == name.trim() && !name.ends_with('.') && !device
        && !name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
}

fn probe_size(status: http::StatusCode, range: Option<&str>, length: Option<u64>) -> Result<(Option<u64>, bool)> {
    if status != http::StatusCode::PARTIAL_CONTENT {
        return Ok((length, false));
    }
    match range.and_then(content_range) {
        Some((0, 0, total)) if total != Some(0) && length.is_none_or(|n| n == 1) => Ok((total, total.is_some())),
        _ => bail!("The server sent an invalid range for the download"),
    }
}

fn chunk_flags(total: u64, size: u64) -> Result<Vec<bool>> {
    let count = total.div_ceil(size);
    anyhow::ensure!(count <= MAX_CHUNKS, "The file has too many download parts");
    let mut flags = Vec::new();
    flags.try_reserve_exact(count as usize).context("Not enough memory for the download parts")?;
    flags.resize(count as usize, false);
    Ok(flags)
}

/// `source`: the address the user followed, whose site rule holds wherever it led (`url`).
pub(super) async fn prepare_record(d: &Downloads, source: &str, url: &str, networks: &[String], dir: &Path, extra: Option<&Extra>) -> Result<(Record, Vec<Arc<Link>>)> {
    let links = links_for(d, networks, source, url);
    let link = links.first().ok_or_else(|| anyhow!("No network can carry traffic now. Add or turn on a network first"))?;
    let resp = client_for(d, link, networks, source, extra)?.get(url).browser(extra)
        .header(http::header::RANGE, "bytes=0-0")
        .send()
        .await
        .map_err(|e| anyhow!("could not reach the server through {}: {}", link.name(), redact(&e.to_string())))?;
    let status = resp.status();
    if !status.is_success() {
        bail!("the server answered {status}");
    }
    let etag = strong_etag(&resp);
    let range = resp.headers().get(http::header::CONTENT_RANGE).and_then(|v| v.to_str().ok());
    let (total, ranges) = probe_size(status, range, resp.content_length())?;
    let name = file_name(&resp);
    let mut rec = new_record(Kind::Http, source, name, dir);
    rec.url = Some(resp.url().to_string());
    rec.total = total;
    rec.ranges = ranges;
    rec.etag = etag;
    if let (true, Some(t)) = (ranges, total) {
        // about 16 chunks per network at least, within 1-8 MiB
        rec.chunk_size = (t / (16 * links.len().max(1) as u64)).clamp(MIN_CHUNK, MAX_CHUNK);
        rec.chunks_done = chunk_flags(t, rec.chunk_size)?;
    }
    Ok((rec, links))
}

/// Bytes already written to the same partial file can be kept or overwritten.
pub(super) fn replacement_space(rec: &Record, probe: &Record, same_path: bool) -> u64 {
    let total = probe.total.unwrap_or(0);
    if !same_path { return total; }
    let part = part_path(&Path::new(&rec.dir).join(&rec.name));
    if std::fs::metadata(part).map(|m| m.len()).ok() != rec.total { return total; }
    let old_total = rec.total.unwrap_or(0);
    let done: u64 = rec.chunks_done.iter().enumerate().filter(|(_, done)| **done)
        .map(|(i, _)| rec.chunk_size.min(old_total.saturating_sub((i as u64).saturating_mul(rec.chunk_size)))).sum();
    total.saturating_sub(done)
}

#[derive(Default)]
struct Work {
    queue: VecDeque<usize>,
    /// chunk -> (network id, started, re-fetched by a second network)
    active: HashMap<usize, (String, Instant, bool)>,
    /// Chunk failures since the last success, over every network.
    fails_in_row: u32,
    /// Flushed by the workers. A checkpoint must sync the file before saving these bits.
    pending: HashMap<usize, (String, u64)>,
    /// Set when the run should stop for every stream: the link was refused, or nothing works.
    stop: Option<anyhow::Error>,
}

impl Work {
    fn received(&self, item: &Item, chunk: usize) -> bool {
        self.pending.contains_key(&chunk) || item.rec.read().unwrap().chunks_done[chunk]
    }
}

/// Commit only the chunks already flushed when the disk sync began. Workers can keep writing
/// new chunks during the sync, but their bits belong to the next checkpoint.
async fn checkpoint(work: &Mutex<Work>, item: &Item, sync: impl Future<Output = std::io::Result<()>>) -> Result<()> {
    let chunks: Vec<_> = work.lock().unwrap().pending.keys().copied().collect();
    if chunks.is_empty() {
        return Ok(());
    }
    sync.await.context("Could not save download data to disk")?;
    let mut work = work.lock().unwrap();
    let mut record = item.rec.write().unwrap();
    for index in chunks {
        record.chunks_done[index] = true;
        work.pending.remove(&index);
    }
    Ok(())
}

fn forget_unsynced_chunks(work: &Mutex<Work>, item: &Item) {
    for (_, (link, bytes)) in work.lock().unwrap().pending.drain() {
        item.uncredit(&link, bytes);
    }
}

/// One network's share of a download: how many of its streams may take work, adjusted every two
/// seconds from the useful bytes it delivered. More streams only while they help; fewer when the
/// server says it's busy (429/503) or the disk can't keep up.
struct Lane {
    target: std::sync::atomic::AtomicUsize,
    /// bytes this network delivered that counted (duplicates dropped)
    useful: std::sync::atomic::AtomicU64,
    overloaded: std::sync::atomic::AtomicBool,
    disk_slow: std::sync::atomic::AtomicBool,
    ctl: Mutex<LaneCtl>,
}

#[derive(Default)]
struct LaneCtl {
    last: u64,
    /// rate before the last stream was added: if adding didn't help, it's taken back
    before_growth: Option<u64>,
    hold_until: Option<Instant>,
}

/// Tests compare against the old fixed stream count with TT_FIXED_STREAMS=4.
fn fixed_streams() -> Option<usize> {
    std::env::var("TT_FIXED_STREAMS").ok()?.parse().ok().filter(|n| (1..=STREAMS_PER_NETWORK).contains(n))
}

impl Lane {
    fn new() -> Lane {
        Lane {
            target: fixed_streams().unwrap_or(START_STREAMS).into(),
            useful: 0.into(),
            overloaded: false.into(),
            disk_slow: false.into(),
            ctl: Mutex::new(LaneCtl::default()),
        }
    }

    /// One window's decision. `cap` is the most streams allowed now (1 while a call or game runs on
    /// this network, with protection on).
    fn adjust(&self, cap: usize) {
        if let Some(n) = fixed_streams() {
            self.target.store(n.min(cap), Ordering::Relaxed);
            return;
        }
        let now = Instant::now();
        let mut c = self.ctl.lock().unwrap();
        let total = self.useful.load(Ordering::Relaxed);
        let rate = total.saturating_sub(c.last);
        c.last = total;
        let t = self.target.load(Ordering::Relaxed);
        let held = c.hold_until.is_some_and(|h| now < h);
        let next = if self.overloaded.swap(false, Ordering::Relaxed) {
            c.before_growth = None;
            c.hold_until = Some(now + Duration::from_secs(10));
            (t / 2).max(1)
        } else if self.disk_slow.swap(false, Ordering::Relaxed) {
            c.before_growth = None;
            c.hold_until = Some(now + Duration::from_secs(10));
            t.saturating_sub(1).max(1)
        } else if let Some(before) = c.before_growth.take() {
            // the last stream added less than 10%: take it back and stop trying for a while
            if rate * 10 < before * 11 {
                c.hold_until = Some(now + Duration::from_secs(20));
                t.saturating_sub(1).max(1)
            } else {
                t
            }
        } else if !held && t < STREAMS_PER_NETWORK && rate > 0 {
            c.before_growth = Some(rate);
            t + 1
        } else {
            t
        };
        self.target.store(next.min(cap).max(1), Ordering::Relaxed);
    }
}

/// Chunk failures in a row, across all networks, before this run gives up (and the download waits
/// to retry with a growing pause).
const GIVE_UP_AFTER: u32 = 12;

pub(super) async fn run(d: &Arc<Downloads>, item: &Arc<Item>, cancel: CancellationToken) -> Result<()> {
    let mut moved = None;
    while run_on(d, item, &cancel, moved).await? { moved = Some(Instant::now()); }
    Ok(())
}

pub(super) fn prepare_part(d: &Downloads, item: &Arc<Item>, part: &Path, total: u64) -> Result<std::fs::File> {
    let had_chunks = item.rec.read().unwrap().chunks_done.contains(&true);
    if had_chunks {
        match open_part(part, false, false) {
            Ok(file) if file.metadata()?.len() == total => return Ok(file),
            Ok(_) => {}
            Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) => {}
            Err(error) => return Err(error),
        }
        // If a crash follows extending the file back to its full length, the old bitmap
        // must never claim that the missing bytes were already downloaded.
        d.save_record_change(item, |record| {
            record.chunks_done.fill(false);
            record.contribution.clear();
        }).context("Could not save the reset before recreating the partial download")?;
        tracing::warn!(job = item.diagnostic_number, "Partial download is missing or shortened; downloading again");
        item.done.store(0, Ordering::Relaxed);
        item.per_link.lock().unwrap().clear();
    }
    let file = open_part(part, true, true)?;
    file.set_len(total)?;
    Ok(file)
}

/// Compare identities, not labels. Only the freshly filtered routes may acquire workers.
fn lane_changes<'a, T>(active: &[Arc<T>], eligible: &'a [Arc<T>]) -> (bool, Vec<&'a Arc<T>>) {
    let joining: Vec<_> = eligible.iter()
        .filter(|next| !active.iter().any(|old| Arc::ptr_eq(old, next)))
        .collect();
    if !eligible.is_empty() && joining.len() == eligible.len() {
        (true, vec![])
    } else {
        (false, joining)
    }
}

/// True when the networks it should use have changed (the main one is back, so the backup should
/// rest): run it again, from where it is.
async fn run_on(d: &Arc<Downloads>, item: &Arc<Item>, cancel: &CancellationToken, moved_at: Option<Instant>) -> Result<bool> {
    let mut rec = item.rec.read().unwrap().clone();
    if cancel.is_cancelled() { return Ok(false); }
    if rec.http_publication.is_some() {
        rec.recover_http_publication();
        if rec.http_finished {
            let mut current = item.rec.write().unwrap();
            current.name = rec.name.clone();
            current.total = rec.total;
            current.http_finished = true;
            current.http_publication = None;
        }
    }
    let url = rec.url.clone().unwrap_or(rec.source.clone());
    let path = PathBuf::from(&rec.dir).join(&rec.name);
    let part = part_path(&path);
    let extra = rec.extra.clone();
    if finished(&rec) {
        verify(&rec, &path, cancel).await?;
        item.done.store(rec.total.unwrap_or(0), Ordering::Relaxed);
        return Ok(false);
    }

    anyhow::ensure!(!rec.http_finished, "The finished download file is missing. Check the download folder");
    if let Some(pending) = &rec.http_publication {
        if pending.matches(&part) {
            return d.finish_http(item, &part, pending.total, cancel).map(|()| false);
        }
        bail!("The finished download file is missing. Check the download folder");
    }

    let links = links_for(d, &rec.networks, &rec.source, &url);
    if links.is_empty() {
        return Err(no_route(d, &rec.networks, &rec.source, &url));
    }
    if !rec.ranges || rec.total.is_none() {
        // The server can't split the file: one stream, over the first network.
        item.done.store(0, Ordering::Relaxed);
        item.per_link.lock().unwrap().clear();
        let link = &links[0];
        let client = client_for(d, link, &rec.networks, &rec.source, extra.as_deref())?;
        whole_file(d, item, &client, &url, &part, extra.as_deref(), cancel).await?;
        if cancel.is_cancelled() { return Ok(false); }
        verify(&rec, &part, cancel).await?;
        if cancel.is_cancelled() {
            return Ok(false);
        }
        let n = item.done.load(Ordering::Relaxed);
        return d.finish_http(item, &part, n, cancel).map(|()| false);
    }

    let total = rec.total.unwrap();
    let cs = rec.chunk_size;
    anyhow::ensure!(cs != 0 && total != 0 && total.div_ceil(cs) == rec.chunks_done.len() as u64
        && rec.chunks_done.len() as u64 <= MAX_CHUNKS, "The saved download parts are invalid");
    let file = {
        let (downloads, item, part) = (d.clone(), item.clone(), part.clone());
        let file = tokio::task::spawn_blocking(move || prepare_part(&downloads, &item, &part, total)).await??;
        tokio::fs::File::from_std(file)
    };
    if cancel.is_cancelled() { return Ok(false); }
    let rec = item.rec.read().unwrap().clone();
    let mut queue = VecDeque::new();
    queue.try_reserve_exact(rec.chunks_done.iter().filter(|done| !**done).count())
        .context("Not enough memory for the download parts")?;
    queue.extend(rec.chunks_done.iter().enumerate().filter(|(_, done)| !**done).map(|(i, _)| i));
    let work = Arc::new(Mutex::new(Work {
        queue,
        ..Work::default()
    }));
    let round = cancel.child_token();
    let mut tasks = tokio::task::JoinSet::new();
    let mut lanes = Vec::new();
    let start = |link: &Arc<Link>, client: fetch::Client, tasks: &mut tokio::task::JoinSet<Arc<Link>>| {
        let lane = Arc::new(Lane::new());
        for slot in 0..STREAMS_PER_NETWORK {
            let (d, item, work, round, link, client, url, part, lane) =
                (d.clone(), item.clone(), work.clone(), round.clone(), link.clone(), client.clone(), url.clone(), part.clone(), lane.clone());
            tasks.spawn(async move {
                worker(&d, &item, &work, &round, &link, &lane, slot, &client, &url, &part, total, cs).await;
                link
            });
        }
        (link.clone(), lane, STREAMS_PER_NETWORK)
    };
    let make_client = |link: &Arc<Link>| client_for(d, link, &rec.networks, &rec.source, extra.as_deref());
    let clients: Vec<_> = links.iter().map(make_client).collect::<Result<_>>()?;
    for (link, client) in links.iter().zip(clients) {
        lanes.push(start(link, client, &mut tasks));
    }
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tick.tick().await;
    let mut elsewhere = 0;
    let saved = loop {
        tokio::select! {
            result = tasks.join_next() => match result {
                None => break checkpoint(&work, item, file.sync_all()).await,
                Some(Ok(link)) => {
                    // Once the last stream exits, a reconnected link can join again.
                    lanes.retain_mut(|(active, _, running)| {
                        if Arc::ptr_eq(active, &link) { *running -= 1; }
                        *running != 0
                    });
                }
                Some(Err(error)) => {
                    round.cancel();
                    while tasks.join_next().await.is_some() {}
                    break Err(anyhow!("Download worker stopped unexpectedly: {error}"));
                }
            },
            _ = tick.tick(), if !round.is_cancelled() => {
                if let Err(error) = checkpoint(&work, item, file.sync_all()).await {
                    round.cancel();
                    while tasks.join_next().await.is_some() {}
                    break Err(error);
                }
                for (link, lane, _) in &lanes {
                    let cap = if d.engine.realtime_on(link) { 1 } else { STREAMS_PER_NETWORK };
                    lane.adjust(cap);
                }
                let now = links_for(d, &rec.networks, &rec.source, &url);
                let active: Vec<_> = lanes.iter().map(|(link, _, _)| link.clone()).collect();
                let (moved, joining) = lane_changes(&active, &now);
                // Only join an existing route when it still has eligible workers. Reuse
                // the same queue and checkpoint so no in-flight pieces are discarded.
                for link in joining {
                    if let Ok(client) = make_client(link) {
                        lanes.push(start(link, client, &mut tasks));
                    }
                }
                // A full tier change still drains the old round before switching.
                let settled = moved_at.is_none_or(|at| at.elapsed() > Duration::from_secs(300));
                elsewhere = if moved && settled { elsewhere + 1 } else { 0 };
                if elsewhere == 3 { round.cancel(); }
            }
        }
    };
    // All writers must close before reading the file's modification time or renaming it.
    drop(file);
    if let Err(error) = saved {
        forget_unsynced_chunks(&work, item);
        return Err(error);
    }
    if cancel.is_cancelled() {
        return Ok(false);
    }
    let stop = work.lock().unwrap().stop.take();
    if item.rec.read().unwrap().chunks_done.iter().all(|d| *d) {
        let rec = item.rec.read().unwrap().clone();
        verify(&rec, &part, cancel).await?;
        if cancel.is_cancelled() {
            return Ok(false); // stopped or removed while checking: the partial keeps its name
        }
        item.done.store(total, Ordering::Relaxed);
        return d.finish_http(item, &part, total, cancel).map(|()| false);
    }
    if round.is_cancelled() {
        return Ok(true);
    }
    match stop {
        Some(e) if e.downcast_ref::<LinkRefused>().is_some() => Err(e),
        // its networks went away: that's waiting, not failing
        _ if links_for(d, &rec.networks, &rec.source, &url).is_empty() => Err(no_route(d, &rec.networks, &rec.source, &url)),
        Some(e) => Err(e),
        None => bail!("the download stopped before the file was complete"),
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Publication {
    pub name: String,
    pub total: u64,
    pub identity: ([u64; 2], std::time::SystemTime),
}

impl Publication {
    pub fn from_part(name: String, total: u64, part: &Path) -> Result<Self> {
        let file = open_part(part, false, false)?;
        anyhow::ensure!(file.metadata()?.len() == total, "The finished partial file has changed");
        file.sync_all()?;
        Ok(Self { name, total, identity: crate::disk::file_identity(&file)? })
    }

    pub fn matches(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == self.total)
            && std::fs::File::open(path).ok().and_then(|f| crate::disk::file_identity(&f).ok()) == Some(self.identity)
    }
}

/// Whether the downloader already published its file before the worker exited.
pub(super) fn finished(rec: &Record) -> bool {
    rec.http_finished && std::fs::symlink_metadata(Path::new(&rec.dir).join(&rec.name))
        .is_ok_and(|m| m.is_file() && Some(m.len()) == rec.total)
}

fn whole_length(status: http::StatusCode, length: Option<u64>, expected: Option<u64>) -> Result<Option<u64>> {
    anyhow::ensure!(status == http::StatusCode::OK, "Expected a whole file, but the server answered {status}");
    anyhow::ensure!(!matches!((length, expected), (Some(n), Some(want)) if n != want), "The server sent a different file size");
    Ok(expected.or(length))
}

/// One request for the whole file, written from the start.
async fn whole_file(d: &Downloads, item: &Item, client: &fetch::Client, url: &str, part: &Path, extra: Option<&Extra>, cancel: &CancellationToken) -> Result<()> {
    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Ok(()),
        result = client.get(url).browser(extra).send() => result.map_err(|e| anyhow!(redact(&e.to_string())))?,
    };
    if let Some(e) = refused(resp.status()) {
        return Err(e);
    }
    let expected = item.rec.read().unwrap().total;
    let want = whole_length(resp.status(), resp.content_length(), expected)?;
    let mut file = tokio::fs::File::from_std(open_part(part, true, true)?);
    let id = resp.link_id.clone();
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Ok(()),
        result = async {
            let mut f = tokio::io::BufWriter::with_capacity(WRITE_BATCH, &mut file);
            let mut body = resp.bytes_stream();
            let mut got = 0u64;
            while let Some(chunk) = body.next().await {
                let chunk = chunk.context("the connection dropped")?;
                got += chunk.len() as u64;
                anyhow::ensure!(want.is_none_or(|n| got <= n), "The server sent a different file size");
                f.write_all(&chunk).await?;
                item.credit(&id, chunk.len() as u64);
                item.http_limit.take(chunk.len()).await;
                d.slow.take(chunk.len()).await;
            }
            f.flush().await?;
            if want.is_some_and(|w| w != got) {
                bail!("the connection ended early ({got} of {} bytes)", want.unwrap_or(0));
            }
            Ok(())
        } => result,
    };
    // Tokio may still have a disk write in progress when the request is cancelled.
    if cancel.is_cancelled() { file.flush().await?; }
    result
}

/// Bytes of a chunk counted as they arrive, taken back unless the chunk is finished.
struct Counted<'a> {
    item: &'a Item,
    lane: &'a Lane,
    link: String,
    n: u64,
    kept: bool,
}

impl Counted<'_> {
    fn add(&mut self, n: u64) {
        self.n += n;
        self.item.credit(&self.link, n);
        self.lane.useful.fetch_add(n, Ordering::Relaxed);
    }

    fn keep_chunk(&mut self, work: &Mutex<Work>, index: usize) {
        let mut work = work.lock().unwrap();
        if !work.received(self.item, index) {
            work.pending.insert(index, (std::mem::take(&mut self.link), self.n));
            self.kept = true;
        }
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        if !self.kept {
            self.item.uncredit(&self.link, self.n);
            let _ = self.lane.useful.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| Some(v.saturating_sub(self.n)));
        }
    }
}

/// The server sent a piece of something else: the file behind the link isn't the one this
/// download started with. Its bytes are never written.
#[derive(Debug)]
struct Changed(String);
impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Changed {}

/// "bytes 0-99/1000" -> (0, 99, Some(1000)); the total may be "*".
fn content_range(v: &str) -> Option<(u64, u64, Option<u64>)> {
    let v = v.trim();
    let (unit, rest) = v.split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") { return None; }
    let rest = rest.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (a, b) = range.split_once('-')?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?, total))
}

/// Checks that a 206 holds exactly the bytes asked for, of the same file.
fn check_part(range: Option<&str>, etag: Option<&str>, start: u64, end: u64, total: u64, want_etag: Option<&str>) -> Result<()> {
    let (a, b, t) = range.and_then(content_range).ok_or_else(|| anyhow!("the server didn't say which part of the file it sent"))?;
    if t.is_some_and(|t| t != total) {
        return Err(anyhow::Error::new(Changed(format!("the file on the server is now {} bytes, not {total}", t.unwrap_or(0)))));
    }
    if let (Some(w), Some(e)) = (want_etag, etag) {
        if w != e {
            return Err(anyhow::Error::new(Changed("the file on the server changed since this download started".into())));
        }
    }
    if a != start || b < a || b > end {
        bail!("the server sent bytes {a}-{b} instead of {start}-{end}");
    }
    Ok(())
}

// Also recognises verification failures already saved before they had their own UI action.
const CHECKSUM_ERROR: &str = "the finished file's SHA-256 is ";

pub(super) fn checksum_failed(rec: &Record) -> bool {
    rec.status == super::Status::Failed && rec.error.as_deref().is_some_and(|e| e.starts_with(CHECKSUM_ERROR))
}

/// Checks a finished file against the SHA-256 the user gave, if any.
async fn verify(rec: &Record, part: &Path, cancel: &CancellationToken) -> Result<()> {
    let Some(want) = rec.sha256.clone() else { return Ok(()) };
    let part = part.to_path_buf();
    let cancel = cancel.clone();
    let got = tokio::task::spawn_blocking(move || -> Result<Option<String>> {
        use sha2::Digest;
        use std::io::Read;
        let mut f = std::fs::File::open(&part)?;
        let mut h = sha2::Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            if cancel.is_cancelled() { return Ok(None); }
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(Some(hex::encode(h.finalize())))
    })
    .await??;
    let Some(got) = got else { return Ok(()) };
    if !got.eq_ignore_ascii_case(want.trim()) {
        return Err(anyhow::Error::new(LinkRefused(format!(
            "{CHECKSUM_ERROR}{got}, not the one you gave. Start over to download it again"
        ))));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn worker(
    d: &Downloads,
    item: &Item,
    work: &Mutex<Work>,
    cancel: &CancellationToken,
    link: &Link,
    lane: &Lane,
    slot: usize,
    client: &fetch::Client,
    url: &str,
    part: &Path,
    total: u64,
    cs: u64,
) {
    let id = link.id();
    let part = part.to_path_buf();
    let mut file = match tokio::task::spawn_blocking(move || open_part(&part, false, false)).await {
        Ok(Ok(f)) => tokio::fs::File::from_std(f),
        _ => return,
    };
    let mut failures = 0u32;
    loop {
        if cancel.is_cancelled() {
            return;
        }
        let chunk = {
            let mut w = work.lock().unwrap();
            if w.stop.is_some() {
                return;
            }
            if slot >= lane.target.load(Ordering::Relaxed) {
                // this stream is switched off for now
                if w.queue.is_empty() && w.active.is_empty() {
                    return;
                }
                None
            } else if let Some(c) = w.queue.pop_front() {
                w.active.insert(c, (id.clone(), Instant::now(), false));
                Some(c)
            } else {
                // Endgame: help with the oldest chunk another network has been on for a while.
                let may_duplicate = !link.allowance().is_some_and(|a| a.metered())
                    && item.rec.read().unwrap().etag.is_some();
                let pick = w
                    .active
                    .iter()
                    .filter(|(_, (owner, since, dup))| may_duplicate && *owner != id && !dup && since.elapsed() > Duration::from_secs(4))
                    .min_by_key(|(_, (_, since, _))| *since)
                    .map(|(c, _)| *c);
                if let Some(c) = pick {
                    w.active.get_mut(&c).unwrap().2 = true;
                    Some(c)
                } else if w.active.is_empty() {
                    return; // all done
                } else {
                    None
                }
            }
        };
        let Some(c) = chunk else {
            // idle (switched off, or nothing left but other streams' chunks): stop if this network
            // has gone away, so the download can end and wait for it instead of hanging
            if !d.engine.usable().iter().any(|l| l.id() == id) {
                return;
            }
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_millis(300)) => {}
            }
            continue;
        };
        let start = c as u64 * cs;
        let end = start.saturating_add(cs).min(total) - 1;
        // stopping interrupts all of it: the wait for an answer, for data, and for the limits
        let got = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            r = fetch(d, item, work, lane, client, url, &mut file, c, start, end, total) => Some(r),
        };
        let Some(got) = got else {
            let _ = file.flush().await;
            return;
        };
        let failed = {
            let mut w = work.lock().unwrap();
            match &got {
                Ok(()) => {
                    w.active.remove(&c);
                    w.fails_in_row = 0;
                }
                Err(_) if w.received(item, c) => continue,
                Err(e) if e.downcast_ref::<LinkRefused>().is_some() => {
                    // the link itself is refused: no network will do better
                    w.stop = Some(anyhow::Error::new(LinkRefused(e.to_string())));
                    return;
                }
                Err(e) => {
                    // a network that went away isn't the server failing
                    if d.engine.usable().iter().any(|l| l.id() == id) {
                        w.fails_in_row += 1;
                    }
                    if w.fails_in_row >= GIVE_UP_AFTER && w.stop.is_none() && e.downcast_ref::<Changed>().is_some() {
                        // one odd mirror is survivable; this is every network, over and over
                        w.stop = Some(anyhow::Error::new(LinkRefused(format!("{e}. Start it over, or replace the link"))));
                    } else if w.fails_in_row >= GIVE_UP_AFTER && w.stop.is_none() {
                        w.stop = Some(anyhow!("{} (and {} more failures in a row)", redact(&format!("{e:#}")), GIVE_UP_AFTER - 1));
                    }
                    let done = w.received(item, c);
                    match w.active.get(&c).map(|a| a.0 == id) {
                        Some(true) if !done => {
                            w.active.remove(&c);
                            w.queue.push_front(c); // ours: back in line for any network
                        }
                        Some(false) if !done => {
                            if let Some(a) = w.active.get_mut(&c) {
                                a.2 = false; // our duplicate failed; the owner carries on
                            }
                        }
                        _ => {}
                    }
                }
            }
            got.is_err()
        };
        if !failed {
            failures = 0;
            continue;
        }
        if let Err(e) = got {
            tracing::debug!("{}: chunk {c} failed: {}", link.name(), redact(&format!("{e:#}")));
        }
        failures += 1;
        link.failures.fetch_add(1, Ordering::Relaxed);
        if !d.engine.usable().iter().any(|l| l.id() == id) {
            return; // this network is gone: the others carry on (or the download waits for one)
        }
        if failures >= 3 {
            // This network keeps failing: rest, and stop if it has gone away.
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
            if !d.engine.usable().iter().any(|l| l.id() == id) {
                return;
            }
            failures = 0;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch(
    d: &Downloads,
    item: &Item,
    work: &Mutex<Work>,
    lane: &Lane,
    client: &fetch::Client,
    url: &str,
    file: &mut tokio::fs::File,
    c: usize,
    start: u64,
    end: u64,
    total: u64,
) -> Result<()> {
    let (extra, etag) = {
        let r = item.rec.read().unwrap();
        (r.extra.clone(), r.etag.clone())
    };
    let mut req = client.get(url).browser(extra.as_deref()).header(http::header::RANGE, format!("bytes={start}-{end}"));
    if let Some(tag) = &etag {
        // the server sends the part only if it's still the same file, and the whole file otherwise
        req = req.header(http::header::IF_RANGE, tag.clone());
    }
    let resp = req.send().await?;
    if let Some(e) = refused(resp.status()) {
        return Err(e);
    }
    if matches!(resp.status(), http::StatusCode::TOO_MANY_REQUESTS | http::StatusCode::SERVICE_UNAVAILABLE) {
        lane.overloaded.store(true, Ordering::Relaxed);
    }
    if resp.status() == http::StatusCode::OK && etag.is_some() {
        return Err(anyhow::Error::new(Changed("the file on the server changed since this download started".into())));
    }
    if resp.status() != http::StatusCode::PARTIAL_CONTENT {
        bail!("server answered {} to a range request", resp.status());
    }
    let range = resp.headers().get(http::header::CONTENT_RANGE).and_then(|v| v.to_str().ok());
    // a compressing proxy may weaken the tag it passes on; its value still has to match
    let tag = resp.headers().get(http::header::ETAG).and_then(|v| v.to_str().ok()).map(|t| t.trim().trim_start_matches("W/"));
    check_part(range, tag, start, end, total, etag.as_deref())?;
    file.seek(SeekFrom::Start(start)).await?;
    // Each write to a tokio file is a hand-off to a disk thread: gather the network's small
    // pieces into bigger writes.
    let mut file = tokio::io::BufWriter::with_capacity(WRITE_BATCH, &mut *file);
    let mut counted = Counted { item, lane, link: resp.link_id.clone(), n: 0, kept: false };
    let mut body = resp.bytes_stream();
    let want = end - start + 1;
    while counted.n < want {
        let Some(b) = body.next().await else { break };
        let b = b?;
        let b = &b[..b.len().min((want - counted.n) as usize)];
        if work.lock().unwrap().received(item, c) {
            return Ok(()); // another network finished this chunk first: drop our copy
        }
        let t = Instant::now();
        file.write_all(b).await?;
        if t.elapsed() > Duration::from_secs(1) {
            lane.disk_slow.store(true, Ordering::Relaxed);
        }
        counted.add(b.len() as u64);
        item.http_limit.take(b.len()).await;
        // Slow mode: link downloads share its limit
        d.slow.take(b.len()).await;
    }
    if counted.n != want {
        bail!("chunk cut short ({} of {want} bytes)", counted.n);
    }
    file.flush().await?;
    counted.keep_chunk(work, c);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_joins_a_running_wifi_download_without_restarting_it() {
        let wifi = Arc::new("Wi-Fi");
        let mobile = Arc::new("Mobile");
        let both = [wifi.clone(), mobile.clone()];
        let (moved, joining) = lane_changes(std::slice::from_ref(&wifi), &both);
        assert!(!moved);
        assert_eq!(joining, vec![&mobile]);
        assert_eq!(lane_changes(&both, &both), (false, vec![]));
        assert_eq!(lane_changes(&both, std::slice::from_ref(&wifi)), (false, vec![]));
        assert_eq!(lane_changes(&both, &[]), (false, vec![]));
        assert_eq!(lane_changes(std::slice::from_ref(&wifi), std::slice::from_ref(&mobile)), (true, vec![]));
        let replacement = [wifi, Arc::new("Mobile")];
        let (moved, joining) = lane_changes(&both, &replacement);
        assert!(!moved && joining.len() == 1 && Arc::ptr_eq(joining[0], &replacement[1]));
    }

    #[test]
    fn only_the_first_finished_copy_keeps_its_network_credit() {
        let mut rec = new_record(Kind::Http, "https://example.invalid/file", "file".into(), Path::new("."));
        rec.chunks_done = vec![false];
        let item = Item::new(rec);
        let lane = Lane::new();
        let mut first = Counted { item: &item, lane: &lane, link: "first".into(), n: 0, kept: false };
        let mut second = Counted { item: &item, lane: &lane, link: "second".into(), n: 0, kept: false };
        first.add(8);
        second.add(8);
        let work = Mutex::new(Work::default());
        first.keep_chunk(&work, 0);
        second.keep_chunk(&work, 0);
        drop(second);
        assert_eq!(item.done.load(Ordering::Relaxed), 8);
        let credits = item.per_link.lock().unwrap();
        assert_eq!(credits.get("first"), Some(&8));
        assert_eq!(credits.get("second").copied().unwrap_or(0), 0);
    }

    #[tokio::test]
    async fn a_checkpoint_publishes_only_bits_flushed_before_its_successful_sync() {
        let mut rec = new_record(Kind::Http, "https://example.invalid/file", "file".into(), Path::new("."));
        rec.chunks_done = vec![false; 2];
        let item = Item::new(rec);
        let work = Mutex::new(Work::default());
        work.lock().unwrap().pending.insert(0, ("first".into(), 8));
        checkpoint(&work, &item, async {
            assert_eq!(item.rec.read().unwrap().chunks_done, [false, false]);
            work.lock().unwrap().pending.insert(1, ("second".into(), 8));
            Ok(())
        }).await.unwrap();
        assert_eq!(item.rec.read().unwrap().chunks_done, [true, false]);
        assert!(checkpoint(&work, &item, async { Err(std::io::Error::other("disk sync failed")) }).await.is_err());
        assert_eq!(item.rec.read().unwrap().chunks_done, [true, false]);
        assert!(work.lock().unwrap().received(&item, 1));
        checkpoint(&work, &item, async { Ok(()) }).await.unwrap();
        assert_eq!(item.rec.read().unwrap().chunks_done, [true, true]);
    }

    #[test]
    fn failed_disk_sync_discards_only_pending_progress() {
        let mut rec = new_record(Kind::Http, "https://example.invalid/file", "file".into(), Path::new("."));
        rec.total = Some(16);
        rec.chunk_size = 8;
        rec.chunks_done = vec![true, false];
        let item = Item::new(rec);
        let work = Mutex::new(Work::default());
        let lane = Lane::new();
        let mut chunk = Counted { item: &item, lane: &lane, link: "fixture".into(), n: 0, kept: false };
        chunk.add(8);
        chunk.keep_chunk(&work, 1);
        assert_eq!(item.done.load(Ordering::Relaxed), 16);

        forget_unsynced_chunks(&work, &item);
        assert_eq!(item.done.load(Ordering::Relaxed), 8);
        assert!(work.lock().unwrap().pending.is_empty());
        assert_eq!(item.rec.read().unwrap().chunks_done, [true, false]);
    }

    #[test]
    fn an_invalid_extended_filename_falls_back_to_the_basic_parameter() {
        assert_eq!(
            disposition_name(r#"attachment; FILENAME = "original; report.pdf"; filename*=UTF-8''caf%E9.pdf"#).as_deref(),
            Some("original; report.pdf"),
        );
        assert_eq!(
            disposition_name(r#"attachment; FILENAME*=UTF-8'en'caf%C3%A9.pdf; filename=backup.pdf"#).as_deref(),
            Some("café.pdf"),
        );
        assert_eq!(
            disposition_name(r#"attachment; filename*=ISO-8859-1''caf%E9.pdf"#).as_deref(),
            Some("café.pdf"),
        );
        for malformed in ["filename*=UNKNOWN''odd.pdf", "filename*=UTF-8''a%+b.pdf", "filename*=UTF-8''a%2"] {
            assert_eq!(
                disposition_name(&format!("attachment; {malformed}; filename=backup.pdf")).as_deref(),
                Some("backup.pdf"),
            );
        }
        assert_eq!(disposition_name(r#"inline; x-filename="ignored.pdf""#), None);
        assert!(disposition_name(r#"attachment; filename*=UTF-8''..%2Freports%2Fsecret.pdf"#)
            .is_some_and(|name| !name.contains('/')));
    }

    #[test]
    fn a_whole_file_must_match_the_probe() {
        use http::StatusCode;
        assert_eq!(whole_length(StatusCode::OK, None, Some(8)).unwrap(), Some(8));
        assert!(whole_length(StatusCode::OK, Some(3), Some(8)).is_err());
        assert!(whole_length(StatusCode::PARTIAL_CONTENT, Some(8), Some(8)).is_err());
        assert!(whole_length(StatusCode::FOUND, Some(8), Some(8)).is_err());
    }

    #[test]
    fn a_part_must_be_the_one_asked_for() {
        let ok = |r: Option<&str>, tag: Option<&str>| check_part(r, tag, 100, 199, 1000, Some("\"a\""));
        assert!(ok(Some("bytes 100-199/1000"), Some("\"a\"")).is_ok());
        assert!(ok(Some("Bytes 100-199/*"), None).is_ok(), "no total and no tag: nothing to contradict");
        assert!(ok(Some("bytes 0-99/1000"), None).is_err(), "another part");
        assert!(ok(Some("bytes 100-299/1000"), None).is_err(), "more than asked");
        assert!(ok(Some("bytes 100-/1000"), None).is_err());
        assert!(ok(None, None).is_err(), "a part it doesn't name");
        let changed = |e: anyhow::Error| e.downcast_ref::<Changed>().is_some();
        assert!(changed(ok(Some("bytes 100-199/2000"), None).unwrap_err()), "another size");
        assert!(changed(ok(Some("bytes 100-199/1000"), Some("\"b\"")).unwrap_err()), "another version");
    }

    fn run(l: &Lane, bytes: u64) -> usize {
        l.useful.fetch_add(bytes, Ordering::Relaxed);
        l.adjust(STREAMS_PER_NETWORK);
        l.target.load(Ordering::Relaxed)
    }

    #[test]
    fn streams_follow_what_helps() {
        let l = Lane::new();
        assert_eq!(l.target.load(Ordering::Relaxed), START_STREAMS);
        assert_eq!(run(&l, 10_000_000), 3, "grows while there's traffic");
        assert_eq!(run(&l, 14_000_000), 3, "it helped (+40%): kept");
        assert_eq!(run(&l, 14_000_000), 4, "grows again");
        assert_eq!(run(&l, 14_500_000), 3, "+3% isn't worth a stream: taken back");
        assert_eq!(run(&l, 14_000_000), 3, "and held there for a while");
        l.overloaded.store(true, Ordering::Relaxed);
        assert_eq!(run(&l, 14_000_000), 1, "busy server: halved");
        l.disk_slow.store(true, Ordering::Relaxed);
        assert_eq!(run(&l, 1_000), 1, "never below one");
        l.useful.fetch_add(1, Ordering::Relaxed);
        l.adjust(1);
        assert_eq!(l.target.load(Ordering::Relaxed), 1, "capped to one during a call");
    }
    #[test]
    fn rejects_invalid_and_oversized_range_probes() {
        let partial = http::StatusCode::PARTIAL_CONTENT;
        assert_eq!(probe_size(partial, Some("bytes 0-0/123"), Some(1)).unwrap(), (Some(123), true));
        assert!(probe_size(partial, Some("bytes 42-42/123"), Some(1)).is_err());
        assert!(probe_size(partial, Some("bytes 0-0/0"), Some(1)).is_err());
        assert!(chunk_flags(u64::MAX, MAX_CHUNK).is_err());
    }

    #[test]
    fn discarded_chunk_cannot_underflow_the_speed_sample() {
        let lane = Lane::new();
        let item = Item::new(new_record(Kind::Http, "https://example.invalid", "file".into(), Path::new(".")));
        {
            let mut chunk = Counted { item: &item, lane: &lane, link: "test".into(), n: 0, kept: false };
            chunk.add(1_000);
            lane.adjust(STREAMS_PER_NETWORK);
        }
        lane.adjust(STREAMS_PER_NETWORK);
        assert_eq!(lane.useful.load(Ordering::Relaxed), 0);
        assert_eq!(item.done.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn names() {
        assert_eq!(percent_decode("My%20File.zip"), "My File.zip");
        assert_eq!(percent_decode("100%"), "100%");
        assert!(!valid_name("COM\u{b9}"));
        assert_eq!(percent_decode("%\u{20ac}"), "%\u{20ac}");
        let dir = std::env::temp_dir();
        assert_eq!(available_name(&dir, "surely-not-there-1234.bin", |_| false), "surely-not-there-1234.bin");
    }

    #[test]
    fn opening_a_linked_partial_does_not_truncate_its_target() {
        let dir = std::env::temp_dir().join(format!("tt-linked-part-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let other = dir.join("other");
        let part = dir.join("file.ttpart");
        std::fs::write(&other, b"keep me").unwrap();
        if std::fs::hard_link(&other, &part).is_ok() {
            assert!(open_part(&part, true, true).is_err());
            assert_eq!(std::fs::read(other).unwrap(), b"keep me");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replacing_a_link_counts_only_bytes_the_partial_can_reuse() {
        let dir = std::env::temp_dir().join(format!("tt-replace-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let mut rec = new_record(Kind::Http, "https://example.invalid/file", "file".into(), &dir);
        rec.total = Some(12);
        rec.chunk_size = 5;
        rec.chunks_done = vec![true, false, true];
        let probe = rec.clone();
        let part = part_path(&dir.join(&rec.name));
        assert_eq!(replacement_space(&rec, &probe, true), 12);
        std::fs::write(&part, [0; 12]).unwrap();
        assert_eq!(replacement_space(&rec, &probe, true), 5);
        assert_eq!(replacement_space(&rec, &probe, false), 12);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_wrong_checksum_requires_an_explicit_restart() {
        let dir = std::env::temp_dir().join(format!("tt-checksum-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let mut rec = new_record(Kind::Http, "https://example.invalid/file", "file".into(), &dir);
        rec.sha256 = Some("0".repeat(64));
        let part = part_path(&dir.join(&rec.name));
        std::fs::write(&part, b"wrong bytes").unwrap();
        rec.error = Some(verify(&rec, &part, &CancellationToken::new()).await.unwrap_err().to_string());
        rec.status = super::super::Status::Failed;
        assert!(checksum_failed(&rec));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
