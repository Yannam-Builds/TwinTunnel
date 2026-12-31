//! Free space on the drive a download is saved to.

use std::io::{self, Read};
use std::path::Path;

/// Bytes free for this user on the drive holding `path` (the folder may not exist yet: the
/// nearest existing parent is asked). None when the system can't tell.
pub fn free_space(path: &Path) -> Option<u64> {
    let mut p = path;
    while !p.exists() {
        p = p.parent()?;
    }
    imp(p)
}

#[cfg(windows)]
fn imp(p: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut avail = 0u64;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(avail)
}

#[cfg(unix)]
fn imp(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some(s.f_bavail as u64 * s.f_frsize as u64)
}

#[cfg(not(any(windows, unix)))]
fn imp(_: &Path) -> Option<u64> {
    None
}

/// "1.4 GB" style, for messages.
pub fn human(b: u64) -> String {
    const G: f64 = 1024.0 * 1024.0 * 1024.0;
    if b as f64 >= G {
        format!("{:.1} GB", b as f64 / G)
    } else {
        format!("{} MB", b / (1024 * 1024))
    }
}

/// Fails with a clear message when `need` more bytes won't fit where `dir` is.
pub fn ensure_fits(dir: &Path, need: u64) -> anyhow::Result<()> {
    if need == 0 {
        return Ok(());
    }
    if let Some(free) = free_space(dir) {
        if need > free {
            anyhow::bail!("Not enough space: this needs {} more, and only {} is free on that drive. Free up space, skip some files, or pick another folder", human(need), human(free));
        }
    }
    Ok(())
}

pub(crate) fn read_limited(path: &Path, max: usize) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(std::fs::metadata(path)?.is_file(), "Choose a regular file");
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    anyhow::ensure!(metadata.is_file(), "Choose a regular file");
    anyhow::ensure!(metadata.len() <= max as u64, "The file is too big");
    let mut bytes = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= max, "The file is too big");
    Ok(bytes)
}

/// Identity and modification time survive a same-volume rename.
pub(crate) fn file_identity(file: &std::fs::File) -> io::Result<([u64; 2], std::time::SystemTime)> {
    let metadata = file.metadata()?;
    if !metadata.is_file() { return Err(io::ErrorKind::InvalidInput.into()); }
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt;
        [metadata.dev(), metadata.ino()]
    };
    #[cfg(windows)]
    let id = {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle};
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 { return Err(io::ErrorKind::InvalidInput.into()); }
        [u64::from(info.dwVolumeSerialNumber), (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)]
    };
    #[cfg(any(unix, windows))]
    return Ok((id, metadata.modified()?));
    #[cfg(not(any(unix, windows)))]
    Err(io::ErrorKind::Unsupported.into())
}

/// Publishes a file without replacing anything at the destination.
#[cfg(windows)]
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |path: &Path| -> io::Result<Vec<u16>> {
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        let dir = parent.canonicalize()?;
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let mut wide: Vec<u16> = dir.join(name).as_os_str().encode_wide().collect();
        if wide.contains(&0) { return Err(io::ErrorKind::InvalidInput.into()); }
        wide.push(0);
        Ok(wide)
    };
    let (from, to) = (wide(from)?, wide(to)?);
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let encode = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput);
        let (from_name, to_name) = (encode(from)?, encode(to)?);
        if unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, from_name.as_ptr(), libc::AT_FDCWD, to_name.as_ptr(), libc::RENAME_NOREPLACE) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)) {
            return Err(error);
        }
    }
    std::fs::hard_link(from, to)?;
    std::fs::remove_file(from)
}

/// Only the kinds of file the app itself reads and writes as text, so these can't be used to get at
/// anything else on the PC.
fn text_file(p: &Path) -> anyhow::Result<()> {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    anyhow::ensure!(matches!(ext.as_str(), "conf" | "json"), "Choose a .conf or .json file");
    Ok(())
}

pub fn read_text(p: &Path) -> anyhow::Result<String> {
    text_file(p)?;
    let b = read_limited(p, 8 << 20).map_err(|e| anyhow::anyhow!("Couldn't open that file: {e}"))?;
    // Notepad may have saved it as UTF-16
    Ok(match b.as_slice() {
        [0xff, 0xfe, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        b => String::from_utf8_lossy(b).into_owned(),
    })
}

pub fn save_text(p: &Path, text: &str) -> anyhow::Result<()> {
    text_file(p)?;
    std::fs::write(p, text).map_err(|e| anyhow::anyhow!("Couldn't save the file: {e}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn reports_space_and_refuses_the_impossible() {
        let tmp = std::env::temp_dir();
        let free = super::free_space(&tmp.join("not/made/yet")).expect("free space");
        assert!(free > 0);
        assert!(super::ensure_fits(&tmp, 1).is_ok());
        let err = super::ensure_fits(&tmp, free + (1 << 40)).unwrap_err().to_string();
        assert!(err.starts_with("Not enough space"), "{err}");
    }

    #[test]
    fn oversized_files_are_refused() {
        let path = std::env::temp_dir().join(format!("tt-file-limit-{}", uuid::Uuid::new_v4()));
        std::fs::write(&path, b"abc").unwrap();
        assert_eq!(super::read_limited(&path, 3).unwrap(), b"abc");
        assert!(super::read_limited(&path, 2).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn text_files_only() {
        let d = std::env::temp_dir().join(format!("tt-text-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        super::save_text(&d.join("a.conf"), "[Interface]").unwrap();
        assert_eq!(super::read_text(&d.join("a.conf")).unwrap(), "[Interface]");
        let wide: Vec<u8> = [0xff, 0xfe].into_iter().chain("[Pe\u{e9}r]".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        std::fs::write(d.join("b.CONF"), wide).unwrap();
        assert_eq!(super::read_text(&d.join("b.CONF")).unwrap(), "[Pe\u{e9}r]");
        assert!(super::save_text(&d.join("a.exe"), "x").is_err());
        assert!(super::read_text(&d.join("a.txt")).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
