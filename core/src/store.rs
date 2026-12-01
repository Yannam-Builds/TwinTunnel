//! Saving the app's state files so a change survives closing, crashing or a busy disk.
//!
//! Each save writes a temporary file, flushes it to disk and swaps it in. On Windows the swap
//! can fail for a moment while antivirus or the search indexer has the old file open, so it is
//! retried, and as a last resort the file is written in place. The previous good copy is kept
//! as `<name>.bak` and used if the main file is ever unreadable.

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static SEQ: AtomicU64 = AtomicU64::new(0);

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp{}-{n}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp).with_context(|| format!("couldn't write {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if path.exists() {
        // the last good copy, in case this one ever gets damaged
        let _ = std::fs::copy(path, path.with_extension("json.bak"));
    }
    let mut last = None;
    for i in 0..20 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(25 + i * 10));
            }
        }
    }
    // couldn't swap it in: write over the file directly instead
    let direct = std::fs::write(path, bytes);
    let _ = std::fs::remove_file(&tmp);
    direct.with_context(|| format!("couldn't save {} ({:?})", path.display(), last))
}

/// Reads a JSON state file; falls back to the .bak copy if the file is damaged, and keeps the
/// damaged one aside instead of letting the next save overwrite it.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!("{} is damaged ({e}); using the backup copy", path.display());
            let _ = std::fs::copy(path, path.with_extension(format!("damaged-{}.json", chrono::Utc::now().timestamp())));
            let bak = std::fs::read_to_string(path.with_extension("json.bak")).ok()?;
            serde_json::from_str(&bak).ok()
        }
    }
}
