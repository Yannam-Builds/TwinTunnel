//! Moving a link download's file so that a crash at any point loses nothing.
//!
//!   1. the record says where it's going (`moving_to`) and is saved
//!   2. same drive: the file is renamed. Another drive: it's copied under a temporary name,
//!      flushed, then renamed; the original stays
//!   3. the record's folder is changed and saved
//!   4. the original is deleted
//!
//! At the next start `settle` finishes a move that got as far as removing the original, and otherwise
//! carries on with the original. It never deletes a file it can't prove is a leftover.

use super::{http::part_path, Record, Status};
use anyhow::Result;
use std::io;
use std::path::{Path, PathBuf};

/// The file a record owns in `dir`: the finished one, or its partial.
fn owned(rec: &Record, dir: &Path, complete: bool) -> PathBuf {
    let p = dir.join(&rec.name);
    if complete { p } else { part_path(&p) }
}

fn temp(to: &Path, id: &str) -> Option<PathBuf> {
    let id = uuid::Uuid::parse_str(id).ok()?;
    let mut n = to.as_os_str().to_owned();
    n.push(format!(".ttmove-{id}"));
    Some(n.into())
}

/// Deletes a file; one that isn't there is fine.
pub(super) fn delete(p: &Path) -> io::Result<()> {
    match std::fs::remove_file(p) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub(super) fn remove_http(rec: &Record, complete: bool, delete_files: bool) -> io::Result<()> {
    if !delete_files { return Ok(()); }
    let dir = Path::new(&rec.dir);
    delete(&owned(rec, dir, complete))
}

pub(super) fn reveal_http(rec: &Record) -> PathBuf {
    let dir = Path::new(&rec.dir);
    let file = owned(rec, dir, true);
    if file.is_file() && (rec.status == Status::Done || super::http::finished(rec)) { return file; }
    let part = owned(rec, dir, false);
    if part.is_file() { return part; }
    dir.to_path_buf()
}

/// Step 2. Returns whether a cross-drive copy left the source in place.
pub(super) fn carry(rec: &Record, dir: &Path, complete: bool) -> Result<bool> {
    let from = owned(rec, Path::new(&rec.dir), complete);
    let to = owned(rec, dir, complete);
    match std::fs::symlink_metadata(&from) {
        Ok(info) => anyhow::ensure!(info.is_file(), "The download is not a regular file"),
        Err(e) if e.kind() == io::ErrorKind::NotFound && !complete => return Ok(false),
        Err(e) => return Err(e.into()),
    }
    anyhow::ensure!(!to.exists(), "The destination already contains a file with that name");
    match crate::disk::rename_new(&from, &to) {
        Ok(()) => return Ok(false),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
        Err(e) => return Err(e.into()),
    }
    let mut input = std::fs::File::open(&from)?;
    crate::disk::ensure_fits(dir, input.metadata()?.len())?;
    let tmp = temp(&to, &rec.id).ok_or_else(|| anyhow::anyhow!("The saved download ID is invalid"))?;
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let copy = || -> io::Result<()> {
        io::copy(&mut input, &mut out)?;
        out.sync_all()?;
        drop(out);
        crate::disk::rename_new(&tmp, &to)
    };
    copy().map(|()| true).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.into()
    })
}

/// Step 4.
pub(super) fn drop_source(rec: &Record, complete: bool) -> io::Result<()> {
    delete(&owned(rec, Path::new(&rec.dir), complete))
}

/// Decides a move that was cut short.
pub(super) fn settle(rec: &mut Record) {
    let Some(dir) = rec.moving_to.take() else { return };
    let complete = rec.status == Status::Done || rec.http_finished;
    let (from, to) = (owned(rec, Path::new(&rec.dir), complete), owned(rec, Path::new(&dir), complete));
    if let Some(tmp) = temp(&to, &rec.id) {
        let _ = std::fs::remove_file(tmp);
    }
    // Only a missing original proves the move happened. With both there, the other one may be our
    // finished copy or somebody else's file: the original stays in use and neither is deleted.
    if std::fs::symlink_metadata(&from).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        && std::fs::symlink_metadata(&to).is_ok_and(|m| m.is_file()) {
        rec.dir = dir;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(status: &str) -> (PathBuf, PathBuf, PathBuf, Record) {
        let root = std::env::temp_dir().join(format!("tt-move-{}", uuid::Uuid::new_v4()));
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let mut r = super::super::new_record(super::super::Kind::Http, "http://x.invalid/f.bin", "f.bin".into(), &a);
        r.status = serde_json::from_value(serde_json::json!(status)).unwrap();
        r.moving_to = Some(b.to_string_lossy().into());
        (root, a, b, r)
    }

    #[test]
    fn unfinished_files_can_be_found_and_are_only_deleted_on_request() {
        let (root, dir, _, rec) = setup("paused");
        let part = owned(&rec, &dir, false);
        assert_eq!(reveal_http(&rec), dir);
        std::fs::write(&part, b"saved progress").unwrap();
        assert_eq!(reveal_http(&rec), part);
        remove_http(&rec, false, false).unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), b"saved progress");
        remove_http(&rec, false, true).unwrap();
        assert!(!part.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn removing_a_completed_download_leaves_a_later_partial_alone() {
        let (root, dir, _, rec) = setup("done");
        let file = owned(&rec, &dir, true);
        let part = owned(&rec, &dir, false);
        std::fs::write(&file, b"finished").unwrap();
        std::fs::write(&part, b"someone else's partial").unwrap();
        remove_http(&rec, true, true).unwrap();
        assert!(!file.exists());
        assert_eq!(std::fs::read(part).unwrap(), b"someone else's partial");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_move_cut_short_is_finished_or_undone() {
        // crashed before anything was copied, with a half-written temporary file
        let (root, a, b, mut r) = setup("done");
        std::fs::write(a.join("f.bin"), b"data").unwrap();
        let tmp = temp(&b.join("f.bin"), &r.id).unwrap();
        std::fs::write(&tmp, b"da").unwrap();
        settle(&mut r);
        assert_eq!(r.dir, a.to_string_lossy());
        assert!(a.join("f.bin").exists() && !tmp.exists());
        assert!(r.moving_to.is_none());

        // a file of the same size at the destination proves nothing: nothing is deleted
        r.moving_to = Some(b.to_string_lossy().into());
        std::fs::write(b.join("f.bin"), b"atad").unwrap();
        settle(&mut r);
        assert_eq!(r.dir, a.to_string_lossy());
        assert_eq!(std::fs::read(a.join("f.bin")).unwrap(), b"data");
        assert_eq!(std::fs::read(b.join("f.bin")).unwrap(), b"atad");
        // nor is it moved over
        assert!(carry(&r, &b, true).is_err());
        assert_eq!(std::fs::read(b.join("f.bin")).unwrap(), b"atad");
        std::fs::remove_file(a.join("f.bin")).unwrap();

        // crashed after a rename on the same drive
        r.dir = a.to_string_lossy().into();
        r.moving_to = Some(b.to_string_lossy().into());
        settle(&mut r);
        assert_eq!(r.dir, b.to_string_lossy());

        // a different file with that name isn't ours: both are left alone
        r.dir = a.to_string_lossy().into();
        r.moving_to = Some(b.to_string_lossy().into());
        std::fs::write(a.join("f.bin"), b"longer data").unwrap();
        settle(&mut r);
        assert_eq!(r.dir, a.to_string_lossy());
        assert!(a.join("f.bin").exists() && b.join("f.bin").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_partial_moves_as_a_partial() {
        let (root, a, b, r) = setup("paused");
        std::fs::write(part_path(&a.join("f.bin")), b"part").unwrap();
        assert!(!carry(&r, &b, false).unwrap(), "the same-drive move leaves no source to delete");
        assert_eq!(std::fs::read(part_path(&b.join("f.bin"))).unwrap(), b"part");
        let _ = std::fs::remove_dir_all(root);
    }
}
