//! Opening magnet links and .torrent files with TwinTunnel (Windows, per user, no admin).
//!
//! Writes the per-user class keys (which win over machine-wide ones like uTorrent's) and the
//! "registered application" entries that list TwinTunnel under Settings > Default apps. Windows
//! never lets a program take over a link type the user explicitly picked another app for
//! (a UserChoice key); `is_default` reports that case so the UI can send the user to Settings.

use anyhow::Result;
use std::path::Path;

pub const PROGID_FILE: &str = "TwinTunnel.Torrent";
pub const PROGID_MAGNET: &str = "TwinTunnel.Magnet";

#[cfg(windows)]
mod imp {
    use super::*;
    use anyhow::Context;
    use windows_sys::Win32::System::Registry::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn set(key: &str, name: Option<&str>, value: &str) -> Result<()> {
        let k = wide(key);
        let n = name.map(wide);
        let v = wide(value);
        let rc = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                n.as_ref().map(|n| n.as_ptr()).unwrap_or(std::ptr::null()),
                REG_SZ,
                v.as_ptr() as *const _,
                (v.len() * 2) as u32,
            )
        };
        if rc != 0 {
            return Err(std::io::Error::from_raw_os_error(rc as i32))
                .with_context(|| format!("RegSetKeyValueW for HKCU\\{key}"));
        }
        Ok(())
    }

    pub fn get(root: HKEY, key: &str, name: Option<&str>) -> Result<Option<String>> {
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
        let k = wide(key);
        let n = name.map(wide);
        let mut buf = vec![0u16; 2048];
        let mut len = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegGetValueW(
                root,
                k.as_ptr(),
                n.as_ref().map(|n| n.as_ptr()).unwrap_or(std::ptr::null()),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut _,
                &mut len,
            )
        };
        if matches!(rc, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Ok(None);
        }
        if rc != 0 {
            return Err(std::io::Error::from_raw_os_error(rc as i32))
                .with_context(|| format!("RegGetValueW for {key}"));
        }
        let n = (len as usize / 2).saturating_sub(1);
        Ok(Some(String::from_utf16_lossy(&buf[..n])))
    }

    pub fn notify() {
        use windows_sys::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
    }

    pub fn hkcu() -> HKEY {
        HKEY_CURRENT_USER
    }
    pub fn hkcr() -> HKEY {
        HKEY_CLASSES_ROOT
    }
}

#[cfg(windows)]
fn open_command(exe: &Path) -> String {
    format!("\"{}\" \"%1\"", exe.to_string_lossy())
}

#[cfg(windows)]
const CAPABILITIES: &str = "Software\\TwinTunnel\\Capabilities";

/// Whether Windows still has TwinTunnel's registration, even if another app is the default.
#[cfg(windows)]
pub fn registered(exe: &Path) -> bool {
    let root = imp::hkcu();
    let cmd = open_command(exe);
    imp::get(root, "Software\\RegisteredApplications", Some("TwinTunnel")).ok().flatten().as_deref() == Some(CAPABILITIES)
        && [PROGID_FILE, PROGID_MAGNET, "twintunnel"].into_iter().all(|progid| {
            imp::get(root, &format!("Software\\Classes\\{progid}\\shell\\open\\command"), None)
                .ok()
                .flatten()
                .is_some_and(|registered| registered.eq_ignore_ascii_case(&cmd))
        })
}

/// Registers TwinTunnel for magnet links and .torrent files and makes it the handler.
#[cfg(windows)]
pub fn make_default(exe: &Path) -> Result<()> {
    register_windows(exe, true)
}

#[cfg(windows)]
pub fn register(exe: &Path) -> Result<()> {
    register_windows(exe, false)
}

#[cfg(windows)]
fn register_windows(exe: &Path, defaults: bool) -> Result<()> {
    use imp::set;
    let cmd = open_command(exe);
    let exe = exe.to_string_lossy();
    let icon = format!("\"{exe}\",0");
    let c = "Software\\Classes";
    for (progid, desc) in [(PROGID_FILE, "Torrent file"), (PROGID_MAGNET, "Magnet link")] {
        set(&format!("{c}\\{progid}"), None, desc)?;
        set(&format!("{c}\\{progid}\\DefaultIcon"), None, &icon)?;
        set(&format!("{c}\\{progid}\\shell\\open\\command"), None, &cmd)?;
    }
    set(&format!("{c}\\{PROGID_MAGNET}"), Some("URL Protocol"), "")?;
    set(&format!("{c}\\.torrent\\OpenWithProgids"), Some(PROGID_FILE), "")?;
    if defaults {
        set(&format!("{c}\\.torrent"), None, PROGID_FILE)?;
        set(&format!("{c}\\.torrent"), Some("Content Type"), "application/x-bittorrent")?;
        set(&format!("{c}\\magnet"), None, "URL:Magnet link")?;
        set(&format!("{c}\\magnet"), Some("URL Protocol"), "")?;
        set(&format!("{c}\\magnet\\DefaultIcon"), None, &icon)?;
        set(&format!("{c}\\magnet\\shell\\open\\command"), None, &cmd)?;
    }
    // twintunnel://open: how the browser extension starts the app
    set(&format!("{c}\\twintunnel"), None, "URL:TwinTunnel")?;
    set(&format!("{c}\\twintunnel"), Some("URL Protocol"), "")?;
    set(&format!("{c}\\twintunnel\\DefaultIcon"), None, &icon)?;
    set(&format!("{c}\\twintunnel\\shell\\open\\command"), None, &cmd)?;
    let cap = CAPABILITIES;
    set(cap, Some("ApplicationName"), "TwinTunnel")?;
    set(cap, Some("ApplicationDescription"), "Torrents and downloads over every network at once, through your VPN")?;
    set(&format!("{cap}\\FileAssociations"), Some(".torrent"), PROGID_FILE)?;
    set(&format!("{cap}\\URLAssociations"), Some("magnet"), PROGID_MAGNET)?;
    set("Software\\RegisteredApplications", Some("TwinTunnel"), cap)?;
    imp::notify();
    Ok(())
}

/// Whether clicking a magnet link and opening a .torrent file both reach this app.
#[cfg(windows)]
pub fn is_default() -> Result<bool> {
    let expected = open_command(&std::env::current_exe()?);
    let mine = |cmd: Option<String>| cmd.is_some_and(|c| c.eq_ignore_ascii_case(&expected));
    let picked = |key: &str| imp::get(imp::hkcu(), key, Some("ProgId"));
    let magnet = match picked("Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\magnet\\UserChoice")? {
        Some(p) => p == PROGID_MAGNET,
        None => mine(imp::get(imp::hkcr(), "magnet\\shell\\open\\command", None)?),
    };
    let file = match picked("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.torrent\\UserChoice")? {
        Some(p) => p == PROGID_FILE,
        None => imp::get(imp::hkcr(), ".torrent", None)?.as_deref() == Some(PROGID_FILE),
    };
    Ok(magnet && file
        && mine(imp::get(imp::hkcr(), &format!("{PROGID_FILE}\\shell\\open\\command"), None)?)
        && mine(imp::get(imp::hkcr(), &format!("{PROGID_MAGNET}\\shell\\open\\command"), None)?))
}

#[cfg(windows)]
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

/// Starting with Windows without administrator rights: a per-user Run entry that opens the tray.
#[cfg(windows)]
pub fn run_at_signin() -> Result<bool> {
    Ok(imp::get(imp::hkcu(), RUN_KEY, Some("TwinTunnel"))?.is_some())
}

#[cfg(windows)]
pub fn set_run_at_signin(exe: &Path, on: bool) -> Result<()> {
    use windows_sys::Win32::System::Registry::*;
    if on {
        return imp::set(RUN_KEY, Some("TwinTunnel"), &format!("\"{}\" --tray", exe.to_string_lossy()));
    }
    let k: Vec<u16> = RUN_KEY.encode_utf16().chain(std::iter::once(0)).collect();
    let n: Vec<u16> = "TwinTunnel".encode_utf16().chain(std::iter::once(0)).collect();
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
    let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr()) };
    anyhow::ensure!(matches!(rc, 0 | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND), "couldn't remove the TwinTunnel startup entry (error {rc})");
    Ok(())
}

#[cfg(windows)]
pub fn migrate_install(exe: &Path, warn: impl Fn(&str, &std::io::Error)) -> Result<()> {
    use anyhow::Context;
    use std::io::{Error, ErrorKind};
    use std::os::windows::fs::MetadataExt;
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
    use windows_sys::Win32::System::Registry::*;

    const KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\TwinTunnel";
    let key = |k: &str| k.encode_utf16().chain([0]).collect::<Vec<_>>();
    let root = imp::hkcu();
    let saved = imp::get(root, "Software\\TwinTunnel", Some("InstallDir"))?.map(PathBuf::from);
    let uninstall = imp::get(root, KEY, Some("UninstallString"))?;
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is missing")?);
    anyhow::ensure!(local.is_absolute(), "LOCALAPPDATA is not an absolute path");
    let old = local.join("Programs\\TwinTunnel");
    let has_uninstaller = |path: &Path| uninstall.as_deref().is_some_and(|command| {
        command.eq_ignore_ascii_case(&format!("\"{}\"", path.join("uninstall.exe").display()))
    });
    let saved = saved.filter(|p| {
        p.is_absolute() && has_uninstaller(p)
    });
    let old_exes = [old.join("twintunnel.exe"), saved.as_ref().unwrap_or(&old).join("twintunnel.exe")];
    for class in [PROGID_FILE, PROGID_MAGNET, "magnet", "twintunnel"] {
        let base = format!("Software\\Classes\\{class}");
        let key = format!("{base}\\shell\\open\\command");
        if imp::get(root, &key, None)?.is_some_and(|command| {
            old_exes.iter().any(|old| command.eq_ignore_ascii_case(&open_command(old)))
        }) {
            imp::set(&key, None, &open_command(exe))?;
            imp::set(&format!("{base}\\DefaultIcon"), None, &format!("\"{}\",0", exe.display()))?;
        }
    }
    if imp::get(root, RUN_KEY, Some("TwinTunnel"))?.is_some_and(|command| {
        old_exes.iter().any(|old| command.eq_ignore_ascii_case(&format!("\"{}\" --tray", old.display())))
    }) {
        set_run_at_signin(exe, true)?;
    }
    imp::notify();

    let warn_cleanup = |operation, result: std::io::Result<()>| {
        if let Err(e) = result {
            if e.kind() != ErrorKind::NotFound { warn(operation, &e); }
        }
    };
    let plain = |p: &Path| match std::fs::symlink_metadata(p) {
        Ok(m) => m.file_attributes() & 0x400 == 0,
        Err(e) => { warn_cleanup("Read old installation attributes", Err(e)); false }
    };
    let is_file = |p: &Path| match std::fs::metadata(p) {
        Ok(m) => m.is_file(),
        Err(e) => { warn_cleanup("Read old installation file metadata", Err(e)); false }
    };
    let old_registered = has_uninstaller(&old);
    if old.try_exists().context("Check whether the old installation exists")?
        && (old_registered || (is_file(&old_exes[0]) && is_file(&old.join("uninstall.exe"))))
    {
        let installed = exe.parent().context("Couldn't find the installation")?
            .canonicalize().context("Resolve the current installation folder")?;
        let resolved = old.canonicalize().context("Resolve the old installation folder")?;
        anyhow::ensure!(!resolved.as_os_str().eq_ignore_ascii_case(installed.as_os_str())
            && old.ancestors().all(plain), "Couldn't safely clean up the old installation");
        for file in ["twintunnel.exe", "wintun.dll", "wintun-LICENSE.txt", "LICENSE.txt",
            "THIRD-PARTY-NOTICES.txt", "README.txt", "uninstall.exe"] {
            if let Err(e) = std::fs::remove_file(old.join(file)) {
                if e.kind() != ErrorKind::NotFound {
                    return Err(e).with_context(|| format!("Remove old installation file {file}"));
                }
            }
        }
        let extensions = old.join("extension");
        if plain(&extensions) {
            for browser in ["chrome", "firefox"] {
                let folder = extensions.join(browser);
                if !plain(&folder) { continue; }
                for file in ["LICENSE", "manifest.json", "background.js", "common.js", "options.js",
                    "ui.css", "options.html", "popup.js", "popup.html"] {
                    warn_cleanup("Remove old browser extension file", std::fs::remove_file(folder.join(file)));
                }
                let icons = folder.join("icons");
                if plain(&icons) {
                    for size in [16, 32, 48, 128] {
                        for prefix in ["icon-", "icon-off-"] {
                            warn_cleanup("Remove old browser extension icon", std::fs::remove_file(icons.join(format!("{prefix}{size}.png"))));
                        }
                    }
                    warn_cleanup("Remove old browser extension icons folder", std::fs::remove_dir(&icons));
                }
                let fonts = folder.join("fonts");
                if plain(&fonts) {
                    for file in ["geist.woff2", "Geist-OFL.txt", "geist-mono.woff2", "Geist-Mono-OFL.txt"] {
                        warn_cleanup("Remove old browser extension font file", std::fs::remove_file(fonts.join(file)));
                    }
                    warn_cleanup("Remove old browser extension fonts folder", std::fs::remove_dir(&fonts));
                }
                warn_cleanup("Remove old browser extension folder", std::fs::remove_dir(&folder));
            }
            warn_cleanup("Remove old extensions folder", std::fs::remove_dir(&extensions));
        }
        warn_cleanup("Remove old installation folder", std::fs::remove_dir(&old));
    }
    if old_registered {
        let rc = unsafe { RegDeleteTreeW(root, key(KEY).as_ptr()) };
        if !matches!(rc, 0 | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Err(Error::from_raw_os_error(rc as i32)).context("RegDeleteTreeW for the old uninstall entry");
        }
        if saved.is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(old.as_os_str())) {
            let rc = unsafe { RegDeleteKeyValueW(root, key("Software\\TwinTunnel").as_ptr(), key("InstallDir").as_ptr()) };
            if !matches!(rc, 0 | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
                warn("RegDeleteKeyValueW for the old InstallDir", &Error::from_raw_os_error(rc as i32));
            }
        }
    }
    Ok(())
}

// ---- Linux: a .desktop entry (menu, magnet links, .torrent files) and an autostart entry ----

#[cfg(not(windows))]
fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(Into::into)
}

#[cfg(not(windows))]
fn desktop_entry(exe: &Path, extra: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=TwinTunnel\nComment=Torrents and downloads over every network at once, through your VPN\nExec=\"{}\" {extra}\nIcon=twintunnel\nTerminal=false\nCategories=Network;FileTransfer;P2P;\n",
        exe.to_string_lossy()
    )
}

#[cfg(not(windows))]
const MIMES: [&str; 3] = ["x-scheme-handler/magnet", "application/x-bittorrent", "x-scheme-handler/twintunnel"];

#[cfg(not(windows))]
pub fn run_at_signin() -> Result<bool> {
    match home_dir() {
        Some(h) => Ok(h.join(".config/autostart/twintunnel.desktop").try_exists()?),
        None => Ok(false),
    }
}

#[cfg(not(windows))]
pub fn set_run_at_signin(exe: &Path, on: bool) -> Result<()> {
    let h = home_dir().ok_or_else(|| anyhow::anyhow!("no home folder"))?;
    let f = h.join(".config/autostart/twintunnel.desktop");
    if on {
        std::fs::create_dir_all(f.parent().unwrap())?;
        std::fs::write(&f, desktop_entry(exe, "--tray") + "X-GNOME-Autostart-enabled=true\n")?;
    } else {
        let _ = std::fs::remove_file(&f);
    }
    Ok(())
}

/// Registers TwinTunnel for magnet links and .torrent files and makes it the handler.
#[cfg(not(windows))]
pub fn make_default(exe: &Path) -> Result<()> {
    let h = home_dir().ok_or_else(|| anyhow::anyhow!("no home folder"))?;
    let dir = h.join(".local/share/applications");
    std::fs::create_dir_all(&dir)?;
    let entry = desktop_entry(exe, "%U") + &format!("MimeType={};\n", MIMES.join(";"));
    std::fs::write(dir.join("twintunnel.desktop"), entry)?;
    let _ = std::process::Command::new("update-desktop-database").arg(&dir).output();
    for m in MIMES {
        let _ = std::process::Command::new("xdg-mime").args(["default", "twintunnel.desktop", m]).output();
    }
    Ok(())
}

/// Whether clicking a magnet link and opening a .torrent file both reach this app.
#[cfg(not(windows))]
pub fn is_default() -> Result<bool> {
    let q = |m: &str| -> Result<bool> {
        let o = std::process::Command::new("xdg-mime").args(["query", "default", m]).output()?;
        anyhow::ensure!(o.status.success(), "couldn't check the default app for {m}");
        Ok(String::from_utf8_lossy(&o.stdout).trim() == "twintunnel.desktop")
    };
    Ok(q("x-scheme-handler/magnet")? && q("application/x-bittorrent")?)
}
