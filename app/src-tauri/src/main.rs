// No console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde_json::Value;
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use ttcore::api::App;

struct Core(Arc<App>);

/// Magnet links and .torrent files Windows asked us to open, until the UI takes them.
struct Opens(std::sync::Mutex<Vec<String>>);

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

fn queue_opens(app: &AppHandle, items: Vec<String>) {
    if items.is_empty() {
        return;
    }
    app.state::<Opens>().0.lock().unwrap().extend(items);
    let _ = app.emit("opens", ());
}

/// What the UI should open (each item once).
#[tauri::command]
fn take_opens(opens: tauri::State<'_, Opens>) -> Vec<String> {
    std::mem::take(&mut *opens.0.lock().unwrap())
}

/// The one command the UI uses for everything (see ttcore::api).
#[tauri::command]
async fn call(core: tauri::State<'_, Core>, cmd: String, args: Value) -> Result<Value, String> {
    core.0.call(&cmd, args).await.map_err(|e| format!("{e:#}"))
}

/// Restarts with administrator rights (for whole-PC mode). The new copy turns it on, since the
/// setting was saved before this was called. With the "ask once" task in place there's no prompt.
#[tauri::command]
async fn elevate(app: AppHandle, core: tauri::State<'_, Core>) -> Result<(), String> {
    let started = if ttcore::elevate::task_exists(ttcore::elevate::TASK) {
        ttcore::elevate::run_task()
    } else {
        ttcore::elevate::relaunch_as_admin("--elevated --setup-task")
    };
    started.map_err(|e| format!("{e:#}"))?;
    core.0.shutdown().await;
    app.exit(0);
    Ok(())
}

/// Starts a fresh copy (it waits for this one to close) and closes this one. Used after
/// restoring settings from a backup.
#[tauri::command]
async fn restart(app: AppHandle, core: tauri::State<'_, Core>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::process::Command::new(exe).arg("--restart").spawn().map_err(|e| format!("couldn't restart: {e}"))?;
    core.0.shutdown().await;
    app.exit(0);
    Ok(())
}

/// %APPDATA%\app.twintunnel, the same folder Tauri uses for this app's data.
fn data_dir() -> std::path::PathBuf {
    let base = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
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
        match o.open(dir.join("instance.lock")) {
            Ok(f) => return Some(f),
            Err(_) if std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(250)),
            Err(_) => return None,
        }
    }
}

/// Hands work to the copy that's running. A file works across the admin boundary, where window
/// messages from a normal program to an administrator one are blocked by Windows.
fn send_inbox(dir: &std::path::Path, show: bool, opens: &[String]) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("inbox.txt")) {
        if show {
            let _ = writeln!(f, "show");
        }
        for o in opens {
            let _ = writeln!(f, "open {o}");
        }
    }
}

/// Reads what other launches (and the installer) asked for.
fn watch_inbox(app: AppHandle, dir: std::path::PathBuf) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(400));
        let inbox = dir.join("inbox.txt");
        let taken = dir.join("inbox.taking");
        if !inbox.exists() || std::fs::rename(&inbox, &taken).is_err() {
            continue;
        }
        let text = std::fs::read_to_string(&taken).unwrap_or_default();
        let _ = std::fs::remove_file(&taken);
        let mut opens = vec![];
        for line in text.lines() {
            match line.trim() {
                "show" => show(&app),
                // the installer, before replacing the program: close properly (whole-PC routes)
                "quit" => app.exit(0),
                l => {
                    if let Some(o) = l.strip_prefix("open ") {
                        opens.push(o.to_string());
                    }
                }
            }
        }
        if !opens.is_empty() {
            show(&app);
            queue_opens(&app, opens);
        }
    });
}

fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    let first_opens = openable(&args);
    let tray_only = has("--tray");
    let dir = data_dir();

    // Run with administrator rights, asking only once: the first launch asks (UAC) and sets up a
    // task that gives the rights without asking; every later launch goes through that task.
    #[cfg(windows)]
    if !ttcore::elevate::is_admin() && !has("--no-admin") {
        if ttcore::elevate::task_exists(ttcore::elevate::TASK) {
            send_inbox(&dir, !tray_only, &first_opens);
            if ttcore::elevate::run_task().is_ok() {
                return;
            }
        } else {
            let mut a = String::from("--setup-task");
            for o in &first_opens {
                a.push_str(&format!(" \"{o}\""));
            }
            if ttcore::elevate::relaunch_as_admin(&a).is_ok() {
                return;
            }
            // said no: carry on without; whole-PC mode will ask again when turned on
        }
    }

    // One copy at a time. Copies started with administrator rights wait for the one they replace.
    let wait = if has("--elevated") || has("--setup-task") || has("--from-task") || has("--restart") { 15 } else { 0 };
    let Some(lock) = lock_data(&dir, std::time::Duration::from_secs(wait)) else {
        send_inbox(&dir, !tray_only, &first_opens);
        return;
    };
    let lock: &'static std::fs::File = Box::leak(Box::new(lock));
    let _ = lock;
    #[cfg(windows)]
    if has("--setup-task") && ttcore::elevate::is_admin() {
        // ask-once is on; also start with Windows, the way the user asked to keep it running
        if let Err(e) = ttcore::elevate::install_tasks(true) {
            eprintln!("couldn't set up the administrator task: {e:#}");
        }
    } else if has("--from-task") && ttcore::elevate::is_admin() {
        // keep the tasks pointing at this exe (an update may have moved it)
        let logon = ttcore::elevate::task_exists(ttcore::elevate::TASK_LOGON);
        let _ = ttcore::elevate::install_tasks(logon);
    }

    tauri::Builder::default()
        .manage(Opens(std::sync::Mutex::new(first_opens)))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("twintunnel.log"))?;
            let _ = tracing_subscriber::fmt()
                .with_env_filter(std::env::var("RUST_LOG").unwrap_or_else(|_| "ttcore=info".into()))
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(log))
                .try_init();

            let core = tauri::async_runtime::block_on(App::start(&dir))?;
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
            // first run of this version: open magnet links and .torrent files with TwinTunnel
            let flag = dir.join("assoc-2");
            if !flag.exists() {
                match std::env::current_exe().map_err(anyhow::Error::from).and_then(|exe| ttcore::assoc::make_default(&exe)) {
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
                        queue_opens(&h, vec![item]);
                        show(&h);
                    }))
                    .await;
                });
            }
            app.manage(Core(core));
            watch_inbox(app.handle().clone(), dir.clone());
            // started at sign-in: stay in the tray; otherwise open the window
            if !tray_only {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }

            let show_item = MenuItem::with_id(app, "show", "Open TwinTunnel", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit (stops the tunnels)", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &quit_item])?;
            TrayIconBuilder::with_id("tray")
                .icon(app.default_window_icon().cloned().expect("icon"))
                .tooltip("TwinTunnel")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id().as_ref() {
                    "show" => show(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        show(tray.app_handle());
                    }
                })
                .build(app)?;
            Ok(())
        })
        .on_window_event(|w, e| {
            // Closing the window keeps the tunnels and downloads running in the tray.
            if let WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                // let the page save a box that's still being typed in
                let _ = w.emit("closing", ());
                let _ = w.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![call, elevate, take_opens, restart])
        .build(tauri::generate_context!())
        .expect("TwinTunnel failed to start")
        .run(|app, e| {
            if let RunEvent::Exit = e {
                // Take whole-PC routes down before the process ends.
                let core = app.state::<Core>().0.clone();
                tauri::async_runtime::block_on(core.shutdown());
            }
        });
}
