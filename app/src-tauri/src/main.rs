// No console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod desktop_open;
mod usenet;
mod log_file;
#[cfg(windows)]
mod taskbar;
#[cfg(all(windows, feature = "native-ui"))]
mod native;
#[cfg(all(windows, feature = "native-ui"))]
#[path = "../../native/src/locale.rs"]
mod locale;
#[cfg(all(windows, feature = "native-ui"))]
#[path = "../../native/src/model.rs"]
#[allow(dead_code)] // The shared model also contains the standalone preview fixtures.
mod model;
#[cfg(all(windows, feature = "native-ui"))]
#[path = "../../native/src/pages.rs"]
mod pages;
#[cfg(all(windows, feature = "native-ui"))]
#[path = "../../native/src/shell_demo.rs"]
#[allow(dead_code)] // Used only by the standalone preview model.
mod shell_demo;
#[cfg(all(windows, feature = "native-ui"))]
#[path = "../../native/src/shell_pages.rs"]
mod shell_pages;
#[cfg(all(windows, feature = "native-ui"))]
#[path = "../../native/src/transfers.rs"]
mod transfers;
#[cfg(all(windows, feature = "native-ui"))]
#[path = "../../native/src/ui.rs"]
mod ui;

use serde_json::Value;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use ttcore::api::App;
use tauri_plugin_dialog::DialogExt;
#[cfg(not(windows))]
use tauri_plugin_notification::NotificationExt;
use std::path::PathBuf;

struct Core(Arc<App>);

#[derive(Default)]
struct Replacing(AtomicBool);

fn replacing(app: &AppHandle) -> bool {
    app.state::<Replacing>().0.load(Ordering::Acquire)
}

fn mark_replacing(app: &AppHandle) {
    app.state::<Replacing>().0.store(true, Ordering::Release);
}

const RESTART_REQUIRED: &str = "Restart TwinTunnel to load the restored settings";

impl Core {
    fn restart_required(&self) -> bool {
        self.0.engine.frozen.load(Ordering::SeqCst)
    }

    async fn ready(&self) -> Result<tokio::sync::RwLockReadGuard<'_, ()>, String> {
        let guard = self.0.engine.restore_lock.read().await;
        if self.restart_required() { return Err(RESTART_REQUIRED.into()); }
        Ok(guard)
    }
}

/// Magnet links and .torrent files, kept until the UI finishes each one.
#[derive(Default)]
struct Opens(
    std::sync::Mutex<VecDeque<OpenRequest>>,
    tokio::sync::Notify,
    #[cfg(all(windows, feature = "native-ui"))] std::sync::Mutex<VecDeque<String>>,
);

#[derive(Default)]
struct PairPrompt(std::sync::Mutex<Option<(ttcore::bridge::PairApproval, Frontend)>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Frontend {
    Web,
    #[cfg(all(windows, feature = "native-ui"))]
    Native,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenOwner {
    Web,
    #[cfg(all(windows, feature = "native-ui"))]
    Native(u64),
}

#[derive(Clone, Copy)]
struct OpenClaim {
    owner: OpenOwner,
    submitting: bool,
}

const MAX_OPENS: usize = 64;
const MAX_OPEN_BYTES: usize = 32 * 1024 * 1024;
const MAX_INBOX_BYTES: usize = 256 * 1024;
const OPEN_QUEUE_FULL: &str = "Too many pending links and torrent files. Finish the open requests and try again.";

struct OpenRequest {
    id: u64,
    source: String,
    _temporary: Option<ttcore::bridge::IncomingTorrent>,
    bytes: usize,
    claim: Option<OpenClaim>,
}

impl OpenRequest {
    fn new(source: String, temporary: Option<ttcore::bridge::IncomingTorrent>) -> Self {
        let bytes = source.len() + temporary.as_ref().map_or(0, |f| f.bytes());
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { id: NEXT.fetch_add(1, Ordering::Relaxed), source, _temporary: temporary, bytes, claim: None }
    }
}

/// Magnet links and .torrent paths among a launch's arguments.
fn openable(args: &[String]) -> Vec<String> {
    args.iter()
        .skip(1)
        // Linux file managers pass file:///path/to/x.torrent
        .map(|a| match a.strip_prefix("file://") {
            Some(p) => p.replace("%20", " "),
            None => a.clone(),
        })
        .filter(|a| a.starts_with("magnet:") || a.to_lowercase().ends_with(".torrent"))
        .collect()
}

impl Opens {
    fn push(&self, requests: Vec<OpenRequest>) -> Result<(), &'static str> {
        let mut queue = self.0.lock().unwrap();
        if queue.len() + requests.len() > MAX_OPENS
            || queue.iter().chain(&requests).map(|item| item.bytes).sum::<usize>() > MAX_OPEN_BYTES
        {
            return Err(OPEN_QUEUE_FULL);
        }
        queue.extend(requests);
        drop(queue);
        self.1.notify_one();
        Ok(())
    }

    fn admit_inbox(&self, pending: &mut VecDeque<OpenRequest>) -> bool {
        let mut queue = self.0.lock().unwrap();
        let mut bytes = queue.iter().map(|item| item.bytes).sum::<usize>();
        let mut added = false;
        while let Some(item) = pending.front() {
            if queue.len() == MAX_OPENS || bytes + item.bytes > MAX_OPEN_BYTES { break; }
            bytes += item.bytes;
            queue.push_back(pending.pop_front().unwrap());
            added = true;
        }
        drop(queue);
        if added { self.1.notify_one(); }
        added
    }

    fn claim(&self, owner: OpenOwner, allow_new: bool) -> Option<(u64, String)> {
        let mut queue = self.0.lock().unwrap();
        let front = queue.front_mut()?;
        match front.claim {
            Some(claim) if claim.owner == owner && !claim.submitting => {}
            None if allow_new => front.claim = Some(OpenClaim { owner, submitting: false }),
            _ => return None,
        }
        Some((front.id, front.source.clone()))
    }

    fn start_web_submission(&self, command: &str, args: &Value) -> Result<Option<u64>, &'static str> {
        if args["chooseFiles"] != true { return Ok(None); }
        let source = match command {
            "add_download" => args["source"].as_str(),
            "add_torrent_path" => args["path"].as_str(),
            _ => None,
        };
        let Some(source) = source else { return Ok(None); };
        let mut queue = self.0.lock().unwrap();
        let Some(front) = queue.front_mut().filter(|front| front.source == source) else { return Ok(None); };
        match front.claim {
            None | Some(OpenClaim { owner: OpenOwner::Web, submitting: false }) => {
                front.claim = Some(OpenClaim { owner: OpenOwner::Web, submitting: true });
                Ok(Some(front.id))
            }
            _ => Err("This incoming torrent is already being opened."),
        }
    }

    fn finish(&self, owner: OpenOwner, id: u64) -> bool {
        let mut queue = self.0.lock().unwrap();
        if !queue.front().is_some_and(|item| item.id == id && item.claim.is_some_and(|claim| claim.owner == owner)) {
            return false;
        }
        let item = queue.pop_front();
        drop(queue);
        drop(item);
        self.1.notify_one();
        true
    }

    fn release(&self, owner: OpenOwner) -> bool {
        let mut queue = self.0.lock().unwrap();
        let Some(front) = queue.front_mut().filter(|front| {
            front.claim.is_some_and(|claim| claim.owner == owner && !claim.submitting)
        }) else { return false; };
        front.claim = None;
        drop(queue);
        self.1.notify_one();
        true
    }

    fn take_waiting_torrents(&self) -> Vec<OpenRequest> {
        let mut queue = self.0.lock().unwrap();
        let mut taken = Vec::new();
        let mut submitting = VecDeque::new();
        for item in queue.drain(..) {
            if item.claim.is_some_and(|claim| claim.submitting) {
                submitting.push_back(item);
            } else if item._temporary.is_some() {
                taken.push(item);
            }
        }
        *queue = submitting;
        taken
    }

    #[cfg(all(windows, feature = "native-ui"))]
    fn start_native_submission(&self, owner: OpenOwner, id: u64) -> bool {
        let mut queue = self.0.lock().unwrap();
        let Some(claim) = queue.front_mut().filter(|item| item.id == id)
            .and_then(|item| item.claim.as_mut()).filter(|claim| claim.owner == owner && !claim.submitting)
            else { return false; };
        claim.submitting = true;
        true
    }

    #[cfg(all(windows, feature = "native-ui"))]
    fn ready_files(&self) -> Vec<String> {
        self.2.lock().unwrap().iter().cloned().collect()
    }

    #[cfg(all(windows, feature = "native-ui"))]
    fn file_ready(&self, id: String) {
        let mut files = self.2.lock().unwrap();
        if files.contains(&id) { return; }
        if files.len() == MAX_OPENS { files.pop_front(); }
        files.push_back(id);
    }

    #[cfg(all(windows, feature = "native-ui"))]
    fn finish_file_prompt(&self, id: &str) {
        self.2.lock().unwrap().retain(|item| item != id);
    }
}

#[tauri::command]
fn next_open(core: tauri::State<'_, Core>, opens: tauri::State<'_, Opens>) -> Option<Value> {
    if core.restart_required() { return None; }
    opens.claim(OpenOwner::Web, preferred_frontend() == Frontend::Web)
        .map(|(id, source)| serde_json::json!({ "id": id, "source": source }))
}

#[tauri::command]
fn finish_open(opens: tauri::State<'_, Opens>, id: u64) {
    opens.finish(OpenOwner::Web, id);
}

impl PairPrompt {
    fn pending(&self, frontend: Frontend) -> Option<ttcore::bridge::PairApproval> {
        self.0.lock().unwrap().as_ref().filter(|(pair, owner)| *owner == frontend && pair.pending())
            .map(|(pair, _)| pair.clone())
    }

    fn decide(&self, frontend: Frontend, id: &str, approved: bool) {
        let mut pending = self.0.lock().unwrap();
        if pending.as_ref().is_some_and(|(pair, owner)| *owner == frontend && pair.id() == id) {
            if let Some((pair, _)) = pending.take() {
                pair.decide(approved);
            }
        }
    }
}

#[tauri::command]
fn next_pairing(core: tauri::State<'_, Core>, prompt: tauri::State<'_, PairPrompt>) -> Option<Value> {
    if core.restart_required() { return None; }
    prompt.pending(Frontend::Web).map(|pair| {
        serde_json::json!({ "id": pair.id(), "code": pair.code(), "expiresIn": pair.remaining_ms() })
    })
}

#[tauri::command]
fn finish_pairing(core: tauri::State<'_, Core>, prompt: tauri::State<'_, PairPrompt>, id: String, approved: bool) {
    prompt.decide(Frontend::Web, &id, approved && !core.restart_required());
}

/// The one command the UI uses for everything (see ttcore::api).
#[tauri::command]
async fn call(app: AppHandle, core: tauri::State<'_, Core>, opens: tauri::State<'_, Opens>, cmd: String, args: Value) -> Result<Value, String> {
    let opening = (!core.restart_required()).then(|| opens.start_web_submission(&cmd, &args)).transpose()?.flatten();
    let t = std::time::Instant::now();
    let r = core.0.call(&cmd, args).await.map_err(|e| format!("{e:#}"));
    if let Some(id) = opening {
        if core.restart_required() && r.is_err() {
            // The browser keeps the queue intact when a settings restore is taking effect.
            if let Some(item) = opens.0.lock().unwrap().front_mut().filter(|item| item.id == id) {
                item.claim = None;
            }
            opens.1.notify_one();
        } else {
            opens.finish(OpenOwner::Web, id);
        }
    }
    if r.is_ok() { note_tray_change(&app, &cmd); }
    // what the window asks for every second should never take this long
    if t.elapsed().as_millis() > 200 && matches!(cmd.as_str(), "state" | "torrent_detail" | "pause_download" | "set_file_priority") {
        tracing::warn!(target: "ttcore::stall", "{cmd} took {} ms", t.elapsed().as_millis());
    }
    r
}

#[cfg(windows)]
fn mpv_path() -> Option<PathBuf> {
    [
        ("LOCALAPPDATA", "Microsoft/WinGet/Links/mpv.exe"),
        ("LOCALAPPDATA", "Programs/mpv/mpv.exe"),
        ("ProgramFiles", "mpv/mpv.exe"),
        ("ProgramFiles", "mpv/mpv.com"),
        ("ProgramFiles(x86)", "mpv/mpv.exe"),
    ].into_iter().filter_map(|(base, suffix)| std::env::var_os(base).map(|p| PathBuf::from(p).join(suffix)))
        .find(|path| path.is_file())
}

#[tauri::command]
async fn set_mpv(core: tauri::State<'_, Core>, on: bool) -> Result<(), String> {
    drop(core.ready().await?);
    #[cfg(windows)]
    if on && mpv_path().is_none() {
        let winget = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
            .ok_or("Cannot find Windows Package Manager")?.join("Microsoft/WindowsApps/winget.exe");
        let args = ["install", "--id", "shinchiro.mpv", "--exact", "--source", "winget", "--accept-source-agreements", "--accept-package-agreements"];
        if ttcore::elevate::is_admin() {
            tokio::task::spawn_blocking(move || {
                let args: Vec<&std::ffi::OsStr> = args.iter().map(|arg| std::ffi::OsStr::new(*arg)).collect();
                ttcore::elevate::start_as_desktop_user(&winget, &args, Some(300_000))
            }).await.map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))?;
        } else {
            let mut child = tokio::process::Command::new(winget).args(args).kill_on_drop(true).spawn().map_err(|e| e.to_string())?;
            let status = tokio::time::timeout(std::time::Duration::from_secs(300), child.wait()).await
                .map_err(|_| "mpv installation timed out")?.map_err(|e| e.to_string())?;
            if !status.success() { return Err("mpv installation did not finish".into()); }
        }
        if mpv_path().is_none() { return Err("Couldn't find mpv after installation".into()); }
    }
    #[cfg(not(windows))]
    if on { return Err("Automatic mpv installation is available on Windows".into()); }
    let _guard = core.ready().await?;
    core.0.engine.update_settings(|settings| settings.use_mpv = on).map_err(|error| error.to_string())
}

#[tauri::command]
async fn play_media(core: tauri::State<'_, Core>, id: String, selected: Option<String>) -> Result<(), String> {
    let _guard = core.ready().await?;
    if !core.0.engine.settings().use_mpv { return Err("Enable mpv in Settings first".into()); }
    if core.0.downloads.completed(&id).is_none() { return Err("Wait for the download to finish".into()); }
    let path = core.0.downloads.path_of(&id).map_err(|error| error.to_string())?;
    let path = if let Some(selected) = selected {
        let root = path.canonicalize().map_err(|error| error.to_string())?;
        let file = PathBuf::from(selected).canonicalize().map_err(|error| error.to_string())?;
        if !root.is_dir() || !file.starts_with(&root) { return Err("Choose media from this download’s folder".into()); }
        file
    } else { path };
    if !path.is_file() || !path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext|
        matches!(ext.to_ascii_lowercase().as_str(), "mkv" | "mp4" | "webm" | "mov" | "avi" | "m4v" | "mp3" | "flac" | "ogg" | "wav" | "m4a"))
    { return Err("This download is not a supported audio or video file".into()); }
    #[cfg(windows)]
    {
        let exe = mpv_path().ok_or("Could not locate mpv. Check the Windows installation")?;
        if ttcore::elevate::is_admin() {
            ttcore::elevate::start_as_desktop_user(&exe, &["--no-config".as_ref(), "--".as_ref(), path.as_os_str()], None)
                .map_err(|e| format!("{e:#}"))?;
        } else {
            std::process::Command::new(exe).arg("--no-config").arg("--").arg(path).spawn().map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    #[cfg(not(windows))]
    Err("mpv playback is available on Windows".into())
}

#[cfg(windows)]
fn keep_awake() {
    #[link(name = "kernel32")]
    extern "system" { fn SetThreadExecutionState(flags: u32) -> u32; }
    // A one-shot idle timer reset. No persistent thread state to clear.
    unsafe { SetThreadExecutionState(1); }
}

#[tauri::command]
fn report_ui_startup(stage: String, kind: Option<String>, code: Option<String>, line: Option<u32>, asset: Option<String>) {
    const STAGES: [&str; 4] = ["document", "rendered", "asset-error", "script-error"];
    if STAGES.contains(&stage.as_str()) {
        let kind = kind.as_deref().filter(|kind| matches!(*kind, "TypeError" | "ReferenceError" | "SyntaxError" | "Error" | "SCRIPT" | "LINK"));
        let asset = asset.as_deref().filter(|name| name.len() < 80 && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)));
        let code = code.as_deref().filter(|code| matches!(*code, "html-token" | "duplicate" | "invalid-token" | "import" | "json" | "unexpected" | "other"));
        tracing::info!(target: "ttcore::desktop_ui", %stage, ?kind, ?code, ?line, ?asset, "desktop UI");
    }
}

/// Restarts with administrator rights. The new copy waits for this one to save and exit.
#[tauri::command]
async fn elevate(app: AppHandle, core: tauri::State<'_, Core>, whole_pc: Option<bool>) -> Result<(), String> {
    let guard = core.ready().await?;
    let opted_out = core.0.engine.settings().admin_opt_out;
    drop(guard);
    let started = tauri::async_runtime::spawn_blocking(move || {
        if opted_out {
            ttcore::elevate::relaunch_as_admin("--elevated").map(|_| false)
        } else {
            ttcore::elevate::run_task().map(|_| true)
                .or_else(|_| ttcore::elevate::relaunch_as_admin("--elevated --setup-task").map(|_| false))
        }
    }).await.map_err(|e| e.to_string())?;
    let via_task = started.map_err(|e| format!("{e:#}"))?;
    if whole_pc == Some(true) {
        core.0.engine.set_system_wide_pref(true).map_err(|e| format!("{e:#}"))?;
    }
    mark_replacing(&app);
    if via_task && send_inbox(&data_dir(), true, &[]).is_err() {
        inbox_error("TwinTunnel will restart in the tray. Open it from the tray icon.");
    }
    app.exit(0);
    Ok(())
}

/// Starts a fresh copy (it waits for this one to close) and closes this one. Used after
/// restoring settings from a backup.
#[tauri::command]
async fn restart(app: AppHandle, core: tauri::State<'_, Core>) -> Result<(), String> {
    let _guard = core.0.engine.restore_lock.write().await;
    if !core.restart_required() { return Ok(()); }
    let exe = std::env::current_exe().map_err(|e| format!("Could not find TwinTunnel: {e}"))?;
    let mut command = std::process::Command::new(exe);
    command.arg("--restart");
    #[cfg(windows)]
    if !ttcore::elevate::is_admin() { command.arg("--no-admin"); }
    command.spawn().map_err(|e| format!("Could not restart TwinTunnel: {e}"))?;
    mark_replacing(&app);
    app.exit(0);
    Ok(())
}

/// The same data folder for early startup and the running app.
fn data_dir() -> std::path::PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|path| path.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("app.twintunnel")
}

/// Holds the data folder for this copy alone, so two copies can never run (and overwrite each
/// other's settings). Waits up to `wait` for a copy that is closing.
fn lock_data(dir: &std::path::Path, wait: std::time::Duration) -> Option<std::fs::File> {
    let _ = std::fs::create_dir_all(dir);
    let until = std::time::Instant::now() + wait;
    loop {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            o.share_mode(0);
        }
        if let Ok(file) = o.open(dir.join("instance.lock")) {
            #[cfg(windows)]
            return Some(file);
            #[cfg(not(windows))]
            if file.try_lock().is_ok() { return Some(file); }
        }
        if std::time::Instant::now() >= until { return None; }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

#[cfg(all(test, not(windows)))]
#[test]
fn data_lock_excludes_a_second_writer() {
    use std::time::Duration;
    let dir = std::env::temp_dir().join(format!("tt-data-lock-test-{}", std::process::id()));
    let first = lock_data(&dir, Duration::ZERO).unwrap();
    assert!(lock_data(&dir, Duration::ZERO).is_none());
    drop(first);
    assert!(lock_data(&dir, Duration::ZERO).is_some());
    std::fs::remove_file(dir.join("instance.lock")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

/// Hands work to the copy that's running. A file works across the admin boundary, where window
/// messages from a normal program to an administrator one are blocked by Windows.
fn send_inbox(dir: &std::path::Path, show: bool, opens: &[String]) -> std::io::Result<()> {
    use std::io::Write;
    let mut text = if show { String::from("show\n") } else { String::new() };
    for o in opens {
        if o.len() > MAX_INBOX_BYTES || o.contains(['\n', '\r']) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "Invalid link or file path"));
        }
        text.push_str("open ");
        text.push_str(o);
        text.push('\n');
    }
    if text.is_empty() { return Ok(()); }
    if text.len() > MAX_INBOX_BYTES {
        return Err(std::io::Error::other(OPEN_QUEUE_FULL));
    }
    std::fs::create_dir_all(dir)?;
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    let path = dir.join("inbox.txt");
    let mut file = {
        let mut retries = 0;
        loop {
            match options.open(&path) {
                Ok(file) => break file,
                Err(e) if cfg!(windows) && e.raw_os_error() == Some(32) && retries < 20 => {
                    retries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => return Err(e),
            }
        }
    };
    if file.metadata()?.len().saturating_add(text.len() as u64) > MAX_INBOX_BYTES as u64 {
        return Err(std::io::Error::other(OPEN_QUEUE_FULL));
    }
    file.write_all(text.as_bytes())
}

#[cfg(windows)]
fn message(text: &str, error: bool) {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(owner: isize, text: *const u16, title: *const u16, flags: u32) -> i32;
    }
    let text: Vec<_> = text.encode_utf16().chain([0]).collect();
    let title: Vec<_> = "TwinTunnel".encode_utf16().chain([0]).collect();
    let icon = if error { 0x10 } else { 0x40 };
    unsafe { MessageBoxW(0, text.as_ptr(), title.as_ptr(), 0x10000 | icon); }
}

fn inbox_error(text: &str) {
    #[cfg(windows)]
    message(text, true);
    #[cfg(not(windows))]
    eprintln!("{text}");
}

fn report_error(app: &AppHandle, text: impl Into<String>) {
    use tauri_plugin_dialog::MessageDialogKind;
    app.dialog().message(text).title("TwinTunnel").kind(MessageDialogKind::Error).show(|_| {});
}

fn read_inbox(dir: &std::path::Path) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind, Read};
    let inbox = dir.join("inbox.txt");
    let taken = dir.join("inbox.taking");
    if !taken.try_exists()? { std::fs::rename(&inbox, &taken)?; }
    let mut bytes = Vec::new();
    if std::fs::symlink_metadata(&taken)?.is_file() {
        std::fs::File::open(&taken)?.take(MAX_INBOX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    }
    let text = String::from_utf8(bytes).ok().filter(|text| {
        text.len() <= MAX_INBOX_BYTES && text.ends_with('\n') && text.lines().all(|line| {
            matches!(line, "show" | "quit") || line.strip_prefix("open ").is_some_and(|o| {
                o.starts_with("magnet:") || o.to_ascii_lowercase().ends_with(".torrent")
            })
        })
    });
    let Some(text) = text else {
        let bad = dir.join("inbox.bad");
        if let Err(e) = std::fs::rename(&taken, &bad) {
            if !bad.is_dir() && !taken.is_dir() { return Err(e); }
            static NEXT_BAD: AtomicU64 = AtomicU64::new(0);
            let name = format!("inbox.bad-{}-{}", std::process::id(), NEXT_BAD.fetch_add(1, Ordering::Relaxed));
            std::fs::rename(&taken, dir.join(name))?;
        }
        return Err(Error::new(ErrorKind::InvalidData, "Invalid TwinTunnel inbox was set aside"));
    };
    Ok(text)
}

#[cfg(test)]
#[test]
fn inbox_recovers_after_a_damaged_claim() {
    let dir = std::env::temp_dir().join(format!("tt-inbox-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let taken = dir.join("inbox.taking");
    std::fs::write(&taken, [0xff]).unwrap();
    send_inbox(&dir, false, &["second.torrent".into()]).unwrap();
    assert_eq!(read_inbox(&dir).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(std::fs::read(dir.join("inbox.bad")).unwrap(), [0xff]);
    assert_eq!(read_inbox(&dir).unwrap(), "open second.torrent\n");
    std::fs::remove_file(&taken).unwrap();
    std::fs::File::create(&taken).unwrap().set_len(MAX_INBOX_BYTES as u64 + 1).unwrap();
    assert_eq!(read_inbox(&dir).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    assert!(!taken.exists());
    std::fs::remove_file(dir.join("inbox.bad")).unwrap();
    std::fs::remove_dir(&dir).unwrap();
}

#[cfg(test)]
#[test]
fn logs_rotate_while_the_writer_is_open() {
    use std::io::Write;
    let dir = std::env::temp_dir().join(format!("tt-log-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("current.log");
    let old = dir.join("old.log");
    let mut log = log_file::LogFile::open(path.clone(), old.clone(), 5).unwrap();
    log.write_all(b"first").unwrap();
    log.write_all(b"next").unwrap();
    log.write_all(b"last").unwrap();
    drop(log);
    assert_eq!(std::fs::read(&old).unwrap(), b"next");
    assert_eq!(std::fs::read(&path).unwrap(), b"last");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(old).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[cfg(test)]
#[test]
fn pending_opens_reject_excess_without_dropping_the_front() {
    let opens = Opens::default();
    opens.push((0..MAX_OPENS).map(|n| OpenRequest::new(format!("{n}.torrent"), None)).collect()).unwrap();
    assert!(opens.push(vec![OpenRequest::new("extra.torrent".into(), None)]).is_err());
    let mut queue = opens.0.lock().unwrap();
    assert_eq!(queue.pop_front().unwrap().source, "0.torrent");
    drop(queue);
    let mut item = OpenRequest::new("large.torrent".into(), None);
    item.bytes = MAX_OPEN_BYTES;
    assert!(opens.push(vec![item]).is_err());
}

#[cfg(test)]
#[test]
fn inbox_admits_the_batch_over_multiple_drains() {
    let opens = Opens::default();
    opens.push((0..MAX_OPENS - 1).map(|_| OpenRequest::new("earlier.torrent".into(), None)).collect()).unwrap();
    let mut pending = ["first.torrent", "second.torrent"].map(|s| OpenRequest::new(s.into(), None)).into_iter().collect();
    assert!(opens.admit_inbox(&mut pending));
    assert_eq!(opens.0.lock().unwrap().back().unwrap().source, "first.torrent");
    assert!(!opens.admit_inbox(&mut pending));
    opens.0.lock().unwrap().pop_front();
    assert!(opens.admit_inbox(&mut pending));
    assert_eq!(opens.0.lock().unwrap().back().unwrap().source, "second.torrent");
    assert!(pending.is_empty());
}

#[cfg(all(test, windows, feature = "native-ui"))]
#[test]
fn external_items_have_one_owner_and_unsubmitted_items_can_change_frontend() {
    let opens = Opens::default();
    let item = OpenRequest::new("synthetic.torrent".into(), None);
    let id = item.id;
    opens.push(vec![item]).unwrap();

    assert!(opens.claim(OpenOwner::Web, false).is_none());
    let native = OpenOwner::Native(42);
    assert_eq!(opens.claim(native, true).unwrap().0, id);
    assert!(opens.claim(OpenOwner::Web, true).is_none());
    assert!(!opens.finish(OpenOwner::Web, id));
    assert!(opens.release(native));

    assert_eq!(opens.claim(OpenOwner::Web, true).unwrap().0, id);
    let args = serde_json::json!({"path":"synthetic.torrent","chooseFiles":true});
    assert_eq!(opens.start_web_submission("add_torrent_path", &args).unwrap(), Some(id));
    assert!(opens.start_web_submission("add_torrent_path", &args).is_err());
    assert!(!opens.release(OpenOwner::Web));
    assert!(opens.claim(native, true).is_none());
    assert!(opens.finish(OpenOwner::Web, id));
    assert!(!opens.finish(OpenOwner::Web, id));
}

#[cfg(all(test, windows, feature = "native-ui"))]
#[test]
fn native_file_picker_acknowledgement_is_single_use_and_ordered() {
    let opens = Opens::default();
    opens.file_ready("first".into());
    opens.file_ready("second".into());
    opens.file_ready("first".into());
    assert_eq!(opens.ready_files(), ["first", "second"]);
    opens.finish_file_prompt("first");
    opens.finish_file_prompt("first");
    assert_eq!(opens.ready_files(), ["second"]);
}

/// Reads what other launches (and the installer) asked for.
fn watch_inbox(app: AppHandle, dir: std::path::PathBuf) {
    std::thread::spawn(move || {
        let mut claimed: Option<VecDeque<OpenRequest>> = None;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(400));
            if replacing(&app) { return; }
            let quit = dir.join("installer.quit");
            if let Ok(meta) = quit.metadata() {
                if std::fs::remove_file(quit).is_ok() && meta.modified().ok().and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age < std::time::Duration::from_secs(12))
                {
                    mark_replacing(&app);
                    app.exit(0);
                    return;
                }
            }
            if claimed.is_none() {
                let text = match read_inbox(&dir) {
                    Ok(text) => text,
                    Err(e) => {
                        if e.kind() == std::io::ErrorKind::InvalidData { tracing::warn!("{e}"); }
                        continue;
                    }
                };
                if text.lines().any(|line| line == "show") { show_preferred(&app); }
                claimed = Some(text.lines().filter_map(|line| line.strip_prefix("open "))
                    .map(|source| OpenRequest::new(source.to_owned(), None)).collect());
            }
            let pending = claimed.as_mut().unwrap();
            if app.state::<Opens>().admit_inbox(pending) {
                notify_open(&app);
            }
            if pending.is_empty() {
                match std::fs::remove_file(dir.join("inbox.taking")) {
                    Ok(()) => claimed = None,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => claimed = None,
                    Err(_) => {}
                }
            }
        }
    });
}

/// The window, made when it's first needed. Closing it to the tray destroys it again, so the
/// WebView (its own browser processes, typically 100+ MB) only exists while the window is open.
fn window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(w) = app.get_webview_window("main") {
        return Some(w);
    }
    match tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html?ui=steady-status-1".into()))
        .title("TwinTunnel")
        .inner_size(1240.0, 820.0)
        .min_inner_size(980.0, 640.0)
        .center()
        .background_color(tauri::window::Color(9, 9, 11, 255))
        .decorations(false)
        .shadow(true)
        .visible(false)
        // its own drop handling replaces the page's, so rows couldn't be dragged
        .disable_drag_drop_handler()
        .build()
    {
        Ok(w) => {
            #[cfg(windows)]
            if let Ok(hwnd) = w.hwnd() {
                let hwnd = hwnd.0 as usize;
                let _ = app.run_on_main_thread(move || taskbar::attach(hwnd));
            }
            Some(w)
        }
        Err(e) => {
            report_error(app, format!("Could not open the window: {e}"));
            None
        }
    }
}

enum Ask {
    Show(AppHandle),
    /// Free the window if it's still hidden.
    Free(AppHandle),
}

/// Queues something for the one thread that opens and closes the window. A launch asks for it twice
/// at the same moment (the starting program, and the note its launcher left); done side by side,
/// each found no window yet and made its own. It can't be the main thread, which has to keep
/// running while a WebView is made.
fn ask_window(ask: Ask) {
    static SHOW_PENDING: AtomicBool = AtomicBool::new(false);
    static FREE_PENDING: AtomicBool = AtomicBool::new(false);
    static QUEUE: std::sync::OnceLock<std::sync::mpsc::SyncSender<Ask>> = std::sync::OnceLock::new();
    let pending = match &ask { Ask::Show(_) => &SHOW_PENDING, Ask::Free(_) => &FREE_PENDING };
    if pending.swap(true, Ordering::AcqRel) { return; }
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Ask>(2);
        std::thread::spawn(move || {
            for ask in rx {
                match ask {
                    Ask::Show(app) => {
                        SHOW_PENDING.store(false, Ordering::Release);
                        if let Some(w) = window(&app) {
                            if let Err(e) = w.show() {
                                report_error(&app, format!("Could not show the window: {e}"));
                                continue;
                            }
                            if let Err(e) = w.unminimize().and_then(|_| w.set_focus()) {
                                report_error(&app, format!("Could not bring the window to the front: {e}"));
                            }
                            // the page refreshes right away and starts polling again
                            let _ = w.emit("visible", true);
                        }
                    }
                    Ask::Free(app) => {
                        FREE_PENDING.store(false, Ordering::Release);
                        if let Some(w) = app.get_webview_window("main") {
                            match w.is_visible() {
                                Ok(true) => continue,
                                Ok(false) => {}
                                Err(e) => {
                                    report_error(&app, format!("Could not check whether the window is visible: {e}"));
                                    continue;
                                }
                            }
                            if let Err(e) = w.destroy() {
                                report_error(&app, format!("Could not close the window: {e}"));
                                continue;
                            }
                            // gone for good before the next request looks for it
                            for _ in 0..100 {
                                if app.get_webview_window("main").is_none() {
                                    break;
                                }
                                std::thread::sleep(std::time::Duration::from_millis(20));
                            }
                        }
                    }
                }
            }
        });
        tx
    });
    if queue.try_send(ask).is_err() { pending.store(false, Ordering::Release); }
}

#[cfg(all(windows, feature = "native-ui"))]
static NATIVE_UNAVAILABLE: AtomicBool = AtomicBool::new(false);

fn preferred_frontend() -> Frontend {
    #[cfg(all(windows, feature = "native-ui"))]
    if !NATIVE_UNAVAILABLE.load(Ordering::Acquire) { return Frontend::Native; }
    Frontend::Web
}

fn show_preferred(app: &AppHandle) {
    #[cfg(all(windows, feature = "native-ui"))]
    if preferred_frontend() == Frontend::Native {
        native::show(app);
        return;
    }
    ask_window(Ask::Show(app.clone()));
}

#[cfg(all(windows, feature = "native-ui"))]
fn show_web_after_native_failure(app: &AppHandle, stage: &'static str) {
    if NATIVE_UNAVAILABLE.swap(true, Ordering::AcqRel) { return; }
    tracing::warn!(target: "ttcore::app", stage, "Rust desktop failed to start. Opening the WebView.");
    let prompt = app.state::<PairPrompt>();
    if let Some((_, owner)) = prompt.0.lock().unwrap().as_mut() {
        *owner = Frontend::Web;
    }
    let _ = app.emit("pairing", ());
    let _ = app.emit("opens", ());
    show_preferred(app);
}

fn notify_open(app: &AppHandle) {
    // A previously claimed web item remains with its owner until the submission or picker finishes.
    let _ = app.emit("opens", ());
    show_preferred(app);
}

#[tauri::command]
fn free_hidden_window(app: AppHandle) {
    ask_window(Ask::Free(app));
}

/// What the tray menu shows, to rebuild it only when something changed.
#[derive(PartialEq, Clone)]
struct TrayView {
    nets: Vec<(String, String, bool, bool)>, // id, name, on, capped
    slow: bool,
    #[cfg(windows)]
    show_rates: bool,
}

#[derive(Default)]
struct TrayRefresh(tokio::sync::Notify);

fn note_tray_change(app: &AppHandle, command: &str) {
    if matches!(command, "set_slow_mode" | "add_network" | "warp_network" | "remove_network"
        | "update_network" | "network_preset" | "set_budget" | "reset_budget"
        | "add_network_file" | "add_network_paste")
    {
        app.state::<TrayRefresh>().0.notify_one();
    }
}

fn tray_view(core: &App) -> TrayView {
    let nets = core
        .engine
        .links()
        .iter()
        .map(|l| {
            let (id, name) = {
                let c = l.cfg.read().unwrap();
                (c.id.clone(), c.name.clone())
            };
            (id, name, l.enabled(), l.capped())
        })
        .collect();
    let settings = core.engine.settings();
    TrayView {
        nets,
        slow: settings.slow_mode,
        #[cfg(windows)]
        show_rates: settings.show_tray_rates,
    }
}

/// Open, one switch per network (a network at its data limit shows that and can't be switched
/// from here), Slow mode, Quit.
fn tray_menu(app: &AppHandle, v: &TrayView) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::new(app)?;
    menu.append(&MenuItem::with_id(app, "show", "Open TwinTunnel", true, None::<&str>)?)?;
    if !v.nets.is_empty() {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        for (id, name, on, capped) in &v.nets {
            if *capped {
                menu.append(&MenuItem::with_id(app, format!("cap:{id}"), format!("{name}: data limit reached"), false, None::<&str>)?)?;
            } else {
                menu.append(&CheckMenuItem::with_id(app, format!("net:{id}"), name, true, *on, None::<&str>)?)?;
            }
        }
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(app, "pause-all", "Pause all downloads", true, None::<&str>)?)?;
    menu.append(&MenuItem::with_id(app, "resume-all", "Resume paused downloads", true, None::<&str>)?)?;
    menu.append(&CheckMenuItem::with_id(app, "slow", "Slow mode", true, v.slow, None::<&str>)?)?;
    #[cfg(windows)]
    menu.append(&CheckMenuItem::with_id(app, "tray-rates", "Show speeds in tray tooltip", true, v.show_rates, None::<&str>)?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(app, "quit", "Quit (stops the tunnels)", true, None::<&str>)?)?;
    Ok(menu)
}

#[cfg(windows)]
fn fallback_notification(name: &str) {
    static PENDING: std::sync::Mutex<Option<(usize, String)>> = std::sync::Mutex::new(None);
    {
        let mut pending = PENDING.lock().unwrap();
        if let Some((count, first)) = pending.as_mut() {
            if *count == 0 { *first = name.to_string(); }
            *count = count.saturating_add(1);
            return;
        }
        *pending = Some((1, name.to_string()));
    }
    std::thread::spawn(|| loop {
        let (count, name) = {
            let mut pending = PENDING.lock().unwrap();
            let batch = pending.replace((0, String::new())).unwrap();
            if batch.0 == 0 { *pending = None; return; }
            batch
        };
        let text = if count == 1 { format!("Download complete\n{name}") } else { format!("{count} downloads complete") };
        message(&text, false);
    });
}

fn notify_download(app: &AppHandle, core: &App, id: &str, name: &str) {
    #[cfg(windows)]
    {
        use tauri_winrt_notification::Toast;
        let handle = app.clone();
        let app_id = &app.config().identifier;
        let mut toast = Toast::new(app_id).title("TwinTunnel · Download complete").text1(name);
        if let Ok((file, folder)) = core.downloads.completion_paths(id) {
            if file.is_some() { toast = toast.add_button("Open file", "file"); }
            toast = toast.add_button("Open folder", "folder").on_activated(move |action| {
                let result = match (action.as_deref(), &file) {
                    (Some("file"), Some(path)) => desktop_open::Action::File.run(path.as_os_str()),
                    _ => desktop_open::Action::Folder.run(folder.as_os_str()),
                };
                if let Err(e) = result {
                    report_error(&handle, format!("Could not open the download: {e}"));
                }
                Ok(())
            });
        }
        if toast.show().is_err() {
            fallback_notification(name);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (core, id);
        let _ = app.notification().builder().title("Download complete").body(name).show();
    }
}

#[cfg(windows)]
fn short_rate(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MiB/s", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.0} KiB/s", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B/s")
    }
}

#[cfg(windows)]
#[derive(Default)]
struct TrayIndicators {
    tooltip: Option<String>,
    progress: Vec<taskbar::Indicator>,
}

#[cfg(windows)]
impl TrayIndicators {
    fn update(&mut self, app: &AppHandle, core: &App, show_rates: bool) {
        // Use the tray watcher that already runs every two seconds. With the
        // preference off, it does not read or format network rates.
        let tooltip = if show_rates {
            let (down, up) = core.engine.links().iter().fold((0u64, 0u64), |(down, up), link| {
                (down.saturating_add(link.rx_rate.load(Ordering::Relaxed)),
                 up.saturating_add(link.tx_rate.load(Ordering::Relaxed)))
            });
            format!("TwinTunnel · Down {} · Up {}", short_rate(down), short_rate(up))
        } else {
            "TwinTunnel".to_owned()
        };
        if self.tooltip.as_deref() != Some(tooltip.as_str()) {
            if let Some(tray) = app.tray_by_id("tray") {
                if tray.set_tooltip(Some(&tooltip)).is_ok() { self.tooltip = Some(tooltip); }
            }
        }

        let targets = taskbar::targets();
        self.progress.retain(|indicator| targets.contains(&indicator.target));
        if targets.is_empty() { return; }
        for target in targets {
            if !self.progress.iter().any(|indicator| indicator.target == target) {
                self.progress.push(taskbar::Indicator::new(target));
            }
        }
        let progress = core.downloads.active_progress();
        let now = std::time::Instant::now();
        for indicator in &mut self.progress {
            indicator.update(app, progress, now);
        }
    }
}

/// Keeps the tray menu in step with the networks (checked every two seconds; rebuilt on change).
fn watch_tray(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut last: Option<TrayView> = None;
        #[cfg(windows)]
        let mut indicators = TrayIndicators::default();
        let mut last_event = 0;
        let refresh = app.state::<TrayRefresh>();
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let forced = tokio::select! {
                _ = refresh.0.notified() => true,
                _ = tick.tick() => false,
            };
            let Some(core) = app.try_state::<Core>().map(|c| c.0.clone()) else { continue };
            if forced {
                last = None;
            } else {
                #[cfg(windows)]
                if core.downloads.has_active_download() && core.engine.settings().prevent_sleep { keep_awake(); }
                let events = core.engine.events();
                for event in events.iter().filter(|event| event.id > last_event && event.kind == "download_complete") {
                    if let Some(name) = core.downloads.completed(&event.msg) {
                        notify_download(&app, &core, &event.msg, &name);
                        let _ = app.emit("download-complete", serde_json::json!({ "id": event.msg, "name": name }));
                    }
                }
                last_event = events.iter().map(|event| event.id).max().unwrap_or(last_event);
            }
            let v = tray_view(&core);
            #[cfg(windows)]
            indicators.update(&app, &core, v.show_rates);
            if last.as_ref() == Some(&v) {
                continue;
            }
            if let (Some(tray), Ok(menu)) = (app.tray_by_id("tray"), tray_menu(&app, &v)) {
                if tray.set_menu(Some(menu)).is_ok() { last = Some(v); }
            }
        }
    });
}

fn on_tray_menu(app: &AppHandle, id: &str) {
    if !matches!(id, "show" | "quit") && app.state::<Core>().0.engine.frozen.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    match id {
        "show" => show_preferred(app),
        "quit" => app.exit(0),
        "pause-all" | "resume-all" => {
            let (core, app) = (app.state::<Core>().0.clone(), app.clone());
            let action = if id == "pause-all" { "pause" } else { "resume" };
            tauri::async_runtime::spawn(async move {
                match core.call("all_downloads", serde_json::json!({ "action": action })).await {
                    Ok(result) => {
                        if let Some(failed) = result["failed"].as_array().filter(|f| !f.is_empty()) {
                            let error = failed[0]["error"].as_str().unwrap_or("Unknown error");
                            report_error(&app, format!("Could not {action} {} download(s): {}", failed.len(), ttcore::download::redact(error)));
                        }
                    }
                    Err(e) => report_error(&app, format!("Could not {action} downloads: {}", ttcore::download::redact(&format!("{e:#}")))),
                }
            });
        }
        #[cfg(windows)]
        "tray-rates" => {
            let (core, app) = (app.state::<Core>().0.clone(), app.clone());
            tauri::async_runtime::spawn(async move {
                let _restore = core.engine.restore_lock.read().await;
                if core.engine.frozen.load(Ordering::Acquire) { return; }
                let result = core.engine.update_settings(|s| s.show_tray_rates = !s.show_tray_rates);
                finish_tray_toggle(&app, result.map(|()| Value::Null), "change tray speed display");
            });
        }
        "slow" => {
            let (core, app) = (app.state::<Core>().0.clone(), app.clone());
            tauri::async_runtime::spawn(async move {
                let on = !core.engine.settings().slow_mode;
                let result = core.call("set_slow_mode", serde_json::json!({ "on": on })).await;
                finish_tray_toggle(&app, result, "change Slow mode");
            });
        }
        other => {
            if let Some(net) = other.strip_prefix("net:") {
                let (core, app, net) = (app.state::<Core>().0.clone(), app.clone(), net.to_string());
                tauri::async_runtime::spawn(async move {
                    let on = core.engine.link(&net).map(|l| !l.enabled()).unwrap_or(true);
                    let result = core.call("update_network", serde_json::json!({ "id": net, "enabled": on })).await;
                    finish_tray_toggle(&app, result, "switch the network");
                });
            }
        }
    }
}

fn finish_tray_toggle(app: &AppHandle, result: anyhow::Result<Value>, action: &str) {
    app.state::<TrayRefresh>().0.notify_one();
    if let Err(e) = result {
        report_error(app, format!("Could not {action}: {}", ttcore::download::redact(&format!("{e:#}"))));
    }
}

#[derive(Default)]
struct FolderPicker(tokio::sync::Mutex<()>);

#[tauri::command]
async fn choose_download_folder(app: AppHandle, id: String) -> Result<(), String> {
    let lock = app.state::<FolderPicker>();
    let _picker = lock.0.lock().await;
    let core = app.state::<Core>();
    let dir = {
        let _guard = core.ready().await?;
        let Some(dir) = core.0.downloads.held_folder(&id) else { return Ok(()); };
        dir
    };
    let picker = app.dialog().file().set_title("Choose download folder").set_directory(dir);
    let path = tokio::task::spawn_blocking(move || picker.blocking_pick_folder()).await
        .map_err(|e| format!("Could not choose a folder: {e}"))
        .and_then(|folder| folder.map(|f| f.into_path().map_err(|e| format!("Could not use that folder: {e}"))).transpose());
    let _guard = core.ready().await?;
    let result = match path {
        Ok(Some(path)) => core.0.downloads.start_held(&id, &path.to_string_lossy()).await.map_err(|e| format!("{e:#}")),
        Ok(None) => return Ok(()),
        Err(e) => Err(e),
    };
    if let Err(e) = result {
        let error = ttcore::download::redact(&e);
        core.0.downloads.held_folder_error(&id, &error).await.map_err(|e| format!("{error}\nCould not save the error: {e:#}"))?;
        return Err(error);
    }
    Ok(())
}

/// The most memory this process may commit. Far above normal use (tens of MB to a few hundred),
/// low enough that a runaway stops the app instead of the PC. TT_MEMORY_CAP_MB overrides it.
const MEMORY_CAP: u64 = 2 << 30;

#[cfg(windows)]
fn needs_startup_admin(settings: &ttcore::engine::Settings) -> bool {
    !settings.admin_opt_out && (settings.system_wide || settings.apps.iter().any(|rule| rule.enabled))
}

#[cfg(windows)]
fn setup_user_tasks(exe: &std::path::Path) -> anyhow::Result<()> {
    use ttcore::elevate;
    // An installer authorized with another account must not save that administrator's
    // permission or migrate their sign-in preference on behalf of the desktop user.
    if !elevate::same_desktop_user()? { return Ok(()); }
    let settings = elevate::startup_settings(&data_dir())
        .map_err(|_| anyhow::anyhow!("Could not verify the saved administrator preference"))?;
    elevate::migrate_signin(exe)?;
    if settings.admin_opt_out { elevate::remove_tasks() } else { elevate::install_main_task() }
}

#[cfg(all(test, windows))]
#[test]
fn ordinary_launch_only_elevates_for_saved_routing_with_consent() {
    let mut settings = ttcore::engine::Settings::default();
    assert!(!needs_startup_admin(&settings));
    settings.system_wide = true;
    assert!(needs_startup_admin(&settings));
    settings.admin_opt_out = true;
    assert!(!needs_startup_admin(&settings));
    settings.system_wide = false;
    settings.apps.push(serde_json::from_value(serde_json::json!({"path":"example.exe","networks":[]})).unwrap());
    assert!(!needs_startup_admin(&settings));
    settings.admin_opt_out = false;
    assert!(needs_startup_admin(&settings));
    settings.apps[0].enabled = false;
    assert!(!needs_startup_admin(&settings));
}

#[cfg(windows)]
fn installer_log(message: &str) {
    use std::{ffi::c_void, io::Write, ptr::{null, null_mut}};

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegisterEventSourceW(server: *const u16, source: *const u16) -> *mut c_void;
        fn ReportEventW(log: *mut c_void, kind: u16, category: u16, id: u32, user: *mut c_void,
            count: u16, size: u32, strings: *const *const u16, data: *mut c_void) -> i32;
        fn DeregisterEventSource(log: *mut c_void) -> i32;
    }

    // Setup can run before the app log exists. Both installer processes can write here.
    let source: Vec<_> = "TwinTunnel".encode_utf16().chain([0]).collect();
    let text: Vec<_> = message.encode_utf16().chain([0]).collect();
    let log = unsafe { RegisterEventSourceW(null(), source.as_ptr()) };
    if !log.is_null() {
        let written = unsafe { ReportEventW(log, 1, 0, 0, null_mut(), 1, 0, &text.as_ptr(), null_mut()) };
        unsafe { DeregisterEventSource(log); }
        if written != 0 { return; }
    }
    let _ = writeln!(std::io::stderr(), "{message}");
}

#[cfg(windows)]
fn installer_step<T>(operation: &str, result: anyhow::Result<T>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(e) => {
            installer_log(&format!("{operation}: {e:#}"));
            None
        }
    }
}

#[cfg(windows)]
fn installer_mode(has: impl Fn(&str) -> bool) -> Option<i32> {
    use ttcore::elevate;
    if has("--installer-user") {
        if elevate::is_admin() {
            installer_log("--installer-user: Refusing to migrate with administrator rights");
            return Some(1);
        }
        let exe = installer_step("--installer-user current executable", std::env::current_exe().map_err(Into::into));
        let migrated = exe.is_some_and(|exe| {
            installer_step("--installer-user migrate old installation", ttcore::assoc::migrate_install(&exe, |operation, e| {
                installer_log(&format!("--installer-user: {operation}: {e}"));
            })).is_some()
        });
        Some(if migrated { 0 } else { 1 })
    } else if has("--installer-setup") {
        if !elevate::is_admin() {
            installer_log("--installer-setup: Administrator rights required");
            return Some(1);
        }
        let finished = installer_step("--installer-setup current executable", std::env::current_exe().map_err(Into::into))
            .is_some_and(|exe| {
                let tasks = installer_step("--installer-setup update tasks", setup_user_tasks(&exe));
                let user = installer_step("--installer-setup start --installer-user", elevate::start_as_desktop_user(&exe,
                    &["--installer-user".as_ref()], Some(20_000)));
                tasks.is_some() && user.is_some()
            });
        Some(if finished { 0 } else { 1 })
    } else if has("--installer-start") {
        let started = elevate::is_admin() && installer_step("--installer-start desktop launch",
            std::env::current_exe().map_err(Into::into)
                .and_then(|exe| elevate::start_as_desktop_user(&exe, &[], None))).is_some();
        Some(if started { 0 } else { 1 })
    } else {
        None
    }
}

fn main() {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--build-flavor")) {
        println!("TwinTunnel:flavor:public:v1");
        return;
    }
    #[cfg(windows)]
    if let Some(result) = desktop_open::helper_mode() {
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    let cap = std::env::var("TT_MEMORY_CAP_MB").ok().and_then(|v| v.parse::<u64>().ok()).map(|m| m << 20).unwrap_or(MEMORY_CAP);
    let capped = ttcore::diag::cap_memory(cap).map(|()| cap);
    let args: Vec<String> = std::env::args().collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    #[cfg(windows)]
    if let Some(code) = installer_mode(has) { std::process::exit(code); }
    let mut first_opens = openable(&args);
    let tray_only = has("--tray");
    let dir = data_dir();

    #[cfg(windows)]
    if ttcore::elevate::is_admin() {
        // A leftover task must respect a later opt-out even if removal did not finish.
        if has("--from-task") && !ttcore::elevate::startup_settings(&dir).is_ok_and(|s| !s.admin_opt_out) {
            let flags: [&std::ffi::OsStr; 2] = ["--no-admin".as_ref(), "--tray".as_ref()];
            let args = if tray_only { &flags[..] } else { &flags[..1] };
            if let Err(e) = std::env::current_exe().map_err(anyhow::Error::from)
                .and_then(|exe| ttcore::elevate::start_as_desktop_user(&exe, args, None))
            {
                inbox_error(&format!("Could not start TwinTunnel as the desktop user: {e:#}"));
            }
            return;
        }
        if let Err(e) = ttcore::elevate::remove_unsafe_tasks() {
            inbox_error(&format!("Could not remove an unsafe TwinTunnel task: {e}"));
        }
    }

    // Forward links before waiting for a replacement instance to start.
    #[cfg(windows)]
    if !ttcore::elevate::is_admin() && !has("--no-admin")
        && ttcore::elevate::startup_settings(&dir).is_ok_and(|settings| needs_startup_admin(&settings))
    {
        let running = lock_data(&dir, std::time::Duration::ZERO).is_none();
        // The on-demand task starts in the tray. Forward a show request for interactive launches.
        if running || !tray_only || !first_opens.is_empty() {
            if let Err(e) = send_inbox(&dir, !tray_only, &first_opens) {
                inbox_error(&format!("Could not send this request to TwinTunnel: {e}"));
                return;
            }
            first_opens.clear();
        }
        if running || ttcore::elevate::run_task().is_ok() { return; }
        let args = if tray_only { "--setup-task --tray" } else { "--setup-task" };
        if ttcore::elevate::relaunch_as_admin(args).is_ok() { return; }
    }

    // One copy at a time. Copies started with administrator rights wait for the one they replace.
    let wait = if has("--elevated") || has("--setup-task") || has("--from-task") || has("--restart") { 15 } else { 0 };
    let Some(lock) = lock_data(&dir, std::time::Duration::from_secs(wait)) else {
        if has("--restart") {
            inbox_error("Could not restart TwinTunnel. Open it again after the previous copy closes.");
        } else if let Err(e) = send_inbox(&dir, !tray_only, &first_opens) {
            inbox_error(&format!("Could not send this request to TwinTunnel: {e}"));
        }
        return;
    };
    let lock: &'static std::fs::File = Box::leak(Box::new(lock));
    let _ = lock;
    #[cfg(windows)]
    if ttcore::elevate::is_admin() {
        if has("--setup-task") {
            if let Err(e) = std::env::current_exe().map_err(anyhow::Error::from).and_then(|exe| setup_user_tasks(&exe)) {
                inbox_error(&format!("Could not update TwinTunnel startup: {e:#}"));
            }
        }
    }

    let open_window = !tray_only || !first_opens.is_empty();
    let opens = Opens::default();
    if let Err(e) = opens.push(first_opens.into_iter().map(|source| OpenRequest::new(source, None)).collect()) {
        inbox_error(e);
    }
    tauri::Builder::default()
        .append_invoke_initialization_script(r#"
          const reportDesktopUi = (stage, kind, code, line, asset) =>
            window.__TAURI_INTERNALS__.invoke('report_ui_startup', { stage, kind, code, line, asset }).catch(() => {});
          window.addEventListener('error', event => {
            const tag = event.target?.tagName;
            if (tag === 'SCRIPT' || tag === 'LINK') reportDesktopUi('asset-error', tag);
            else if (event.error) {
              const message = event.error.message || '';
              const code = /Unexpected token.*</i.test(message) ? 'html-token'
                : /already been declared/i.test(message) ? 'duplicate'
                : /invalid or unexpected token/i.test(message) ? 'invalid-token'
                : /import|export/i.test(message) ? 'import'
                : /JSON/i.test(message) ? 'json'
                : /unexpected/i.test(message) ? 'unexpected' : 'other';
              const asset = event.filename?.match(/\/assets\/([A-Za-z0-9._-]+)$/)?.[1];
              reportDesktopUi('script-error', event.error.name, code, event.lineno, asset);
            }
          }, true);
          window.addEventListener('DOMContentLoaded', () => {
            reportDesktopUi('document');
            const root = document.getElementById('root');
            if (!root) return;
            const observer = new MutationObserver(() => {
              if (root.querySelector('nav button')) {
                observer.disconnect();
                reportDesktopUi('rendered');
              }
            });
            observer.observe(root, { subtree: true, childList: true });
          });
        "#)
        .manage(opens)
        .manage(Replacing::default())
        .manage(PairPrompt::default())
        .manage(TrayRefresh::default())
        .manage(FolderPicker::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| {
            #[cfg(windows)]
            let dir = app.path().app_data_dir()?;
            #[cfg(not(windows))]
            let dir = dir.clone();
            std::fs::create_dir_all(&dir)?;
            let log = log_file::LogFile::open(dir.join("twintunnel.log"), dir.join("twintunnel.log.1"), 20 << 20)?;
            let _ = tracing_subscriber::fmt()
                .with_env_filter(std::env::var("RUST_LOG").unwrap_or_else(|_| "ttcore=info".into()))
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(log))
                .try_init();
            tracing::info!(target: "ttcore::app", "TwinTunnel {} starting (pid {})", env!("CARGO_PKG_VERSION"), std::process::id());
            match &capped {
                Ok(b) => tracing::info!(target: "ttcore::app", "memory cap: {} MiB", b >> 20),
                Err(e) => tracing::warn!(target: "ttcore::app", "memory cap not set: {e:#}"),
            }

            let core = match tauri::async_runtime::block_on(App::start(&dir)) {
                Ok(core) => core,
                Err(e) => {
                    tracing::error!(target: "ttcore::app", "couldn't start: {e:#}");
                    inbox_error(&format!("TwinTunnel couldn't start: {e:#}\n\nNothing was changed. Its files are in {}", dir.display()));
                    std::process::exit(1);
                }
            };
            app.manage(Core(core.clone()));
            {
                let core = core.clone();
                tauri::async_runtime::spawn(async move {
                    // after an elevated restart the old copy may still hold the proxy port
                    if core.engine.proxy_error().is_some() {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        core.engine.restart_proxy().await;
                    }
                    core.restore_system_wide().await;
                });
            }
            // The marker can outlive the Windows associations (an uninstall keeps app data).
            let flag = dir.join("assoc-2");
            let exe = std::env::current_exe();
            #[cfg(windows)]
            let needs_registration = !flag.exists() || exe.as_ref().is_ok_and(|exe| !ttcore::assoc::registered(exe));
            #[cfg(not(windows))]
            let needs_registration = !flag.exists();
            if needs_registration {
                #[cfg(windows)]
                let register = ttcore::assoc::register;
                #[cfg(not(windows))]
                let register = ttcore::assoc::make_default;
                match exe.map_err(anyhow::Error::from).and_then(|exe| register(&exe)) {
                    Ok(()) => {
                        let _ = std::fs::write(&flag, b"1");
                    }
                    Err(e) => tracing::warn!("couldn't register for magnet links: {e:#}"),
                }
            }
            // the browser extension's door (127.0.0.1 only); magnet links open the file picker
            {
                let (core, handle) = (core.clone(), app.handle().clone());
                tauri::async_runtime::spawn(async move {
                    let h = handle.clone();
                    core.start_bridge(std::sync::Arc::new(move |item| {
                        use ttcore::bridge::Open;
                        let request = match item {
                            Open::Magnet(source) => OpenRequest::new(source, None),
                            Open::Torrent(file) => OpenRequest::new(file.path().to_string_lossy().into_owned(), Some(file)),
                            Open::Pair(pair) => {
                                if h.state::<Core>().restart_required() {
                                    return false;
                                }
                                {
                                    let prompt = h.state::<PairPrompt>();
                                    let mut pending = prompt.0.lock().unwrap();
                                    let frontend = preferred_frontend();
                                    *pending = Some((pair, frontend));
                                    if frontend == Frontend::Web && h.emit("pairing", ()).is_err() {
                                        *pending = None;
                                        return false;
                                    }
                                }
                                show_preferred(&h);
                                return true;
                            }
                        };
                        let opens = h.state::<Opens>();
                        if opens.push(vec![request]).is_err() { return false; }
                        notify_open(&h);
                        true
                    }), Arc::new(move |id| {
                        let handle = handle.clone();
                        tauri::async_runtime::spawn(async move {
                            show_preferred(&handle);
                            if let Err(error) = choose_download_folder(handle.clone(), id).await {
                                #[cfg(all(windows, feature = "native-ui"))]
                                if native::notice_if_open("Could not set the destination for the incoming download.") { return; }
                                let _ = handle.emit("download-error", error);
                            }
                        });
                    }))
                    .await;
                });
            }
            watch_inbox(app.handle().clone(), dir.clone());
            // A sign-in launch stays in the tray until there is something to show.
            if open_window {
                show_preferred(app.handle());
            }

            let menu = tray_menu(app.handle(), &tray_view(&app.state::<Core>().0))?;
            TrayIconBuilder::with_id("tray")
                .icon(app.default_window_icon().cloned().expect("icon"))
                .tooltip("TwinTunnel")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| on_tray_menu(app, e.id().as_ref()))
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        show_preferred(tray.app_handle());
                    }
                })
                .build(app)?;
            watch_tray(app.handle().clone());
            Ok(())
        })
        .on_window_event(|w, e| {
            if w.label() == "main" && matches!(e, WindowEvent::Destroyed) {
                w.app_handle().state::<Opens>().release(OpenOwner::Web);
            }
            // Closing the window keeps the tunnels and downloads running in the tray.
            if let WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                // let the page save a box that's still being typed in
                let _ = w.emit("closing", ());
                if let Err(e) = w.hide() {
                    report_error(w.app_handle(), format!("Could not hide the window: {e}"));
                    return;
                }
                // stop refreshing while nobody can see it (the engine keeps running)
                let _ = w.emit("visible", false);
                // Give blur handlers a moment, then let any pending schedule save finish.
                let app = w.app_handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                    if let Some(web) = app.get_webview_window("main") {
                        if web.eval(r#"Promise.resolve(window.__ttFlushSchedule?.())
                            .finally(() => window.__TAURI_INTERNALS__.invoke('free_hidden_window'))"#).is_err() {
                            ask_window(Ask::Free(app));
                        }
                    }
                });
            }
        })
        .invoke_handler(tauri::generate_handler![call, desktop_open::reveal_item, desktop_open::open_web, usenet::handoff_nzb, elevate, next_open, finish_open, next_pairing, finish_pairing, restart, choose_download_folder, set_mpv, play_media, report_ui_startup, free_hidden_window])
        .build(tauri::generate_context!())
        .expect("TwinTunnel failed to start")
        .run(|app, e| {
            // the last window closing isn't quitting: the app lives on in the tray
            if let RunEvent::ExitRequested { code: None, api, .. } = &e {
                api.prevent_exit();
            }
            if let RunEvent::Exit = e {
                #[cfg(all(windows, feature = "native-ui"))]
                native::close();
                let core = app.state::<Core>().0.clone();
                let replacing = replacing(app);
                let opens = app.state::<Opens>();
                tauri::async_runtime::block_on(async {
                    // Restoring the normal network path must not wait for queue or settings saves.
                    core.prepare_shutdown(replacing).await;
                    let taken = opens.take_waiting_torrents();
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                        let mut failed = 0;
                        for item in &taken {
                            let args = serde_json::json!({ "path": item.source, "paused": true, "chooseFiles": true });
                            if core.call("add_torrent_path", args).await.is_err() { failed += 1; }
                        }
                        if failed > 0 { tracing::warn!("could not preserve {failed} waiting torrents"); }
                    }).await;
                    core.finish_shutdown().await;
                });
            }
        });
}
