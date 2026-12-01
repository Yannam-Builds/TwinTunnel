//! HTTP(S) downloads split across networks: the file is cut into chunks, each network runs a few
//! streams that take the next chunk as they finish, so a faster network does more of the file.
//! Near the end an idle stream may re-fetch a slow network's chunk; the first copy wins.

use super::{extra::apply, new_record, Downloads, Extra, Item, Kind, Record};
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

const STREAMS_PER_NETWORK: usize = 4;
const MIN_CHUNK: u64 = 1 << 20;
const MAX_CHUNK: u64 = 8 << 20;

pub(super) fn part_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".ttpart");
    PathBuf::from(p)
}

/// A client whose every connection goes through one network (the proxy pins it by username).
/// socks5h: names are resolved inside that network's tunnel, not by the local DNS server.
fn client_for(d: &Downloads, link: &Link, extra: Option<&Extra>) -> Result<reqwest::Client> {
    let listen = d.engine.settings().listen;
    let proxy = reqwest::Proxy::all(format!("socks5h://link-{}:x@{}", link.id(), listen))?;
    Ok(reqwest::Client::builder()
        .proxy(proxy)
        .user_agent(extra.and_then(|x| x.user_agent.as_deref()).unwrap_or("Mozilla/5.0 (Windows NT 10.0; Win64; x64) TwinTunnel/1.0"))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .build()?)
}

fn chosen_links(d: &Downloads, networks: &[String]) -> Vec<Arc<Link>> {
    d.engine.usable().into_iter().filter(|l| networks.is_empty() || networks.contains(&l.id())).collect()
}

fn file_name(resp: &reqwest::Response) -> String {
    let from_header = resp
        .headers()
        .get(reqwest::header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            if let Some(i) = v.find("filename*=") {
                let s = v[i + 10..].split(';').next()?.trim();
                let s = s.split("''").nth(1).unwrap_or(s);
                return Some(percent_decode(s));
            }
            let i = v.find("filename=")?;
            Some(v[i + 9..].split(';').next()?.trim().trim_matches('"').to_string())
        });
    let from_url = resp
        .url()
        .path_segments()
        .and_then(|mut s| s.next_back().map(percent_decode))
        .filter(|s| !s.is_empty());
    let name = from_header.or(from_url).unwrap_or_else(|| "download".into());
    // Never let a server pick a path: keep only a plain file name.
    let clean: String = name
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { '_' } else { c })
        .collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    if clean.is_empty() { "download".into() } else { clean }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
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
fn free_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() && !part_path(&dir.join(name)).exists() {
        return name.to_string();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|n| !dir.join(n).exists() && !part_path(&dir.join(n)).exists())
        .unwrap()
}

/// Asks the server for the size and whether it serves ranges, through a chosen network.
pub(super) async fn prepare(d: &Downloads, url: &str, networks: &[String], dir: &Path, extra: Option<&Extra>) -> Result<Record> {
    let links = chosen_links(d, networks);
    let link = links.first().ok_or_else(|| anyhow!("No network is up. Add or turn on a network first"))?;
    let resp = apply(client_for(d, link, extra)?.get(url), url, extra)
        .header(reqwest::header::RANGE, "bytes=0-0")
        .send()
        .await
        .with_context(|| format!("could not reach the server through {}", link.name()))?;
    let status = resp.status();
    if !status.is_success() {
        bail!("the server answered {status}");
    }
    let (total, ranges) = if status == reqwest::StatusCode::PARTIAL_CONTENT {
        let total = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit('/').next())
            .and_then(|v| v.parse::<u64>().ok());
        (total, total.is_some())
    } else {
        (resp.content_length(), false)
    };
    let name = free_name(dir, &file_name(&resp));
    let mut rec = new_record(Kind::Http, url, name, dir);
    rec.url = Some(resp.url().to_string());
    rec.total = total;
    rec.ranges = ranges;
    if let (true, Some(t)) = (ranges, total) {
        // about 16 chunks per network at least, within 1-8 MiB
        rec.chunk_size = (t / (16 * links.len().max(1) as u64)).clamp(MIN_CHUNK, MAX_CHUNK);
        rec.chunks_done = vec![false; t.div_ceil(rec.chunk_size) as usize];
    }
    Ok(rec)
}

struct Work {
    queue: VecDeque<usize>,
    /// chunk -> (network id, started, re-fetched by a second network)
    active: HashMap<usize, (String, Instant, bool)>,
}

pub(super) async fn run(d: &Arc<Downloads>, item: &Arc<Item>, cancel: CancellationToken) -> Result<()> {
    let rec = item.rec.read().unwrap().clone();
    let url = rec.url.clone().unwrap_or(rec.source.clone());
    let path = PathBuf::from(&rec.dir).join(&rec.name);
    let part = part_path(&path);
    let extra = rec.extra.clone();
    let links = chosen_links(d, &rec.networks);
    if links.is_empty() {
        bail!("none of this download's networks is up");
    }

    if !rec.ranges || rec.total.is_none() {
        // The server can't split the file: one stream, over the first network.
        item.done.store(0, Ordering::Relaxed);
        item.per_link.lock().unwrap().clear();
        let link = &links[0];
        let resp = apply(client_for(d, link, extra.as_deref())?.get(&url), &url, extra.as_deref()).send().await?.error_for_status()?;
        let mut f = tokio::fs::File::create(&part).await?;
        let mut body = resp.bytes_stream();
        let id = link.id();
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                next = body.next() => match next {
                    Some(chunk) => {
                        let chunk = chunk.context("the connection dropped")?;
                        f.write_all(&chunk).await?;
                        item.credit(&id, chunk.len() as u64);
                    }
                    None => break,
                }
            }
        }
        f.flush().await?;
        drop(f);
        std::fs::rename(&part, &path)?;
        let n = item.done.load(Ordering::Relaxed);
        item.rec.write().unwrap().total = Some(n);
        return Ok(());
    }

    let total = rec.total.unwrap();
    let cs = rec.chunk_size;
    {
        let f = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(&part)?;
        if f.metadata()?.len() != total {
            f.set_len(total)?;
        }
    }
    let work = Arc::new(Mutex::new(Work {
        queue: rec.chunks_done.iter().enumerate().filter(|(_, d)| !**d).map(|(i, _)| i).collect(),
        active: HashMap::new(),
    }));
    let mut tasks = vec![];
    for link in &links {
        let client = client_for(d, link, extra.as_deref())?;
        for _ in 0..STREAMS_PER_NETWORK {
            let (d, item, work, cancel, link, client, url, part) =
                (d.clone(), item.clone(), work.clone(), cancel.clone(), link.clone(), client.clone(), url.clone(), part.clone());
            tasks.push(tokio::spawn(async move { worker(&d, &item, &work, &cancel, &link, &client, &url, &part, total, cs).await }));
        }
    }
    for t in tasks {
        let _ = t.await;
    }
    if cancel.is_cancelled() {
        return Ok(());
    }
    if item.rec.read().unwrap().chunks_done.iter().all(|d| *d) {
        std::fs::rename(&part, &path).context("could not move the finished file into place")?;
        item.done.store(total, Ordering::Relaxed);
        Ok(())
    } else {
        bail!("every network stopped working before the file was complete. Resume to try again")
    }
}

#[allow(clippy::too_many_arguments)]
async fn worker(
    d: &Downloads,
    item: &Item,
    work: &Mutex<Work>,
    cancel: &CancellationToken,
    link: &Link,
    client: &reqwest::Client,
    url: &str,
    part: &Path,
    total: u64,
    cs: u64,
) {
    let id = link.id();
    let mut file = match tokio::fs::OpenOptions::new().write(true).open(part).await {
        Ok(f) => f,
        Err(_) => return,
    };
    let mut failures = 0u32;
    loop {
        if cancel.is_cancelled() {
            return;
        }
        let chunk = {
            let mut w = work.lock().unwrap();
            if let Some(c) = w.queue.pop_front() {
                w.active.insert(c, (id.clone(), Instant::now(), false));
                Some(c)
            } else {
                // Endgame: help with the oldest chunk another network has been on for a while.
                let pick = w
                    .active
                    .iter()
                    .filter(|(_, (owner, since, dup))| *owner != id && !dup && since.elapsed() > Duration::from_secs(4))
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
            tokio::time::sleep(Duration::from_millis(300)).await;
            continue;
        };
        let start = c as u64 * cs;
        let end = (start + cs).min(total) - 1;
        let got = fetch(item, cancel, link, client, url, &mut file, c, start, end).await;
        if got.is_err() && cancel.is_cancelled() {
            return;
        }
        let failed = {
            let mut w = work.lock().unwrap();
            match &got {
                Ok(()) => {
                    w.active.remove(&c);
                    item.rec.write().unwrap().chunks_done[c] = true;
                }
                Err(_) => {
                    let done = item.rec.read().unwrap().chunks_done[c];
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
            tracing::debug!("{}: chunk {c} failed: {e:#}", link.name());
        }
        failures += 1;
        link.failures.fetch_add(1, Ordering::Relaxed);
        if failures >= 3 {
            // This network keeps failing: rest, and stop if it has gone away.
            tokio::time::sleep(Duration::from_secs(5)).await;
            if !d.engine.usable().iter().any(|l| l.id() == id) {
                return;
            }
            failures = 0;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch(
    item: &Item,
    cancel: &CancellationToken,
    link: &Link,
    client: &reqwest::Client,
    url: &str,
    file: &mut tokio::fs::File,
    c: usize,
    start: u64,
    end: u64,
) -> Result<()> {
    let extra = item.rec.read().unwrap().extra.clone();
    let resp = apply(client.get(url), url, extra.as_deref())
        .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
        .send()
        .await?;
    if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        bail!("server answered {} to a range request", resp.status());
    }
    file.seek(SeekFrom::Start(start)).await?;
    let id = link.id();
    let mut body = resp.bytes_stream();
    let mut written = 0u64;
    let want = end - start + 1;
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => bail!("cancelled"),
            n = body.next() => n,
        };
        match next {
            Some(b) => {
                let b = b?;
                let b = &b[..b.len().min((want - written) as usize)];
                if item.rec.read().unwrap().chunks_done[c] {
                    // Another network finished this chunk first: drop our copy.
                    item.done.fetch_sub(written.min(item.done.load(Ordering::Relaxed)), Ordering::Relaxed);
                    return Ok(());
                }
                file.write_all(b).await?;
                written += b.len() as u64;
                item.credit(&id, b.len() as u64);
                if written >= want {
                    break;
                }
            }
            None => break,
        }
    }
    if written != want {
        item.done.fetch_sub(written.min(item.done.load(Ordering::Relaxed)), Ordering::Relaxed);
        bail!("chunk cut short ({written} of {want} bytes)");
    }
    file.flush().await?;
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(percent_decode("My%20File.zip"), "My File.zip");
        assert_eq!(percent_decode("100%"), "100%");
        let dir = std::env::temp_dir();
        assert_eq!(free_name(&dir, "surely-not-there-1234.bin"), "surely-not-there-1234.bin");
    }
}
