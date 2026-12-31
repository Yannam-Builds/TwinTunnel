//! Settings backups: one .ttbackup file (a zip) with the settings, each network's VPN config,
//! and optionally the download list, to restore on this PC or another.
//!
//! The VPN configs hold private keys, so a backup is as private as the configs themselves.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::{Read, Seek, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Serialize, Deserialize)]
pub struct Manifest {
    pub app: String,
    pub format: u32,
    pub version: String,
    pub exported: i64,
    pub networks: usize,
    pub downloads: usize,
    #[serde(default, rename = "includesDownloads")]
    pub includes_downloads: bool,
}

/// Writes a backup of `dir` (the app's data folder) to `out`.
pub fn export(dir: &Path, out: &Path, include_downloads: bool) -> Result<Manifest> {
    write_backup(dir, out, include_downloads, None)
}

fn read_tunnel(dir: &Path, name: &str) -> Result<Vec<u8>> {
    let b = crate::disk::read_limited(&dir.join(name), limit_for(name).unwrap() as usize)
        .context("A network's VPN config is missing or unreadable")?;
    check_tunnel(&b)?;
    Ok(b)
}

/// Count affected networks, including networks sharing the same missing config.
pub(crate) fn recovery_omissions(dir: &Path, settings: &crate::engine::Settings) -> Result<usize> {
    let mut omissions = 0;
    for conf in settings.links.iter().filter_map(|l| l.vpn.as_deref()) {
        if read_tunnel(dir, &tunnel_entry(conf)?).is_err() { omissions += 1; }
    }
    Ok(omissions)
}

fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.write(true).create_new(true).open(path)
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(path)
}

/// Only recovery copies may omit networks, and only after explicit confirmation.
fn write_backup(dir: &Path, out: &Path, include_downloads: bool, confirmed: Option<usize>) -> Result<Manifest> {
    let bytes = crate::disk::read_limited(&crate::store::current(&dir.join("settings.json")), limit_for("settings.json").unwrap() as usize)
        .context("Couldn't read the saved settings")?;
    let mut settings: crate::engine::Settings = serde_json::from_slice(&bytes).context("the saved settings are damaged")?;
    let mut files: Vec<(String, Vec<u8>)> = vec![("settings.json".into(), bytes)];
    let mut added = HashSet::new();
    let mut lost = vec![];
    for conf in settings.links.iter().filter_map(|l| l.vpn.as_deref()) {
        let name = tunnel_entry(conf)?;
        if added.insert(name.clone()) {
            anyhow::ensure!(added.len() + 2 <= MAX_FILES, "The backup has too many files");
            match read_tunnel(dir, &name) {
                Ok(b) => files.push((name, b)),
                Err(e) if confirmed.is_none() => return Err(e),
                Err(_) => lost.push(conf.to_string()),
            }
        }
    }
    let original_count = settings.links.len();
    if !lost.is_empty() {
        // networks that can't work any more are left out, so what's saved can be restored
        settings.links.retain(|l| l.vpn.as_ref().is_none_or(|v| !lost.contains(v)));
        files[0].1 = serde_json::to_vec_pretty(&settings)?;
    }
    if let Some(count) = confirmed {
        anyhow::ensure!(original_count - settings.links.len() == count,
            "The number of unavailable networks changed. Review the backup again before restoring");
    }
    let mut downloads = 0;
    if include_downloads {
        let bytes = crate::disk::read_limited(&crate::store::current(&dir.join("downloads.json")), limit_for("downloads.json").unwrap() as usize)
            .context("Couldn't read the download list")?;
        let list: Vec<crate::download::Record> = serde_json::from_slice(&bytes).context("The download list is damaged")?;
        downloads = list.len();
        let mut total: u64 = files.iter().map(|(_, b)| b.len() as u64).sum::<u64>() + bytes.len() as u64;
        for d in &list {
            if d.kind == crate::download::Kind::Torrent {
                let p = Path::new(&d.source);
                if p.parent() == Some(dir.join("torrents").as_path()) {
                    let name = p.file_name().and_then(|n| n.to_str()).context("a saved torrent has a bad file name")?;
                    let entry = format!("torrents/{name}");
                    if limit_for(&entry).is_none() {
                        bail!("a saved torrent has a bad file name");
                    }
                    if added.insert(entry.clone()) {
                        let limit = limit_for(&entry).unwrap() as usize;
                        anyhow::ensure!(!std::fs::metadata(p).is_ok_and(|m| m.len() > limit as u64), "A saved torrent file is too big to include");
                        let b = crate::disk::read_limited(p, limit).context("A saved torrent file is missing or unreadable")?;
                        total += b.len() as u64;
                        anyhow::ensure!(total <= MAX_TOTAL && files.len() + 3 <= MAX_FILES, "The backup is too large");
                        files.push((entry, b));
                    }
                }
            }
        }
        files.push(("downloads.json".into(), bytes));
    }
    let m = Manifest {
        app: "TwinTunnel".into(),
        format: 1,
        version: env!("CARGO_PKG_VERSION").into(),
        exported: chrono::Utc::now().timestamp_millis(),
        networks: settings.links.len(),
        downloads,
        includes_downloads: include_downloads,
    };
    anyhow::ensure!(files.len() < MAX_FILES
        && files.iter().all(|(name, b)| limit_for(name).is_some_and(|max| b.len() as u64 <= max))
        && files.iter().map(|(_, b)| b.len() as u64).sum::<u64>() <= MAX_TOTAL, "The backup is too large");
    let tmp = out.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
    let file = private_file(&tmp)
        .with_context(|| format!("Couldn't write {}", out.display()))?;
    let result = (|| -> Result<()> {
        let mut z = zip::ZipWriter::new(file);
        let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("manifest.json", opt)?;
        z.write_all(&serde_json::to_vec_pretty(&m)?)?;
        for (name, bytes) in &files {
            z.start_file(name.as_str(), opt)?;
            z.write_all(bytes)?;
        }
        z.finish()?.sync_all()?;
        crate::store::rename_replace(&tmp, out, 4)?;
        if confirmed.is_some() {
            verify_recovery(out, &m, &files).context("Couldn't verify the recovery copy. Nothing was restored")?;
        }
        Ok(())
    })();
    if result.is_err() { let _ = std::fs::remove_file(&tmp); }
    result?;
    Ok(m)
}

/// Reopen the final file and compare every entry to the saved bytes in bounded chunks.
fn verify_recovery(path: &Path, manifest: &Manifest, files: &[(String, Vec<u8>)]) -> Result<()> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    anyhow::ensure!(z.len() == files.len() + 1, "The recovery archive is incomplete");
    let mut buf = [0; 16 * 1024];
    let mut compare = |name: &str, expected: &[u8]| -> Result<()> {
        let mut entry = z.by_name(name)?;
        for chunk in expected.chunks(buf.len()) {
            entry.read_exact(&mut buf[..chunk.len()])?;
            anyhow::ensure!(&buf[..chunk.len()] == chunk, "The recovery copy differs from the original");
        }
        anyhow::ensure!(entry.read(&mut buf)? == 0, "The recovery copy contains unexpected data");
        Ok(())
    };
    compare("manifest.json", &serde_json::to_vec_pretty(manifest)?)?;
    for (name, bytes) in files { compare(name, bytes)?; }
    Ok(())
}

/// What's in a backup, without changing anything.
pub fn inspect(file: &Path) -> Result<Manifest> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(file)?).context("this isn't a TwinTunnel backup")?;
    let mut s = String::new();
    z.by_name("manifest.json").map_err(|_| anyhow!("this isn't a TwinTunnel backup"))?.take(64 << 10).read_to_string(&mut s)?;
    let mut m: Manifest = serde_json::from_str(&s).context("this isn't a TwinTunnel backup")?;
    if m.app != "TwinTunnel" {
        bail!("this isn't a TwinTunnel backup");
    }
    if m.format > 1 {
        bail!("this backup is from a newer TwinTunnel ({}); update this one first", m.version);
    }
    // Older backups have no flag; the entry itself says whether there is a list to replace.
    let has_list = z.by_name("downloads.json").is_ok();
    if (m.includes_downloads || m.downloads > 0) && !has_list {
        bail!("this backup is missing its download list");
    }
    m.includes_downloads = has_list;
    Ok(m)
}

/// The most a backup may unpack to, per file and in all: far above any real one, low enough that a
/// damaged or hostile file can't fill the memory.
const MAX_FILES: usize = 20_000;
const MAX_TOTAL: u64 = 1 << 30;

fn limit_for(name: &str) -> Option<u64> {
    let one = |dir: &str, ext: &str| name.strip_prefix(dir).is_some_and(|f| f.ends_with(ext) && plain(f));
    match name {
        "settings.json" => Some(4 << 20),
        "downloads.json" => Some(128 << 20),
        _ if one("tunnels/", ".conf") => Some(64 << 10),
        _ if one("torrents/", ".torrent") => Some(64 << 20),
        _ => None,
    }
}

/// A file name with no way out of its folder.
fn plain(f: &str) -> bool {
    crate::download::valid_download_name(f)
}

fn tunnel_entry(conf: &str) -> Result<String> {
    let name = format!("tunnels/{conf}");
    if limit_for(&name).is_none() {
        bail!("a network has an invalid VPN config file name");
    }
    Ok(name)
}

fn check_tunnel(bytes: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(bytes).ok().context("a VPN config is damaged")?;
    let config = crate::wgconf::WgConf::parse(text).map_err(|_| anyhow!("a VPN config is damaged"))?;
    anyhow::ensure!(!config.endpoint.parse::<std::net::SocketAddr>().is_ok_and(|a| a.is_ipv6()), "WireGuard needs an IPv4 server address");
    Ok(())
}

/// The restore folder: staged under one name, then renamed to the other in one step. From that
/// moment the restore is decided, and a crash part way is finished at the next start.
const STAGING: &str = "restore-staging";
const READY: &str = "restore-ready";

pub(crate) fn pending(dir: &Path) -> bool {
    dir.join(READY).exists()
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Replaces the data folder's settings with the backup's: all of it or none of it. The current ones
/// are first saved as a backup in `<dir>/backups`, whose path is returned. The app must restart
/// afterwards.
pub fn import(dir: &Path, file: &Path) -> Result<PathBuf> {
    import_confirmed(dir, file, 0)
}

pub(crate) fn import_confirmed(dir: &Path, file: &Path, omissions: usize) -> Result<PathBuf> {
    inspect(file)?;
    let made = std::fs::metadata(file)?.modified().ok();
    let files = read_checked(dir, std::fs::File::open(file)?, made)?;
    let saved = dir.join("backups").join(format!("before-import-{}-{}.ttbackup",
        chrono::Local::now().format("%Y-%m-%d-%H%M%S"), uuid::Uuid::new_v4()));
    private_dir(saved.parent().unwrap())?;
    write_backup(dir, &saved, true, Some(omissions))
        .context("Couldn't save and verify the current settings and download list. Nothing was restored")?;
    // What's there now, to put back if a file can't be replaced.
    let before = files.iter().map(|(rel, _)| {
        let p = dir.join(rel);
        let b = read_optional(&crate::store::current(&p))?;
        Ok((p, b))
    }).collect::<Result<Vec<_>>>()?;
    let staging = dir.join(STAGING);
    let ready = dir.join(READY);
    let stage = || -> Result<()> {
        if staging.try_exists()? { std::fs::remove_dir_all(&staging)?; }
        for (rel, b) in &files {
            let to = staging.join(rel);
            private_dir(to.parent().unwrap())?;
            let mut f = private_file(&to)?;
            f.write_all(b)?;
            f.sync_all()?;
        }
        std::fs::rename(&staging, &ready)?;
        Ok(())
    };
    if let Err(e) = stage() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e.context("couldn't unpack the backup, so nothing was changed"));
    }
    if let Err(e) = apply(dir) {
        // the staged files go last: if putting things back fails too (or the app dies here), the
        // next start still has all it needs to finish the restore
        for (p, b) in before {
            match b {
                Some(b) => crate::store::replace(&p, &b),
                None if p.exists() => std::fs::remove_file(&p).map_err(Into::into),
                None => Ok(()),
            }
            .context("the backup is only partly restored. Restart TwinTunnel to finish it")?;
        }
        clear_ready(dir).context("Restart TwinTunnel to finish restoring the backup")?;
        return Err(e.context("couldn't restore the backup; the current settings were put back"));
    }
    Ok(saved)
}

/// Finishes a restore that was cut short. Called before anything reads the settings.
pub fn finish_import(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir.join(STAGING));
    if dir.join(READY).exists() {
        match apply(dir) {
            Ok(()) => tracing::info!("finished restoring a backup"),
            Err(e) => tracing::error!("a backup is only partly restored; trying again at the next start: {e:#}"),
        }
    }
}

/// Copies the staged files into place, settings last, then drops the folder. Safe to repeat.
fn apply(dir: &Path) -> Result<()> {
    let ready = dir.join(READY);
    // checked when it was unpacked
    let downloads = read_optional(&ready.join("downloads.json"))?;
    for sub in ["tunnels", "torrents"] {
        let list = match std::fs::read_dir(ready.join(sub)) {
            Ok(list) => list,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        std::fs::create_dir_all(dir.join(sub))?;
        for f in list {
            let f = f?;
            crate::store::replace(&dir.join(sub).join(f.file_name()), &std::fs::read(f.path())?)?;
        }
    }
    if let Some(b) = downloads {
        crate::store::write_atomic(&dir.join("downloads.json"), &b)?;
    }
    crate::store::write_atomic(&dir.join("settings.json"), &std::fs::read(ready.join("settings.json"))?)?;
    clear_ready(dir)
}

fn clear_ready(dir: &Path) -> Result<()> {
    let staging = dir.join(STAGING);
    std::fs::rename(dir.join(READY), &staging)?;
    // A crash from here on only leaves disposable staging files.
    let _ = std::fs::remove_dir_all(staging);
    Ok(())
}

/// Every file of the backup, read within the limits and checked, before anything is touched.
/// `made`: when the backup was written, if known.
fn read_checked(dir: &Path, file: impl Read + Seek, made: Option<std::time::SystemTime>) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut z = zip::ZipArchive::new(file)?;
    if z.len() > MAX_FILES {
        bail!("this backup holds too many files to be one of TwinTunnel's");
    }
    let mut files: Vec<(PathBuf, Vec<u8>)> = vec![];
    let mut total = 0u64;
    let mut required_tunnels = None;
    let mut default_download_dir = None;
    let mut seen = HashSet::new();
    #[cfg(windows)]
    let mut windows_names = HashSet::new();
    for i in 0..z.len() {
        let e = z.by_index(i)?;
        let name = e.name()?.into_owned();
        let Some(max) = limit_for(&name) else { continue };
        #[cfg(windows)]
        if !windows_names.insert(name.to_lowercase()) { bail!("this backup contains the same file twice"); }
        if !seen.insert(name.clone()) {
            bail!("this backup contains the same file twice");
        }
        let mut b = vec![];
        e.take(max + 1).read_to_end(&mut b).with_context(|| format!("{name} in this backup is damaged"))?;
        total += b.len() as u64;
        if b.len() as u64 > max || total > MAX_TOTAL {
            bail!("{name} in this backup is too big to be TwinTunnel's");
        }
        match name.as_str() {
            "settings.json" => {
                let s: crate::engine::Settings = serde_json::from_slice(&b).context("the settings in this backup are damaged")?;
                anyhow::ensure!(s.profiles.iter().all(|p| p.route != crate::routing::Route::Same), "A proxy profile in this backup uses Same exit");
                default_download_dir = s.download_dir;
                required_tunnels = Some(s.links.iter().filter_map(|l| l.vpn.as_deref()).map(tunnel_entry).collect::<Result<Vec<_>>>()?);
            }
            _ if name.starts_with("tunnels/") => {
                check_tunnel(&b)?;
            }
            _ => {}
        }
        files.push((PathBuf::from(name), b));
    }
    let required = required_tunnels.context("this backup has no settings in it")?;
    if required.iter().any(|name| !seen.contains(name)) {
        bail!("this backup is missing a network's VPN config");
    }
    if let Some(index) = files.iter().position(|(path, _)| path == Path::new("downloads.json")) {
        let configured = default_download_dir.as_deref().map(Path::new);
        let default = configured.and_then(|path| download_folder(path, dir).ok());
        let default = match default {
            Some(default) => default,
            None => {
                let fallback = crate::download::default_folder(dir, None);
                let fallback = download_folder(&fallback, dir).unwrap_or(std::path::absolute(dir.join("downloads"))?);
                if configured.is_some() {
                    let (_, settings) = files.iter_mut().find(|(p, _)| p == Path::new("settings.json")).unwrap();
                    let mut value: serde_json::Value = serde_json::from_slice(settings)?;
                    value["download_dir"] = fallback.to_string_lossy().into();
                    *settings = serde_json::to_vec_pretty(&value)?;
                }
                fallback
            }
        };
        let repointed = repoint_torrents(&files[index].1, dir, &seen)?;
        files[index].1 = check_downloads(&repointed, dir, &default, made)?;
    }
    Ok(files)
}

fn check_downloads(bytes: &[u8], dir: &Path, default: &Path, made: Option<std::time::SystemTime>) -> Result<Vec<u8>> {
    use crate::download::{Kind, Record, Status};

    let entries: Vec<serde_json::Value> = serde_json::from_slice(bytes).context("The download list in this backup is damaged")?;
    // what this PC's own list says about the same files
    let here: Vec<Record> = crate::store::read_json(&dir.join("downloads.json")).unwrap_or_default();
    let mut list = Vec::new();
    let mut ids = HashSet::new();
    let mut http_paths = HashSet::new();
    let mut torrent_hashes = HashSet::new();
    let mut torrent_folders = HashSet::new();
    for entry in entries {
        let Ok(mut d) = serde_json::from_value::<Record>(entry) else { continue };
        if d.kind == Kind::Torrent && !plain(&d.name) { d.name = "torrent".into(); }
        if !plain(&d.name) || ids.contains(&d.id) { continue; }
        let current = download_folder(Path::new(&d.dir), dir).ok().filter(|p| p.is_dir());
        if let Some(folder) = &current {
            if let Some(to) = &d.torrent_destination
                && !download_folder(to, dir).is_ok_and(|to| inside(&to, folder))
            {
                continue;
            }
        } else {
            d.dir = default.to_string_lossy().into();
            // a folder of its own, so it can't write over a file that has its name
            d.torrent_destination = (d.kind == Kind::Torrent).then(|| {
                let name = crate::download::available_name(default, &d.name, |name| torrent_folders.contains(&name.to_lowercase()));
                torrent_folders.insert(name.to_lowercase());
                let folder = default.join(name);
                // taken now, so a torrent added before this one is resumed gets another
                let _ = std::fs::create_dir_all(&folder);
                folder
            });
            d.status = Status::Paused;
            d.chunks_done.fill(false);
            d.contribution.clear();
            d.http_finished = false;
            d.http_publication = None;
            d.error = Some("The original folder is unavailable. Check the new folder before resuming".into());
        }
        if d.kind == Kind::Torrent {
            if let Some(hash) = &d.info_hash && !torrent_hashes.insert(hash.to_ascii_lowercase()) { continue; }
        } else {
            if d.http_publication.as_ref().is_some_and(|pending| !plain(&pending.name)) { continue; }
            let folder = current.as_deref().unwrap_or(default);
            let key = |name: &str| {
                let path = folder.join(name);
                if cfg!(windows) { PathBuf::from(path.to_string_lossy().to_lowercase()) } else { path }
            };
            if current.is_none() {
                d.name = crate::download::available_name(default, &d.name, |name| {
                    http_paths.contains(&key(name)) || http_paths.contains(&key(&format!("{name}.ttpart")))
                });
            }
            // Is the partial file still the one this backup knew? Not if the download has a new link
            // or started over since, another download uses that name now, or it was made later.
            let part = folder.join(format!("{}.ttpart", d.name));
            let same_place = |r: &Record| r.name.eq_ignore_ascii_case(&d.name) && r.dir.eq_ignore_ascii_case(&d.dir);
            match here.iter().find(|r| r.id == d.id) {
                Some(r) if same_place(r) && r.etag == d.etag && r.total == d.total && r.chunks_done.len() == d.chunks_done.len() => {
                    for (done, now) in d.chunks_done.iter_mut().zip(&r.chunks_done) { *done &= *now || r.status == Status::Done; }
                }
                Some(_) => d.chunks_done.fill(false),
                None => {
                    let later = matches!((made, std::fs::metadata(&part).and_then(|m| m.created())), (Some(made), Ok(created)) if created > made);
                    if later || here.iter().any(same_place) { d.chunks_done.fill(false); }
                }
            }
            d.recover_http_publication();
            if d.status == Status::Done && !folder.join(&d.name).is_file() {
                d.status = Status::Paused;
                d.error = Some("The finished download file is missing. Check the download folder".into());
            }
            let mut paths: Vec<_> = [d.name.clone(), format!("{}.ttpart", d.name)].into_iter()
                .chain(d.http_publication.iter().map(|p| p.name.clone()))
                .map(|name| key(&name)).collect();
            paths.sort_unstable();
            paths.dedup();
            if paths.iter().any(|key| http_paths.contains(key)) { continue; }
            http_paths.extend(paths);
        }
        ids.insert(d.id.clone());
        d.moving_to = None;
        d.ignore_schedule = false;
        d.wait = None;
        if matches!(d.status, Status::Running | Status::Queued | Status::Seeding) {
            d.status = Status::Paused;
        }
        list.push(d);
    }
    Ok(serde_json::to_vec_pretty(&list)?)
}

fn inside(path: &Path, root: &Path) -> bool {
    if cfg!(windows) {
        path.components().zip(root.components()).all(|(p, r)| {
            p.as_os_str().to_string_lossy().to_lowercase() == r.as_os_str().to_string_lossy().to_lowercase()
        }) && path.components().count() >= root.components().count()
    } else {
        path.starts_with(root)
    }
}

/// Resolves aliases even when the last few directories have not been made yet.
fn resolve_folder(path: &Path) -> Result<PathBuf> {
    let mut parent = path;
    loop {
        match std::fs::symlink_metadata(parent) {
            Ok(_) => return Ok(std::fs::canonicalize(parent)?.join(path.strip_prefix(parent)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Some(next) = parent.parent() else { return Ok(path.to_path_buf()) };
                parent = next;
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn download_folder(path: &Path, data: &Path) -> Result<PathBuf> {
    anyhow::ensure!(path.is_absolute() && !path.components().any(|part| matches!(part, Component::ParentDir)), "A download in the backup needs an absolute folder");
    #[cfg(windows)]
    {
        use std::path::Prefix;
        anyhow::ensure!(matches!(path.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _)))
            && path.components().all(|c| match c {
                Component::Normal(name) => crate::download::valid_download_name(name.to_string_lossy().trim_start()),
                _ => true,
            }), "A download in the backup has an invalid folder");
    }
    let resolved = resolve_folder(path)?;
    anyhow::ensure!(!inside(&resolved, &resolve_folder(data)?) && !inside(path, data), "A download in the backup uses the app's data folder");
    #[cfg(windows)]
    {
        for folder in [path, resolved.as_path()] {
            let protected = folder.components().find_map(|c| match c {
                Component::Normal(name) => Some(name.to_string_lossy().to_ascii_lowercase()),
                _ => None,
            });
            anyhow::ensure!(!matches!(protected.as_deref(), Some("windows" | "program files" | "program files (x86)")), "A download in the backup uses a protected folder");
        }
        for var in ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(root) = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()) {
                anyhow::ensure!(!inside(&resolved, &resolve_folder(&root)?) && !inside(path, &root), "A download in the backup uses a protected folder");
            }
        }
    }
    Ok(resolved)
}

/// Torrent sources inside the app's folder were saved with the old PC's path: point them here.
fn repoint_torrents(bytes: &[u8], dir: &Path, entries: &HashSet<String>) -> Result<Vec<u8>> {
    let mut list: Vec<serde_json::Value> = serde_json::from_slice(bytes)?;
    for d in &mut list {
        if d["kind"] == "torrent" {
            if let Some(name) = d["source"].as_str().and_then(stored_torrent_name) {
                if entries.contains(&format!("torrents/{name}")) {
                    d["source"] = dir.join("torrents").join(name).to_string_lossy().into();
                }
            }
        }
    }
    Ok(serde_json::to_vec_pretty(&list)?)
}


fn stored_torrent_name(source: &str) -> Option<&str> {
    if source.starts_with("magnet:") || source.contains("://") {
        return None;
    }
    let (parent, name) = source.rsplit_once(['/', '\\'])?;
    if parent.rsplit(['/', '\\']).next() == Some("torrents") && plain(name) && name.ends_with(".torrent") {
        return Some(name);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_progress_is_only_kept_for_the_same_partial_file() {
        let root = std::env::temp_dir().join(format!("tt-backup-parts-{}", uuid::Uuid::new_v4()));
        let (data, folder) = (root.join("app"), root.join("downloads"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        let rec = |etag: &str, done: [bool; 3]| json!([{
            "id": "a", "kind": "http", "source": "https://example.invalid/file", "name": "file", "dir": folder, "status": "paused",
            "networks": [], "added": 0, "etag": etag, "total": 30, "chunk_size": 10, "ranges": true, "chunks_done": done
        }]);
        let restore = |now: serde_json::Value| {
            std::fs::write(data.join("downloads.json"), now.to_string()).unwrap();
            let old = rec("\"1\"", [true, true, false]).to_string();
            let v: serde_json::Value = serde_json::from_slice(&check_downloads(old.as_bytes(), &data, &folder, None).unwrap()).unwrap();
            v[0]["chunks_done"].clone()
        };
        assert_eq!(restore(rec("\"1\"", [true, false, true])), json!([true, false, false]), "only what both know");
        assert_eq!(restore(rec("\"2\"", [true, false, false])), json!([false, false, false]), "it became another file");
        assert_eq!(restore(json!([])), json!([true, true, false]));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restore_requires_every_network_vpn_config() {
        let settings = json!({ "links": [{
            "id": "test", "name": "Test", "adapter": "Test", "vpn": "test.conf",
            "weight": 1.0, "color": "#60a5fa", "enabled": true
        }] });
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        archive.start_file("settings.json", zip::write::SimpleFileOptions::default()).unwrap();
        archive.write_all(&serde_json::to_vec(&settings).unwrap()).unwrap();
        let err = read_checked(Path::new("test"), archive.finish().unwrap(), None).unwrap_err();
        assert_eq!(err.to_string(), "this backup is missing a network's VPN config");
    }

    #[test]
    fn only_stored_torrent_files_are_repointed() {
        let url = "https://example.com/torrents/file.torrent";
        let magnet = "magnet:?xt=urn:btih:example";
        let list = json!([
            { "kind": "http", "source": url },
            { "kind": "torrent", "source": magnet },
            { "kind": "torrent", "source": "C:\\old\\torrents\\file.torrent" },
            { "kind": "torrent", "source": url },
            { "kind": "torrent", "source": "/old/torrents/elsewhere/file.torrent" },
            { "kind": "torrent", "source": "/old/torrents/other.torrent" }
        ]);
        let dir = Path::new("new");
        let entries = HashSet::from(["torrents/file.torrent".into()]);
        let bytes = repoint_torrents(&serde_json::to_vec(&list).unwrap(), dir, &entries).unwrap();
        let restored: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored[0], list[0]);
        assert_eq!(restored[1], list[1]);
        assert_eq!(restored[2]["source"].as_str().unwrap(), dir.join("torrents").join("file.torrent").to_str().unwrap());
        assert_eq!(restored[3], list[3]);
        assert_eq!(restored[4], list[4]);
        assert_eq!(restored[5], list[5]);
    }

    #[test]
    fn download_restore_preserves_publication_and_rebases_foreign_folders() {
        let root = std::env::temp_dir().join(format!("tt-backup-paths-{}", uuid::Uuid::new_v4()));
        let data = root.join("app");
        std::fs::create_dir_all(&data).unwrap();
        let folder = root.join("downloads");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("file"), b"done").unwrap();
        let mut list = json!([{
            "id": "test", "kind": "http", "source": "https://example.invalid/file", "name": "file",
            "dir": folder, "status": "running", "networks": [], "added": 0, "moving_to": "ignored",
            "total": 4, "http_finished": true
        }]);
        let validate = |list: &serde_json::Value| check_downloads(&serde_json::to_vec(list).unwrap(), &data, &folder, None);
        let restored: serde_json::Value = serde_json::from_slice(&validate(&list).unwrap()).unwrap();
        assert_eq!(restored[0]["status"], "done");
        assert!(restored[0].get("moving_to").is_none());
        list[0]["name"] = json!("../file");
        let invalid: serde_json::Value = serde_json::from_slice(&validate(&list).unwrap()).unwrap();
        assert_eq!(invalid, json!([]));
        list[0]["name"] = json!("file");
        list[0]["dir"] = json!("foreign-folder");
        let rebased: serde_json::Value = serde_json::from_slice(&validate(&list).unwrap()).unwrap();
        assert_eq!(rebased[0]["status"], "paused");
        assert_eq!(rebased[0]["dir"], json!(folder));
        assert_eq!(rebased[0]["http_finished"], false);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn download_restore_preserves_explicit_torrent_networks() {
        let root = std::env::temp_dir().join(format!("tt-backup-routes-{}", uuid::Uuid::new_v4()));
        let data = root.join("app");
        let folder = root.join("downloads");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir(&folder).unwrap();
        let networks = json!(["wifi", "missing"]);
        let list = json!([{
            "id": "test", "kind": "torrent", "source": "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
            "name": "file", "dir": folder, "status": "seeding", "networks": networks, "added": 0
        }]);
        let restored = check_downloads(&serde_json::to_vec(&list).unwrap(), &data, &folder, None).unwrap();
        let restored: serde_json::Value = serde_json::from_slice(&restored).unwrap();
        assert_eq!(restored[0]["status"], "paused");
        assert_eq!(restored[0]["networks"], networks);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn oversized_torrent_metadata_cannot_replace_a_backup() {
        let root = std::env::temp_dir().join(format!("tt-backup-limit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("torrents")).unwrap();
        std::fs::write(root.join("settings.json"), "{}").unwrap();
        let torrent = root.join("torrents/file.torrent");
        std::fs::File::create(&torrent).unwrap().set_len((64 << 20) + 1).unwrap();
        let record = json!({
            "id": "test", "kind": "torrent", "source": torrent, "name": "file",
            "dir": root, "status": "paused", "networks": [], "added": 0
        });
        std::fs::write(root.join("downloads.json"), json!([record]).to_string()).unwrap();
        let out = root.join("previous.ttbackup");
        std::fs::write(&out, b"previous").unwrap();
        assert!(export(&root, &out, true).is_err());
        assert_eq!(std::fs::read(out).unwrap(), b"previous");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_backup_locked_against_replacement_keeps_its_previous_contents() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = std::env::temp_dir().join(format!("tt-backup-lock-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("settings.json"), "{}").unwrap();
        let out = root.join("previous.ttbackup");
        export(&root, &out, false).unwrap();
        let original = std::fs::read(&out).unwrap();
        let file = std::fs::OpenOptions::new().read(true).share_mode(3).open(&out).unwrap();
        std::fs::write(root.join("settings.json"), r#"{"listen":"127.0.0.1:5000"}"#).unwrap();
        assert!(export(&root, &out, false).is_err());
        assert_eq!(std::fs::read(out).unwrap(), original);
        drop(file);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg_attr(windows, ignore = "Run on a disposable Windows account to check inherited ACLs")]
    fn staged_files_and_recovery_copies_are_private() {
        let dir = std::env::temp_dir().join(format!("tt-backup-access-{}", uuid::Uuid::new_v4()));
        for folder in [dir.join(STAGING).join("tunnels"), dir.join("backups")] {
            private_dir(&folder).unwrap();
            let file = folder.join("synthetic");
            private_file(&file).unwrap().write_all(b"synthetic").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                for path in [&folder, &file] {
                    assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
                }
            }
            #[cfg(windows)]
            {
                // Allow only the disposable account, LocalSystem and local administrators.
                let status = std::process::Command::new("powershell.exe")
                    .args(["-NoProfile", "-NonInteractive", "-Command", r#"
                        $ErrorActionPreference = 'Stop'
                        $allowed = @([Security.Principal.WindowsIdentity]::GetCurrent().User.Value, 'S-1-5-18', 'S-1-5-32-544')
                        foreach ($path in @($env:TT_TEST_DIR, $env:TT_TEST_FILE)) {
                            $acl = Get-Acl -LiteralPath $path
                            foreach ($rule in $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])) {
                                if ($rule.AccessControlType -eq 'Allow' -and !$rule.PropagationFlags.HasFlag([Security.AccessControl.PropagationFlags]::InheritOnly) -and $rule.IdentityReference.Value -notin $allowed) { exit 1 }
                            }
                        }
                    "#])
                    .env("TT_TEST_DIR", &folder).env("TT_TEST_FILE", &file)
                    .status().unwrap();
                assert!(status.success(), "Unexpected access to the disposable recovery fixture");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recovery_copy_must_match_every_saved_entry() {
        let dir = std::env::temp_dir().join(format!("tt-backup-check-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), "{}").unwrap();
        std::fs::write(dir.join("downloads.json"), "[]").unwrap();
        let out = dir.join("recovery.ttbackup");
        let m = export(&dir, &out, true).unwrap();
        let mut files = vec![("settings.json".into(), b"{}".to_vec()), ("downloads.json".into(), b"[]".to_vec())];
        verify_recovery(&out, &m, &files).unwrap();
        files[1].1 = b"[ ]".to_vec();
        assert!(verify_recovery(&out, &m, &files).is_err());
        assert!(verify_recovery(&out, &m, &files[..1]).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn restore_never_silently_drops_the_current_queue_or_falls_back_to_raw_files() {
        let dir = std::env::temp_dir().join(format!("tt-backup-stop-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let settings = dir.join("settings.json");
        let queue = dir.join("downloads.json");
        std::fs::write(&settings, "{}").unwrap();
        std::fs::write(&queue, "[]").unwrap();
        let incoming = dir.join("incoming.ttbackup");
        export(&dir, &incoming, true).unwrap();
        let missing_torrent = json!([{
            "id": "test", "kind": "torrent", "source": dir.join("torrents/missing.torrent"),
            "name": "file", "dir": dir, "status": "paused", "networks": [], "added": 0
        }]).to_string();
        for (old, list) in [("{ }", "unreadable"), ("unreadable", "[]"), ("{ }", missing_torrent.as_str())] {
            std::fs::write(&settings, old).unwrap();
            std::fs::write(&queue, list).unwrap();
            assert!(import(&dir, &incoming).is_err());
            assert_eq!(std::fs::read_to_string(&settings).unwrap(), old);
            assert_eq!(std::fs::read_to_string(&queue).unwrap(), list);
            assert!(!pending(&dir));
            assert_eq!(std::fs::read_dir(dir.join("backups")).unwrap().count(), 0);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn omitted_queue_preserves_existing_downloads_but_an_empty_queue_clears_them() {
        let dir = std::env::temp_dir().join(format!("tt-backup-queue-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let queue = dir.join("downloads.json");
        std::fs::write(dir.join("settings.json"), "{}").unwrap();
        std::fs::write(&queue, "[]").unwrap();
        let omitted = dir.join("omitted.ttbackup");
        let empty = dir.join("empty.ttbackup");
        export(&dir, &omitted, false).unwrap();
        export(&dir, &empty, true).unwrap();
        assert!(!inspect(&omitted).unwrap().includes_downloads);
        assert!(inspect(&empty).unwrap().includes_downloads);
        let original = json!([{
            "id": "test", "kind": "http", "source": "https://example.invalid/file",
            "name": "file", "dir": dir, "status": "paused", "networks": [], "added": 0
        }]).to_string();
        std::fs::write(&queue, &original).unwrap();
        let before = import(&dir, &omitted).unwrap();
        assert_eq!(std::fs::read_to_string(&queue).unwrap(), original);
        let before_empty = import(&dir, &empty).unwrap();
        assert_ne!(before, before_empty);
        assert_eq!(inspect(&before_empty).unwrap().downloads, 1);
        assert_eq!(std::fs::read_to_string(queue).unwrap(), "[]");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn completed_restore_staging_is_discarded_on_restart() {
        let dir = std::env::temp_dir().join(format!("tt-backup-stage-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(READY)).unwrap();
        std::fs::write(dir.join(READY).join("settings.json"), "{}").unwrap();
        apply(&dir).unwrap();
        assert!(!pending(&dir));
        std::fs::create_dir(dir.join(STAGING)).unwrap();
        finish_import(&dir);
        assert!(!dir.join(STAGING).exists());
        assert_eq!(std::fs::read(dir.join("settings.json")).unwrap(), b"{}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn restores_over_a_damaged_installation_and_back() {
        let root = std::env::temp_dir().join(format!("tt-backup-{}", uuid::Uuid::new_v4()));
        let dir = root.join("app");
        std::fs::create_dir_all(dir.join("tunnels")).unwrap();
        let link = |id: &str| json!({ "id": id, "name": id, "adapter": "Test", "vpn": format!("{id}.conf"), "weight": 1.0, "color": "#60a5fa", "enabled": true });
        let conf = "[Interface]\nPrivateKey = AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=\nAddress = 10.0.0.2/32\n[Peer]\nPublicKey = AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 127.0.0.1:51820\n";
        for id in ["a", "b"] {
            std::fs::write(dir.join("tunnels").join(format!("{id}.conf")), conf).unwrap();
        }
        std::fs::write(dir.join("settings.json"), json!({ "links": [link("a"), link("b")] }).to_string()).unwrap();
        std::fs::write(dir.join("downloads.json"), "[]").unwrap();
        let good = root.join("good.ttbackup");
        export(&dir, &good, true).unwrap();
        // one network's file is lost: exporting says so, restoring still works
        std::fs::remove_file(dir.join("tunnels").join("b.conf")).unwrap();
        assert!(export(&dir, &root.join("bad.ttbackup"), true).is_err());
        let settings = crate::store::read_json(&dir.join("settings.json")).unwrap();
        assert_eq!(recovery_omissions(&dir, &settings).unwrap(), 1);
        assert!(import(&dir, &good).is_err());
        assert!(import_confirmed(&dir, &good, 2).is_err());
        assert!(!dir.join("tunnels/b.conf").exists());
        let before = import_confirmed(&dir, &good, 1).unwrap();
        finish_import(&dir);
        assert!(dir.join("tunnels").join("b.conf").exists());
        // and what was there before can itself be restored, without the lost network
        assert_eq!(inspect(&before).unwrap().networks, 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
