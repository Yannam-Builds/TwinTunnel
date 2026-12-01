//! Settings backups: one .ttbackup file (a zip) with the settings, each network's VPN config,
//! and optionally the download list, to restore on this PC or another.
//!
//! The VPN configs hold private keys, so a backup is as private as the configs themselves.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
pub struct Manifest {
    pub app: String,
    pub format: u32,
    pub version: String,
    pub exported: i64,
    pub networks: usize,
    pub downloads: usize,
}

/// Writes a backup of `dir` (the app's data folder) to `out`.
pub fn export(dir: &Path, out: &Path, include_downloads: bool) -> Result<Manifest> {
    let settings: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).context("no settings saved yet")?)?;
    let mut files: Vec<(String, Vec<u8>)> = vec![("settings.json".into(), serde_json::to_vec_pretty(&settings)?)];
    let links = settings["links"].as_array().cloned().unwrap_or_default();
    for l in &links {
        if let Some(conf) = l["vpn"].as_str() {
            if let Ok(b) = std::fs::read(dir.join("tunnels").join(conf)) {
                files.push((format!("tunnels/{conf}"), b));
            }
        }
    }
    let mut downloads = 0;
    if include_downloads {
        if let Ok(text) = std::fs::read_to_string(dir.join("downloads.json")) {
            let list: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap_or_default();
            downloads = list.len();
            for d in &list {
                // .torrent files the app keeps a copy of
                if let Some(src) = d["source"].as_str() {
                    let p = Path::new(src);
                    if p.starts_with(dir.join("torrents")) {
                        if let (Some(name), Ok(b)) = (p.file_name(), std::fs::read(p)) {
                            files.push((format!("torrents/{}", name.to_string_lossy()), b));
                        }
                    }
                }
            }
            files.push(("downloads.json".into(), text.into_bytes()));
        }
    }
    let m = Manifest {
        app: "TwinTunnel".into(),
        format: 1,
        version: env!("CARGO_PKG_VERSION").into(),
        exported: chrono::Utc::now().timestamp_millis(),
        networks: links.len(),
        downloads,
    };
    let tmp = out.with_extension("ttbackup.part");
    {
        let f = std::fs::File::create(&tmp).with_context(|| format!("couldn't write {}", out.display()))?;
        let mut z = zip::ZipWriter::new(f);
        let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("manifest.json", opt)?;
        z.write_all(&serde_json::to_vec_pretty(&m)?)?;
        for (name, bytes) in &files {
            z.start_file(name.as_str(), opt)?;
            z.write_all(bytes)?;
        }
        z.finish()?.sync_all()?;
    }
    std::fs::rename(&tmp, out).or_else(|_| std::fs::copy(&tmp, out).map(|_| ()).and_then(|_| std::fs::remove_file(&tmp)))?;
    Ok(m)
}

/// What's in a backup, without changing anything.
pub fn inspect(file: &Path) -> Result<Manifest> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(file)?).context("this isn't a TwinTunnel backup")?;
    let mut s = String::new();
    z.by_name("manifest.json").map_err(|_| anyhow!("this isn't a TwinTunnel backup"))?.read_to_string(&mut s)?;
    let m: Manifest = serde_json::from_str(&s).context("this isn't a TwinTunnel backup")?;
    if m.app != "TwinTunnel" {
        bail!("this isn't a TwinTunnel backup");
    }
    if m.format > 1 {
        bail!("this backup is from a newer TwinTunnel ({}); update this one first", m.version);
    }
    Ok(m)
}

/// Replaces the data folder's settings with the backup's. The current ones are first saved as a
/// backup in `<dir>/backups`, whose path is returned. The app must restart afterwards.
pub fn import(dir: &Path, file: &Path) -> Result<PathBuf> {
    let m = inspect(file)?;
    let saved = dir.join("backups").join(format!("before-import-{}.ttbackup", chrono::Local::now().format("%Y-%m-%d-%H%M%S")));
    std::fs::create_dir_all(saved.parent().unwrap())?;
    if dir.join("settings.json").exists() {
        export(dir, &saved, true).context("couldn't save the current settings first, so nothing was changed")?;
    }
    let mut z = zip::ZipArchive::new(std::fs::File::open(file)?)?;
    // read everything first, so a broken backup changes nothing
    let mut files: Vec<(PathBuf, Vec<u8>)> = vec![];
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        let name = e.name().to_string();
        let ok = name == "settings.json"
            || name == "downloads.json"
            || (name.starts_with("tunnels/") && name.ends_with(".conf"))
            || (name.starts_with("torrents/") && name.ends_with(".torrent"));
        let Some(rel) = e.enclosed_name() else { continue };
        if !ok || rel.components().count() > 2 {
            continue;
        }
        let mut b = vec![];
        e.read_to_end(&mut b)?;
        files.push((dir.join(rel), b));
    }
    if !files.iter().any(|(p, _)| p.ends_with("settings.json")) {
        bail!("this backup has no settings in it");
    }
    let has_downloads = files.iter().any(|(p, _)| p.ends_with("downloads.json"));
    for (p, b) in &files {
        std::fs::create_dir_all(p.parent().unwrap())?;
        let mut b = b.clone();
        if p.ends_with("downloads.json") {
            b = repoint_torrents(&b, dir);
        }
        crate::store::write_atomic(p, &b)?;
    }
    if !has_downloads && m.downloads == 0 {
        // keep this PC's download list as it was
    }
    Ok(saved)
}

/// Torrent sources inside the app's folder were saved with the old PC's path: point them here.
fn repoint_torrents(bytes: &[u8], dir: &Path) -> Vec<u8> {
    let Ok(mut list) = serde_json::from_slice::<Vec<serde_json::Value>>(bytes) else { return bytes.to_vec() };
    for d in list.iter_mut() {
        if let Some(src) = d["source"].as_str() {
            let norm = src.replace('\\', "/");
            if let Some(i) = norm.rfind("/torrents/") {
                d["source"] = dir.join("torrents").join(&norm[i + "/torrents/".len()..]).to_string_lossy().into();
            }
        }
    }
    serde_json::to_vec_pretty(&list).unwrap_or_else(|_| bytes.to_vec())
}
