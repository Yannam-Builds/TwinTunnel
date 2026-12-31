//! Saving the app's state files so a change survives closing, crashing or a busy disk.
//!
//! Each save writes a temporary file, flushes it to disk and swaps it in. On Windows the swap
//! can fail for a moment while antivirus or the search indexer has the old file open, so it is
//! retried. If the old file stays locked, the new copy is parked beside it as `<name>.new`, which
//! is read instead for as long as it's the newer of the two; the old file is never written over in
//! place, so it can't be left half written. The previous good copy is kept as `<name>.bak` and
//! used if the main file contains invalid JSON.

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Swaps `bytes` in as `path`, whole or not at all.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    swap(path, bytes, false, 20)
}

/// Saves a JSON state file: like `replace`, keeping the previous copy as `.bak`, and parking the
/// new one beside it if the old one is locked.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    swap(path, bytes, true, 20)
}

fn swap(path: &Path, bytes: &[u8], state: bool, attempts: u64) -> Result<()> {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp{}-{n}", std::process::id()));
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("couldn't write {}", path.display()));
    }
    if state && let Ok(old) = std::fs::read(current(path))
        && serde_json::from_slice::<serde::de::IgnoredAny>(&old).is_ok()
    {
        let _ = swap(&path.with_extension("json.bak"), &old, false, 4);
    }
    let error = match rename_replace(&tmp, path, attempts) {
        Ok(()) => {
            if state { let _ = std::fs::remove_file(parked(path)); }
            return Ok(());
        }
        Err(e) => e,
    };
    if state && locked(&error) && std::fs::rename(&tmp, parked(path)).is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(&tmp);
    Err(error).with_context(|| format!("couldn't save {}", path.display()))
}

fn locked(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33))
}

pub(crate) fn rename_replace(from: &Path, to: &Path, attempts: u64) -> io::Result<()> {
    for attempt in 1..attempts {
        match std::fs::rename(from, to) {
            Err(e) if locked(&e) => std::thread::sleep(Duration::from_millis(15 + attempt * 10)),
            result => return result,
        }
    }
    std::fs::rename(from, to)
}

fn parked(path: &Path) -> PathBuf {
    path.with_extension("json.new")
}

/// The file holding the newest saved state: the parked copy when it's newer than the main one.
pub fn current(path: &Path) -> PathBuf {
    let new = parked(path);
    let at = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (at(&new), at(path)) {
        (Some(n), Some(m)) if n >= m => new,
        (Some(_), None) => new,
        _ => path.to_path_buf(),
    }
}

/// Reads a JSON state file, using the backup only if the current JSON is invalid.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    read_json_checked(path).ok().flatten()
}

pub(crate) fn read_json_checked<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    fn read(path: &Path) -> Result<Option<Vec<u8>>> {
        let mut retries = 4;
        loop {
            match std::fs::read(path) {
                Ok(bytes) => return Ok(Some(bytes)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) if retries > 0 && locked(&e) => {
                    retries -= 1;
                    std::thread::sleep(Duration::from_millis(40));
                }
                Err(e) => return Err(e).with_context(|| format!("couldn't read {}", path.display())),
            }
        }
    }

    let from = current(path);
    let mut invalid = false;
    if from != path && let Some(bytes) = read(&from)? {
        if let Ok(value) = serde_json::from_slice(&bytes) {
            let _ = std::fs::rename(&from, path);
            return Ok(Some(value));
        }
        invalid = true;
    }
    if let Some(bytes) = read(path)? {
        if let Ok(value) = serde_json::from_slice(&bytes) { return Ok(Some(value)); }
        invalid = true;
    }
    if !invalid { return Ok(None); }
    if let Some(bytes) = read(&path.with_extension("json.bak"))?
        && let Ok(value) = serde_json::from_slice(&bytes)
    {
        // Repair the main file before it can be rotated into the good backup on the next save.
        swap(path, &bytes, false, 4)?;
        tracing::warn!("{} was repaired from its backup copy", path.display());
        return Ok(Some(value));
    }
    anyhow::bail!("{} is damaged", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parked_copy_is_used_only_while_newer() {
        let dir = std::env::temp_dir().join(format!("tt-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("s.json");
        write_atomic(&f, b"1").unwrap();
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(parked(&f), b"2").unwrap();
        assert_eq!(read_json::<u32>(&f), Some(2));
        assert_eq!(std::fs::read(&f).unwrap(), b"2", "promoted to the main file");
        assert!(!parked(&f).exists());
        // a stale one loses to a later save
        std::fs::write(parked(&f), b"3").unwrap();
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(&f, b"4").unwrap();
        assert_eq!(read_json::<u32>(&f), Some(4));
        // a half-written parked copy is ignored
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(parked(&f), b"{").unwrap();
        assert_eq!(read_json::<u32>(&f), Some(4));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_invalid_json_uses_the_backup_without_rotating_damage() {
        let dir = std::env::temp_dir().join(format!("tt-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("s.json");
        let backup = path.with_extension("json.bak");
        assert_eq!(read_json_checked::<u32>(&path).unwrap(), None);
        std::fs::write(&backup, b"7").unwrap();
        assert_eq!(read_json_checked::<u32>(&path).unwrap(), None);
        std::fs::create_dir(&path).unwrap();
        assert!(read_json_checked::<u32>(&path).is_err());
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, [0xff]).unwrap();
        assert_eq!(read_json_checked::<u32>(&path).unwrap(), Some(7));
        std::fs::write(&path, b"{").unwrap();
        write_atomic(&path, b"8").unwrap();
        assert_eq!(std::fs::read(&backup).unwrap(), b"7");
        std::fs::remove_file(backup).unwrap();
        std::fs::write(&path, b"{").unwrap();
        assert!(read_json_checked::<u32>(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_main_file_is_an_error_even_with_a_backup() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("tt-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("s.json");
        std::fs::write(&path, b"9").unwrap();
        std::fs::write(path.with_extension("json.bak"), b"7").unwrap();
        let file = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        assert!(read_json_checked::<u32>(&path).is_err());
        drop(file);
        assert_eq!(read_json_checked::<u32>(&path).unwrap(), Some(9));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_save_that_cannot_land_leaves_the_old_file_whole() {
        let dir = std::env::temp_dir().join(format!("tt-store-{}", uuid::Uuid::new_v4()));
        // a folder where the file should be: neither the swap nor anything else can replace it
        std::fs::create_dir_all(dir.join("s.json").join("x")).unwrap();
        std::fs::create_dir_all(dir.join("s.json.new").join("x")).unwrap();
        assert!(write_atomic(&dir.join("s.json"), b"1").is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "no temporary file left behind");
        let _ = std::fs::remove_dir_all(dir);
    }
}
