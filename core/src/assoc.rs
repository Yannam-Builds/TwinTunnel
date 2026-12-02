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
    use anyhow::bail;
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
            bail!("couldn't write HKCU\\{key} (error {rc})");
        }
        Ok(())
    }

    pub fn get(root: HKEY, key: &str, name: Option<&str>) -> Option<String> {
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
        if rc != 0 {
            return None;
        }
        let n = (len as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..n]))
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

/// Registers TwinTunnel for magnet links and .torrent files and makes it the handler.
#[cfg(windows)]
pub fn make_default(exe: &Path) -> Result<()> {
    use imp::set;
    let exe = exe.to_string_lossy();
    let cmd = format!("\"{exe}\" \"%1\"");
    let icon = format!("\"{exe}\",0");
    let c = "Software\\Classes";
    for (progid, desc) in [(PROGID_FILE, "Torrent file"), (PROGID_MAGNET, "Magnet link")] {
        set(&format!("{c}\\{progid}"), None, desc)?;
        set(&format!("{c}\\{progid}\\DefaultIcon"), None, &icon)?;
        set(&format!("{c}\\{progid}\\shell\\open\\command"), None, &cmd)?;
    }
    set(&format!("{c}\\{PROGID_MAGNET}"), Some("URL Protocol"), "")?;
    set(&format!("{c}\\.torrent"), None, PROGID_FILE)?;
    set(&format!("{c}\\.torrent"), Some("Content Type"), "application/x-bittorrent")?;
    set(&format!("{c}\\.torrent\\OpenWithProgids"), Some(PROGID_FILE), "")?;
    set(&format!("{c}\\magnet"), None, "URL:Magnet link")?;
    set(&format!("{c}\\magnet"), Some("URL Protocol"), "")?;
    set(&format!("{c}\\magnet\\DefaultIcon"), None, &icon)?;
    set(&format!("{c}\\magnet\\shell\\open\\command"), None, &cmd)?;
    // twintunnel://open: how the browser extension starts the app
    set(&format!("{c}\\twintunnel"), None, "URL:TwinTunnel")?;
    set(&format!("{c}\\twintunnel"), Some("URL Protocol"), "")?;
    set(&format!("{c}\\twintunnel\\DefaultIcon"), None, &icon)?;
    set(&format!("{c}\\twintunnel\\shell\\open\\command"), None, &cmd)?;
    let cap = "Software\\TwinTunnel\\Capabilities";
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
pub fn is_default() -> bool {
    let me = std::env::current_exe().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mine = |cmd: Option<String>| cmd.map(|c| c.to_lowercase().contains(&me)).unwrap_or(false);
    let picked = |key: &str| imp::get(imp::hkcu(), key, Some("ProgId"));
    let magnet = match picked("Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\magnet\\UserChoice") {
        Some(p) => p == PROGID_MAGNET,
        None => mine(imp::get(imp::hkcr(), "magnet\\shell\\open\\command", None)),
    };
    let file = match picked("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.torrent\\UserChoice") {
        Some(p) => p == PROGID_FILE,
        None => imp::get(imp::hkcr(), ".torrent", None).as_deref() == Some(PROGID_FILE),
    };
    magnet && file
}

#[cfg(windows)]
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

/// Starting with Windows without administrator rights: a per-user Run entry that opens the tray.
#[cfg(windows)]
pub fn run_at_signin() -> bool {
    imp::get(imp::hkcu(), RUN_KEY, Some("TwinTunnel")).is_some()
}

#[cfg(windows)]
pub fn set_run_at_signin(exe: &Path, on: bool) -> Result<()> {
    use windows_sys::Win32::System::Registry::*;
    if on {
        return imp::set(RUN_KEY, Some("TwinTunnel"), &format!("\"{}\" --tray", exe.to_string_lossy()));
    }
    let k: Vec<u16> = RUN_KEY.encode_utf16().chain(std::iter::once(0)).collect();
    let n: Vec<u16> = "TwinTunnel".encode_utf16().chain(std::iter::once(0)).collect();
    // not there is fine
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr()) };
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
pub fn run_at_signin() -> bool {
    home_dir().map(|h| h.join(".config/autostart/twintunnel.desktop").exists()).unwrap_or(false)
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
pub fn is_default() -> bool {
    let q = |m: &str| {
        std::process::Command::new("xdg-mime")
            .args(["query", "default", m])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "twintunnel.desktop")
            .unwrap_or(false)
    };
    q("x-scheme-handler/magnet") && q("application/x-bittorrent")
}
