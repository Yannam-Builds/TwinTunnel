use crate::{model, ui, Core, Frontend, OpenOwner, Opens, PairPrompt};
use eframe::egui;
use model::{Action, DesktopTheme};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc as thread_channel, Arc, Mutex, Once, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use ttcore::route_location::RouteLocations;
use winit::platform::windows::EventLoopBuilderExtWindows;

const TITLE: &str = "TwinTunnel";
const QUEUE: usize = 16;
const CONNECTING: &str = "Connecting to TwinTunnel…";
const THEME_FILE: &str = "desktop-theme";
const GLOBE_MOTION_FILE: &str = "globe-motion";
const SPEED_CHART_MOTION_FILE: &str = "speed-chart-motion";
const NETWORK_ORDER_FILE: &str = "network-order.json";
const NETWORK_ORDER_READ_FAILED: &str = "Could not read the saved network order.";
const NETWORK_ORDER_SAVE_FAILED: &str = "Could not save the network order.";
const THEME_INVALID: &str = "The saved desktop theme is invalid.";
const THEME_READ_FAILED: &str = "Could not read the saved desktop theme.";
const THEME_SAVE_FAILED: &str = "Could not save the desktop theme.";

#[derive(Default)]
struct WindowSlot {
    active: AtomicBool,
    context: Mutex<Option<egui::Context>>,
    notice: Mutex<Option<&'static str>>,
}

struct Host {
    launch: thread_channel::SyncSender<AppHandle>,
    slot: Arc<WindowSlot>,
}

static HOST: OnceLock<Option<Host>> = OnceLock::new();

pub(crate) fn notice_if_open(notice: &'static str) -> bool {
    let Some(host) = HOST
        .get()
        .and_then(Option::as_ref)
        .filter(|host| host.slot.active.load(Ordering::Acquire))
    else {
        return false;
    };
    *host.slot.notice.lock().unwrap() = Some(notice);
    if let Some(ctx) = host.slot.context.lock().unwrap().as_ref() {
        ctx.request_repaint();
    }
    true
}

pub(crate) fn show(app: &AppHandle) {
    let Some(host) = HOST.get_or_init(start_host) else {
        crate::show_web_after_native_failure(app, "host-thread");
        return;
    };
    if host.slot.active.swap(true, Ordering::AcqRel) {
        if let Some(ctx) = host.slot.context.lock().unwrap().as_ref() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        return;
    }
    if host.launch.try_send(app.clone()).is_err() {
        crate::show_web_after_native_failure(app, "host-channel");
        host.slot.active.store(false, Ordering::Release);
    }
}

pub(crate) fn close() {
    if let Some(Some(host)) = HOST.get() {
        if let Some(ctx) = host.slot.context.lock().unwrap().as_ref() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn start_host() -> Option<Host> {
    let (launch, windows) = thread_channel::sync_channel::<AppHandle>(1);
    let slot = Arc::new(WindowSlot::default());
    let thread_slot = slot.clone();
    std::thread::Builder::new().name("TwinTunnel Rust UI".into()).spawn(move || {
        // eframe keeps its winit event loop in thread-local storage. Returning to this same
        // thread allows the renderer and window to be dropped and then created afresh.
        while let Ok(app) = windows.recv() {
            let shown = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_window(app.clone(), thread_slot.clone())
            }));
            let initialized = thread_slot.context.lock().unwrap().take().is_some();
            *thread_slot.notice.lock().unwrap() = None;
            let failure = match shown {
                Ok(Ok(())) => None,
                Ok(Err(stage)) => Some(stage),
                Err(_) => Some("panic"),
            };
            if let Some(stage) = failure {
                if !initialized {
                    crate::show_web_after_native_failure(&app, stage);
                    thread_slot.active.store(false, Ordering::Release);
                    return;
                }
                tracing::warn!(target: "ttcore::app", stage, "Rust desktop closed unexpectedly");
            }
            thread_slot.active.store(false, Ordering::Release);
        }
    }).ok()?;
    Some(Host { launch, slot })
}

fn run_window(app: AppHandle, slot: Arc<WindowSlot>) -> Result<(), &'static str> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1240.0, 820.0])
        .with_decorations(false)
        .with_min_inner_size([980.0, 640.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../icons/64x64.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        run_and_return: true,
        vsync: true,
        renderer: eframe::Renderer::Glow,
        persist_window: false,
        event_loop_builder: Some(Box::new(|builder| {
            builder.with_any_thread(true);
        })),
        ..Default::default()
    };
    eframe::run_native(
        TITLE,
        options,
        Box::new(move |creation| {
            let ctx = creation.egui_ctx.clone();
            let hwnd = window_handle(creation);
            if let Some(hwnd) = hwnd { crate::taskbar::attach(hwnd); }
            let window = LiveWindow::new(app, ctx.clone(), slot.clone(), hwnd);
            *slot.context.lock().unwrap() = Some(ctx);
            static LOG_START: Once = Once::new();
            LOG_START.call_once(|| tracing::info!(target: "ttcore::app", "Rust desktop initialized"));
            Ok(Box::new(window))
        }),
    )
    .map_err(|error| match error {
        eframe::Error::AppCreation(_) => "app-creation",
        eframe::Error::WinitEventLoop(_) => "event-loop",
        eframe::Error::Winit(_) => "window",
        eframe::Error::Glutin(_) | eframe::Error::NoGlutinConfigs(..) | eframe::Error::OpenGL(_) => "opengl",
        #[allow(unreachable_patterns)]
        _ => "window",
    })
}

fn read_desktop_theme(dir: &Path) -> Result<DesktopTheme, &'static str> {
    match std::fs::read_to_string(dir.join(THEME_FILE)) {
        Ok(key) => DesktopTheme::parse(key.trim()).ok_or(THEME_INVALID),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(DesktopTheme::default()),
        Err(_) => Err(THEME_READ_FAILED),
    }
}

fn save_desktop_theme(dir: &Path, theme: DesktopTheme) -> Result<(), &'static str> {
    ttcore::store::replace(&dir.join(THEME_FILE), theme.key().as_bytes())
        .map_err(|_| THEME_SAVE_FAILED)
}

fn always_animate(dir: &Path, file: &str) -> bool {
    std::fs::read_to_string(dir.join(file)).is_ok_and(|value| value.trim() == "always")
}

// A reopened window must load after any pending save from the previous window.
static NETWORK_ORDER_IO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Default)]
struct NetworkOrder {
    ids: Vec<String>,
    saved: bool,
}

impl NetworkOrder {
    async fn load(path: &Path) -> Result<Self, &'static str> {
        let _io = NETWORK_ORDER_IO.lock().await;
        match tokio::fs::read(path).await {
            Ok(bytes) => Ok(Self {
                ids: serde_json::from_slice(&bytes).map_err(|_| NETWORK_ORDER_READ_FAILED)?,
                saved: true,
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err(NETWORK_ORDER_READ_FAILED),
        }
    }

    async fn save(path: &Path, ids: Vec<String>) -> Result<Vec<String>, &'static str> {
        let path = path.to_owned();
        let _io = NETWORK_ORDER_IO.lock().await;
        tokio::task::spawn_blocking(move || {
            let bytes = serde_json::to_vec(&ids).map_err(|_| NETWORK_ORDER_SAVE_FAILED)?;
            ttcore::store::replace(&path, &bytes).map_err(|_| NETWORK_ORDER_SAVE_FAILED)?;
            Ok(ids)
        })
        .await
        .map_err(|_| NETWORK_ORDER_SAVE_FAILED)?
    }

    fn reconcile(&mut self, snapshot: &mut Value) -> bool {
        if !snapshot["links"].is_array() {
            return false;
        }
        model::sort_networks(snapshot, &self.ids);
        let ids = model::network_ids(snapshot);
        let changed = self.ids != ids;
        self.ids = ids;
        changed && self.saved
    }

    async fn reorder(
        &mut self,
        path: &Path,
        state: &mut Value,
        args: &Value,
    ) -> Result<bool, &'static str> {
        let Some(ids) = model::reordered_networks(&self.ids, args)? else {
            return Ok(false);
        };
        self.ids = Self::save(path, ids).await?;
        self.saved = true;
        model::sort_networks(state, &self.ids);
        Ok(true)
    }
}

struct LiveWindow {
    app: AppHandle,
    slot: Arc<WindowSlot>,
    desktop: ui::Desktop,
    desktop_ready: bool,
    actions: mpsc::Sender<Vec<Action>>,
    active: watch::Sender<bool>,
    snapshot: watch::Receiver<Arc<Value>>,
    state: Arc<Value>,
}

impl LiveWindow {
    fn new(app: AppHandle, ctx: egui::Context, slot: Arc<WindowSlot>, hwnd: Option<usize>) -> Self {
        let core = app.state::<Core>();
        let dir = &core.0.engine.dir;
        let theme = read_desktop_theme(dir);
        let state = Arc::new(json!({
            "live": true,
            "reducedMotion": reduced_motion(),
            "alwaysRotateGlobes": always_animate(dir, GLOBE_MOTION_FILE),
            "smoothSpeedChart": always_animate(dir, SPEED_CHART_MOTION_FILE),
            "desktopTheme": theme.unwrap_or_default().key(),
            "routeLocations": {},
            "routeLocationsChecking": false,
            "notice": theme.err().unwrap_or(CONNECTING),
        }));
        let (actions, commands) = mpsc::channel(QUEUE);
        let (publish, snapshot) = watch::channel(state.clone());
        let (active, activity) = watch::channel(true);
        let (tx, rx) = mpsc::channel(QUEUE);
        tauri::async_runtime::spawn(run_actions(app.clone(), commands, tx.clone()));
        tauri::async_runtime::spawn(run_handoffs(app.clone(), tx, activity.clone()));
        tauri::async_runtime::spawn(run_state(
            app.clone(),
            hwnd,
            publish,
            rx,
            activity,
            ctx,
            state.as_ref().clone(),
        ));
        Self {
            app,
            slot,
            desktop: Default::default(),
            desktop_ready: false,
            actions,
            active,
            snapshot,
            state,
        }
    }
}

impl eframe::App for LiveWindow {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let (visible, closing) = ctx.input(|i| {
            let viewport = i.viewport();
            (viewport.minimized != Some(true), viewport.close_requested())
        });
        let visible = visible && !closing;
        self.active.send_if_modified(|active| {
            let changed = *active != visible;
            *active = visible;
            changed
        });
        if !visible {
            return;
        }
        if self.snapshot.has_changed().unwrap_or(false) {
            self.state = self.snapshot.borrow_and_update().clone();
        }
        if let Some(notice) = self.slot.notice.lock().unwrap().take() {
            Arc::make_mut(&mut self.state)["notice"] = json!(notice);
        }
        let mut actions = self.desktop.show(ctx, &self.state).into_iter();
        // The first pass installs the desktop fonts for use on the next pass.
        if self.desktop_ready {
            show_pairing(&self.app, ctx);
        }
        self.desktop_ready = true;
        // Submit everything emitted by this frame as ordered batches.
        loop {
            let batch: Vec<Action> = actions.by_ref().take(QUEUE).collect();
            if batch.is_empty() {
                break;
            }
            // @personal-begin
            let busy: Vec<&str> = batch
                .iter()
                .map(|action| action.0)
                .filter(|command| matches!(*command, "search" | "download_hit"))
                .collect();
            // @personal-end
            match self.actions.try_send(batch) {
                // @personal-begin
                Ok(()) => {
                    for command in busy {
                        set_busy(Arc::make_mut(&mut self.state), command, true);
                    }
                }
                // @personal-end
                // @public: Ok(()) => {}
                Err(
                    mpsc::error::TrySendError::Full(rejected)
                    | mpsc::error::TrySendError::Closed(rejected),
                ) => {
                    let state = Arc::make_mut(&mut self.state);
                    let notice = "TwinTunnel is busy. Try again in a moment.";
                    for action in rejected {
                        apply_update(state, Update::Finished(action, Err(notice.into())));
                    }
                    state["notice"] = json!(notice);
                    ctx.request_repaint();
                }
            }
        }
    }
}

fn window_handle(window: &impl winit::raw_window_handle::HasWindowHandle) -> Option<usize> {
    match window.window_handle().ok()?.as_raw() {
        winit::raw_window_handle::RawWindowHandle::Win32(handle) => {
            Some(handle.hwnd.get() as usize)
        }
        _ => None,
    }
}

fn is_iconic(hwnd: Option<usize>) -> bool {
    // SAFETY: a platform handle obtained from this exact window. IsIconic safely returns
    // false for a stale handle, and the state task stops as soon as its window is dropped.
    hwnd.is_some_and(|hwnd| unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(hwnd as _) != 0
    })
}

fn show_pairing(app: &AppHandle, ctx: &egui::Context) {
    if app.state::<Core>().restart_required() {
        return;
    }
    let prompt = app.state::<PairPrompt>();
    let Some(pair) = prompt.pending(Frontend::Native) else {
        return;
    };
    let modal = egui::Modal::new(egui::Id::new("native-browser-pairing")).show(ctx, |ui| {
        ui.heading("Pair this browser?");
        ui.label(format!(
            "Approve only if the extension shows {}.",
            pair.code()
        ));
        ui.horizontal(|ui| {
            if ui
                .button("Don’t pair")
                .on_hover_text("Reject this browser’s pairing request")
                .clicked()
            {
                return Some(false);
            }
            if ui
                .button("Pair")
                .on_hover_text("Allow this browser to send download links and sign-in cookies")
                .clicked()
            {
                return Some(true);
            }
            None
        })
        .inner
    });
    if let Some(approved) = modal
        .inner
        .or_else(|| modal.should_close().then_some(false))
    {
        prompt.decide(
            Frontend::Native,
            pair.id(),
            approved && !app.state::<Core>().restart_required(),
        );
    } else {
        ctx.request_repaint_after(Duration::from_millis(pair.remaining_ms().max(1)));
    }
}

fn reduced_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
    };
    let mut enabled = 0i32;
    // SAFETY: the call writes one BOOL to local storage.
    (unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        )
    }) == 0
        || enabled == 0
}

type Reply = Result<Value, String>;

enum Update {
    IncomingStarted,
    IncomingFinished(Result<Option<String>, &'static str>),
    Started(&'static str),
    ReorderNetwork(Value),
    Finished(Action, Reply),
}

async fn run_state(
    app: AppHandle,
    hwnd: Option<usize>,
    publish: watch::Sender<Arc<Value>>,
    mut results: mpsc::Receiver<Update>,
    mut activity: watch::Receiver<bool>,
    ctx: egui::Context,
    mut state: Value,
) {
    let core = app.state::<Core>().0.clone();
    let opens = app.state::<Opens>();
    let files = opens.ready_files();
    if !files.is_empty() {
        state["transfer"]["openDownloads"] = json!(true);
        state["transfer"]["autoFiles"] = json!(files);
    }
    let order_path = core.engine.dir.join(NETWORK_ORDER_FILE);
    let mut network_order = match NetworkOrder::load(&order_path).await {
        Ok(order) => order,
        Err(error) => {
            state["notice"] = json!(error);
            NetworkOrder::default()
        }
    };
    let mut ticks = tokio::time::interval(Duration::from_secs(1));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut speedtest_ticks = tokio::time::interval(Duration::from_millis(250));
    speedtest_ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut route_checks = JoinSet::new();
    let mut route_locations = RouteLocations::default();
    loop {
        tokio::select! {
            biased;
            _ = publish.closed() => return,
            change = activity.changed() => {
                if change.is_err() { return; }
                if *activity.borrow_and_update() {
                    ticks.reset_immediately();
                    speedtest_ticks.reset_immediately();
                }
                continue;
            }
            update = results.recv() => {
                match update {
                    None => return,
                    Some(Update::Started("check_route_locations")) => {
                        if route_checks.is_empty() {
                            let engine = core.engine.clone();
                            route_checks.spawn(async move { RouteLocations::check(&engine).await });
                        }
                    }
                    Some(Update::ReorderNetwork(args)) => {
                        let links = core.engine.links();
                        let exists = |key: &str| {
                            args[key].as_str().is_some_and(|id| {
                                links.iter().any(|link| link.cfg.read().unwrap().id == id)
                            })
                        };
                        let result = if exists("id") && exists("target") {
                            network_order.reorder(&order_path, &mut state, &args).await
                        } else {
                            Err(model::NETWORK_ORDER_STALE)
                        };
                        match result {
                            Ok(true) if matches!(
                                state["notice"].as_str(),
                                Some(NETWORK_ORDER_READ_FAILED | NETWORK_ORDER_SAVE_FAILED | model::NETWORK_ORDER_STALE)
                            ) => state["notice"] = Value::Null,
                            Ok(_) => {}
                            Err(error) => state["notice"] = json!(error),
                        }
                    }
                    Some(update) => apply_update(&mut state, update),
                }
            }
            locations = route_checks.join_next(), if !route_checks.is_empty() => {
                route_locations = locations.and_then(Result::ok).unwrap_or_default();
                let located_links = route_locations.snapshot(&core.engine).as_object().map_or(0, |links| links.len());
                let eligible_links = core.engine.usable().len();
                tracing::info!(target: "ttcore::app", located_links, eligible_links, "Network location check finished");
            }
            _ = ticks.tick(), if *activity.borrow() => {
                if is_iconic(hwnd) { continue; }
                let snapshot = tokio::select! {
                    biased;
                    _ = publish.closed() => return,
                    _ = activity.wait_for(|visible| !*visible) => continue,
                    snapshot = core.call("state", json!({})) => snapshot,
                };
                match snapshot {
                    Ok(snapshot) => {
                        if state["notice"] == CONNECTING {
                            state["notice"] = Value::Null;
                        }
                        if merge_snapshot(&mut state, snapshot, &mut network_order) {
                            if let Err(error) = NetworkOrder::save(&order_path, network_order.ids.clone()).await {
                                state["notice"] = json!(error);
                            }
                        }
                    }
                    Err(_) => state["notice"] = json!("Could not read TwinTunnel’s current state."),
                }
            }
            _ = speedtest_ticks.tick(), if *activity.borrow()
                && state["shellResults"]["speedtest_status"]["running"] == true => {
                if is_iconic(hwnd) { continue; }
                let status = tokio::select! {
                    biased;
                    _ = publish.closed() => return,
                    _ = activity.wait_for(|visible| !*visible) => continue,
                    status = core.call("speedtest_status", json!({})) => status,
                };
                if let Ok(status) = status {
                    state["shellResults"]["speedtest_status"] = status;
                }
            }
        }
        state["routeLocationsChecking"] = json!(!route_checks.is_empty());
        state["routeLocations"] = route_locations.snapshot(&core.engine);
        if publish.send(Arc::new(state.clone())).is_err() {
            return;
        }
        if *activity.borrow() {
            ctx.request_repaint();
        }
    }
}

fn merge_snapshot(state: &mut Value, mut snapshot: Value, order: &mut NetworkOrder) -> bool {
    let save_order = order.reconcile(&mut snapshot);
    for key in [
        "live",
        "reducedMotion",
        "alwaysRotateGlobes",
        "smoothSpeedChart",
        "desktopTheme",
        "notice",
        // @personal-begin
        "search",
        // @personal-end
        "transfer",
        "shellResults",
    ] {
        if let Some(value) = state.get_mut(key).map(Value::take) {
            snapshot[key] = value;
        }
    }
    *state = snapshot;
    save_order
}

fn shell_result(command: &str) -> bool {
    matches!(
        command,
        "programs"
            | "startup_status"
            | "admin_status"
            | "extension_info"
            | "bridge_status"
            | "torrent_default_app"
            | "pinned_proxy"
            | "speedtest_status"
            | "speedtest_weights"
            | "inspect_backup"
            | "program_name"
    )
}

// @personal-begin
fn set_busy(state: &mut Value, command: &str, busy: bool) {
    match command {
        "search" => state["search"]["busy"] = json!(busy),
        "download_hit" => state["transfer"]["busyDownload"] = json!(busy),
        _ => {}
    }
}
// @personal-end

fn apply_update(state: &mut Value, update: Update) {
    let (Action(command, args), result) = match update {
        Update::IncomingStarted => {
            state["notice"] = json!("Opening the incoming torrent…");
            state["transfer"]["openDownloads"] = json!(true);
            return;
        }
        Update::IncomingFinished(result) => {
            match result {
                Ok(Some(id)) => {
                    model::publish_transfer_result(
                        state,
                        "add_torrent_path",
                        &json!({"chooseFiles": true}),
                        Ok(json!({"id": id})),
                    );
                    state["transfer"]["openDownloads"] = json!(true);
                }
                Ok(None) => {
                    if state["notice"] == "Opening the incoming torrent…" {
                        state["notice"] = Value::Null;
                    }
                }
                Err(error) => state["notice"] = json!(error),
            }
            return;
        }
        // @personal-begin
        Update::Started(command) => {
            set_busy(state, command, true);
            return;
        }
        // @personal-end
        // @public: Update::Started(_) => return,
        Update::ReorderNetwork(_) => return,
        Update::Finished(action, result) => (action, result),
    };
    // @personal-begin
    set_busy(state, command, false);
    // @personal-end
    match command {
        "dismiss" => state["notice"] = Value::Null,
        "set_desktop_theme" => match result {
            Ok(theme) => {
                state["desktopTheme"] = theme;
                if matches!(
                    state["notice"].as_str(),
                    Some(THEME_INVALID | THEME_READ_FAILED | THEME_SAVE_FAILED)
                ) {
                    state["notice"] = Value::Null;
                }
            }
            Err(error) => state["notice"] = json!(error),
        },
        "transfer_notice" => state["notice"] = args["message"].clone(),
        "transfer_ack" => model::ack_transfer(state, &args),
        // @personal-begin
        "import_indexers_file" => match result {
            Ok(data) => {
                state["search"]["settings"] = data["settings"].clone();
                state["notice"] = json!(format!("Added {} providers. Review them before enabling.", data["added"].as_u64().unwrap_or(0)));
            }
            Err(error) => state["notice"] = json!(error),
        },
        "export_indexers_file" => {
            state["notice"] = json!(result.map(|_| "Provider definitions exported without API keys.".into())
                .unwrap_or_else(|error| error));
        }
        "export_bookmarks" => {
            state["notice"] = json!(match result {
                Ok(_) => "Bookmarks exported.".into(),
                Err(error) => error,
            })
        }
        // @personal-end
        "inspect_backup" | "program_name" => match result {
            Ok(mut manifest) => {
                manifest["path"] = args["path"].clone();
                state["shellResults"][command] = manifest;
            }
            Err(error) => {
                state["shellResults"][command] = json!({"path": args["path"], "error": error});
                state["notice"] = json!(error);
            }
        },
        _ => {
            if result.as_ref().is_ok_and(|value| value["skipped"] == true) {
                return;
            }
            if model::handles_transfer_action(command) {
                model::publish_transfer_result(state, command, &args, result);
                return;
            }
            match result {
                Ok(value) if shell_result(command) => state["shellResults"][command] = value,
                Ok(value) if value["warning"].is_string() => {
                    state["notice"] = value["warning"].clone()
                }
                Ok(_) => {}
                Err(error) => state["notice"] = json!(error),
            }
        }
    }
}

async fn run_handoffs(
    app: AppHandle,
    publish: mpsc::Sender<Update>,
    mut activity: watch::Receiver<bool>,
) {
    static SESSION: AtomicU64 = AtomicU64::new(1);
    let owner = OpenOwner::Native(SESSION.fetch_add(1, Ordering::Relaxed));
    let opens = app.state::<Opens>();
    let core = app.state::<Core>();
    loop {
        if publish.is_closed() || core.restart_required() {
            return;
        }
        if *activity.borrow() {
            if let Some((id, source)) = opens.claim(owner, true) {
                let result = open_incoming(&app, &core, &publish, owner, id, source).await;
                if result.is_none() {
                    opens.release(owner);
                    if let Some(window) = app.get_webview_window("main") {
                        if window.is_visible().unwrap_or(false) {
                            use tauri::Emitter;
                            let _ = window.emit("opens", ());
                        }
                    }
                    return;
                }
                let result = result.unwrap();
                if let Ok(Some(file)) = &result {
                    opens.file_ready(file.clone());
                }
                opens.finish(owner, id);
                if publish
                    .send(Update::IncomingFinished(result))
                    .await
                    .is_err()
                {
                    return;
                }
                continue;
            }
        }
        tokio::select! {
            biased;
            _ = publish.closed() => return,
            change = activity.changed() => if change.is_err() { return; },
            _ = opens.1.notified() => {}
        }
    }
}

async fn open_incoming(
    app: &AppHandle,
    core: &Core,
    publish: &mpsc::Sender<Update>,
    owner: OpenOwner,
    id: u64,
    source: String,
) -> Option<Result<Option<String>, &'static str>> {
    if publish.send(Update::IncomingStarted).await.is_err() {
        return None;
    }
    let dir = if core.0.engine.settings().ask_download_folder {
        let lock = app.state::<crate::FolderPicker>();
        let _picker = tokio::select! {
            biased;
            _ = publish.closed() => return None,
            lock = lock.0.lock() => lock,
        };
        let picker = app
            .dialog()
            .file()
            .set_title("Choose download folder")
            .set_directory(core.0.downloads.default_dir());
        let selected =
            match tokio::task::spawn_blocking(move || picker.blocking_pick_folder()).await {
                Ok(selected) => selected,
                Err(_) => return Some(Err("Could not choose a download folder.")),
            };
        if publish.is_closed() {
            return None;
        }
        match selected {
            Some(folder) => match folder.into_path() {
                Ok(path) => Some(path.to_string_lossy().into_owned()),
                Err(_) => return Some(Err("Choose a local download folder.")),
            },
            None => return Some(Ok(None)),
        }
    } else {
        None
    };
    if publish.is_closed()
        || core.restart_required()
        || !app.state::<Opens>().start_native_submission(owner, id)
    {
        return None;
    }

    let (command, args) = if source.starts_with("magnet:") {
        (
            "add_download",
            json!({"source": source, "dir": dir, "chooseFiles": true}),
        )
    } else {
        (
            "add_torrent_path",
            json!({"path": source, "dir": dir, "chooseFiles": true}),
        )
    };
    Some(match core.0.call(command, args).await {
        Ok(value) => value["id"]
            .as_str()
            .map(|id| Some(id.to_owned()))
            .ok_or("Could not open the incoming torrent."),
        Err(_) => Err("Could not open the incoming torrent."),
    })
}

async fn run_actions(
    app: AppHandle,
    mut commands: mpsc::Receiver<Vec<Action>>,
    publish: mpsc::Sender<Update>,
) {
    while let Some(batch) = commands.recv().await {
        for mut action in batch {
            let Action(command, args) = &action;
            if *command == "check_route_locations" {
                let _ = publish.send(Update::Started(*command)).await;
                continue;
            }
            if *command == "reorder_network" {
                let _ = publish.send(Update::ReorderNetwork(action.1)).await;
                continue;
            }
            if publish.is_closed() && passive_action(command) {
                continue;
            }
            // @personal-begin
            if matches!(*command, "search" | "download_hit") && !publish.is_closed() {
                let _ = publish.send(Update::Started(*command)).await;
            }
            // @personal-end
            let result = execute(&app, command, args).await;
            if result.is_ok() {
                crate::note_tray_change(&app, command);
            }
            let next: &[&str] = if result.is_ok() {
                match *command {
                    // @personal-begin
                    "search" => &["search_settings"],
                    // @personal-end
                    "set_startup" | "remove_admin_tasks" => &["startup_status", "admin_status"],
                    "set_torrent_default_app" => &["torrent_default_app"],
                    "speedtest_start" | "speedtest_stop" => &["speedtest_status"],
                    _ => &[],
                }
            } else {
                &[]
            };
            if matches!(action.0, "add_network_paste" | "handoff_nzb") {
                // Secret input does not belong in the UI result queue or snapshot.
                action.1 = Value::Null;
            }
            if publish
                .send(Update::Finished(action, result))
                .await
                .is_err()
            {
                continue;
            }
            for &follow in next {
                let args = json!({});
                let result = execute(&app, follow, &args).await;
                if publish
                    .send(Update::Finished(Action(follow, args), result))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    }
}

fn passive_action(command: &str) -> bool {
    shell_result(command)
        || matches!(
            command,
            "dismiss"
                | "transfer_notice"
                // @personal-begin
                | "search"
                | "search_settings"
                // @personal-end
                | "download_preview"
                | "folder_space"
                | "torrent_detail"
                | "download_path"
        )
}

pub(super) fn reveal_completed_file(path: &Path) -> Result<(), &'static str> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    use windows_sys::Win32::{
        Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT},
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
        UI::Shell::{ILCreateFromPathW, ILFindLastID, ILFree, SHOpenFolderAndSelectItems},
    };
    let Some(Component::Prefix(prefix)) = path.components().next().filter(|_| path.is_absolute())
    else {
        return Err("Choose Copy path for files outside a local drive.");
    };
    let drive = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
        _ => return Err("Choose Copy path for files outside a local drive."),
    };
    let disk = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: type lookup takes a NUL-terminated drive root.
    if !matches!(unsafe { GetDriveTypeW(disk.as_ptr()) }, 2 | 3 | 6) {
        return Err("Choose Copy path for files outside a local drive.");
    }
    let mut current = PathBuf::new();
    for part in path.components() {
        use std::os::windows::fs::MetadataExt;
        if part == Component::ParentDir {
            return Err("Could not resolve the download’s file location.");
        }
        current.push(part);
        if matches!(part, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        let info = std::fs::symlink_metadata(&current)
            .map_err(|_| "The downloaded file or folder is unavailable.")?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("Choose Copy path for a file or folder reached through a link.");
        }
    }
    let parent = path
        .parent()
        .ok_or("Could not resolve the download’s folder.")?;
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let parent = wide(parent);
    let path = wide(path);

    // SAFETY: use the Explorer shell folder API without launching an executable. The PIDLs
    // and child array remain valid throughout the call, then the shell allocations are freed.
    unsafe {
        if CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return Err("Could not connect to File Explorer.");
        }
        let folder = ILCreateFromPathW(parent.as_ptr());
        let child = ILCreateFromPathW(path.as_ptr());
        let shown = if folder.is_null() || child.is_null() {
            false
        } else {
            let child_id = ILFindLastID(child) as *const _;
            SHOpenFolderAndSelectItems(folder, 1, &child_id, 0) >= 0
        };
        if !folder.is_null() {
            ILFree(folder);
        }
        if !child.is_null() {
            ILFree(child);
        }
        CoUninitialize();
        if shown {
            Ok(())
        } else {
            Err("Could not show the download in File Explorer.")
        }
    }
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key]
        .as_str()
        .ok_or_else(|| "This action is missing a required value.".into())
}

fn success() -> Reply {
    Ok(json!({"ok": true}))
}

fn private_error(command: &str) -> Option<&'static str> {
    match command {
        // @personal-begin
        "search" => Some("Could not complete the search."),
        "save_indexer" => Some("Could not check and save the Torznab indexer."),
        "download_hit" | "add_download" | "add_torrent_path" => {
        // @personal-end
        // @public: "add_download" | "add_torrent_path" => {
            Some("Could not add this download.")
        }
        "replace_link" => Some("Could not replace the download link."),
        "inspect_backup" => Some("Could not verify the selected backup."),
        "program_name" => Some("Could not identify the selected program."),
        "import_settings" => Some("Could not restore from the selected backup."),
        "export_settings" => Some("Could not save the settings backup."),
        "read_text_file" | "add_network" => Some("Could not add the selected network."),
        "export_conf" | "save_text_file" => {
            Some("Could not export the selected WireGuard profile.")
        }
        _ => None,
    }
}

async fn core_call(core: &ttcore::api::App, command: &str, args: Value) -> Reply {
    core.call(command, args).await.map_err(|error| {
        private_error(command)
            .map(str::to_owned)
            .unwrap_or_else(|| ttcore::download::redact(&format!("{error:#}")))
    })
}

async fn execute(app: &AppHandle, command: &str, args: &Value) -> Reply {
    let core = app.state::<Core>();
    match command {
        "dismiss" | "transfer_notice" => success(),
        "set_desktop_theme" => {
            let theme = args["theme"]
                .as_str()
                .and_then(DesktopTheme::parse)
                .ok_or("Choose Classic or Midnight.")?;
            let dir = core.0.engine.dir.clone();
            tokio::task::spawn_blocking(move || save_desktop_theme(&dir, theme))
                .await
                .map_err(|_| THEME_SAVE_FAILED)??;
            Ok(json!(theme.key()))
        }
        "transfer_ack" => {
            if let Some(id) = args["files"].as_str() {
                app.state::<Opens>().finish_file_prompt(id);
            }
            success()
        }
        "restart" => {
            crate::restart(app.clone(), core).await?;
            success()
        }
        "elevate" => {
            crate::elevate(app.clone(), core, args["whole"].as_bool()).await?;
            success()
        }
        "set_mpv" => {
            crate::set_mpv(
                core,
                args["on"].as_bool().ok_or("Choose whether to use mpv.")?,
            )
            .await?;
            success()
        }
        "reveal_download" => {
            let _guard = core.ready().await?;
            let id = text(args, "id")?;
            if core.0.downloads.completed(id).is_none() {
                return Err("Wait for the download to finish, or choose Copy path.".into());
            }
            let path = core
                .0
                .downloads
                .path_of(id)
                .map_err(|_| "Could not resolve the download’s file location.")?;
            tokio::task::spawn_blocking(move || {
                crate::desktop_open::Action::NativeReveal.run(path.as_os_str()).map_err(|e| e.to_string())
            })
                .await
                .map_err(|_| "Could not contact File Explorer.")??;
            success()
        }
        // @personal-begin
        "open_web" => {
            crate::desktop_open::open_web(text(args, "url")?.to_owned()).await?;
            success()
        }
        "import_indexers_file" | "export_indexers_file" => {
            let path = std::path::PathBuf::from(text(args, "path")?);
            let export = command == "export_indexers_file";
            let core = core.0.clone();
            tokio::task::spawn_blocking(move || core.provider_zip_file(&path, export))
                .await.map_err(|_| "Could not open the provider file.".to_owned())?
                .map_err(|error| error.to_string())
        }
        "export_bookmarks" => {
            let path = text(args, "path")?;
            let contents = core_call(&core.0, "export_bookmarks", json!({}))
                .await
                .map_err(|_| "Could not export the bookmarks.")?;
            let text = serde_json::to_string_pretty(&contents)
                .map_err(|_| "Could not export the bookmarks.")?;
            core_call(
                &core.0,
                "save_text_file",
                json!({"path":path, "text": text}),
            )
            .await
            .map_err(|_| "Could not save the bookmarks file.".into())
        }
        // @personal-end
        "start_held_download" => {
            let _guard = core.ready().await?;
            let id = text(args, "id")?;
            if let Err(error) = core.0.downloads.start_held(id, text(args, "dir")?).await {
                let error = ttcore::download::redact(&format!("{error:#}"));
                let _ = core.0.downloads.held_folder_error(id, &error).await;
                return Err(error);
            }
            success()
        }
        "play_media" => {
            let id = text(args, "id")?.to_owned();
            let selected = if args["torrent"] == true {
                let path = core_call(&core.0, "download_path", json!({"id":id})).await?;
                let picker = app
                    .dialog()
                    .file()
                    .set_title("Choose completed media")
                    .set_directory(PathBuf::from(text(&path, "path")?))
                    .add_filter(
                        "Media",
                        &[
                            "mkv", "mp4", "webm", "mov", "m4v", "avi", "mp3", "flac", "ogg", "wav",
                            "m4a",
                        ],
                    );
                let path = tokio::task::spawn_blocking(move || picker.blocking_pick_file())
                    .await
                    .map_err(|_| "Could not choose media.")?;
                let Some(file) = path else {
                    return Ok(json!({"skipped": true}));
                };
                Some(
                    file.into_path()
                        .map_err(|_| "Choose a local media file.")?
                        .to_string_lossy()
                        .into_owned(),
                )
            } else {
                None
            };
            crate::play_media(core, id, selected).await?;
            success()
        }
        "handoff_nzb" => {
            let sent = crate::usenet::handoff_nzb(
                app.clone(),
                text(args, "address")?.to_owned(),
                text(args, "key")?.to_owned(),
            ).await?;
            Ok(if sent {
                json!({"warning": "NZB added to the SABnzbd queue."})
            } else {
                json!({"skipped": true})
            })
        }
        "add_network_paste" => {
            let conf = args["conf"]
                .as_str()
                .filter(|conf| !conf.trim().is_empty() && conf.len() <= (8 << 20))
                .ok_or("Choose a valid WireGuard profile.")?;
            core_call(
                &core.0,
                "add_network",
                json!({"name": args["name"], "adapter": args["adapter"], "conf": conf}),
            )
            .await
            .map_err(|_| "Could not add the pasted WireGuard profile.".into())
        }
        "add_network_file" => {
            let file = core_call(&core.0, "read_text_file", json!({"path":args["path"]}))
                .await
                .map_err(|_| "Could not read the selected WireGuard profile.")?;
            let conf = file["text"]
                .as_str()
                .filter(|conf| !conf.trim().is_empty())
                .ok_or("The selected WireGuard profile is empty.")?;
            core_call(
                &core.0,
                "add_network",
                json!({"name":args["name"], "adapter":args["adapter"], "conf":conf}),
            )
            .await
            .map_err(|_| "Could not add the selected WireGuard profile.".into())
        }
        "export_network_file" => {
            let file = core_call(&core.0, "export_conf", json!({"id":args["id"]}))
                .await
                .map_err(|_| "No WireGuard profile is available for this network.")?;
            let conf = file["conf"]
                .as_str()
                .filter(|conf| !conf.trim().is_empty())
                .ok_or("No WireGuard profile is available for this network.")?;
            core_call(
                &core.0,
                "save_text_file",
                json!({"path":args["path"], "text":conf}),
            )
            .await
            .map_err(|_| "Could not save the WireGuard profile.".into())
        }
        "save_app_rule" | "enable_app_rule" | "system_wide" => {
            let result = core_call(&core.0, command, args.clone()).await?;
            if result["needsAdmin"] == true {
                let whole = (command == "system_wide").then(|| args["on"] == true);
                crate::elevate(app.clone(), core, whole).await?;
            }
            Ok(result)
        }
        _ if shell_result(command) || core_action(command) => {
            core_call(&core.0, command, args.clone()).await
        }
        _ => Err("This action is available in the main TwinTunnel window.".into()),
    }
}

fn core_action(command: &str) -> bool {
    matches!(
        command,
        "add_network"
            | "warp_network"
            | "remove_network"
            | "update_network"
            | "network_preset"
            | "set_budget"
            | "reset_budget"
            | "temporary_pause"
            | "temporary_speed"
            | "set_slow_mode"
            | "set_protect_realtime"
            | "save_profile"
            | "remove_profile"
            | "save_rule"
            | "remove_rule"
            | "remove_app_rule"
            | "speedtest_start"
            | "speedtest_stop"
            | "apply_weights"
            | "set_startup"
            | "remove_admin_tasks"
            | "set_torrent_default_app"
            | "set_prevent_sleep"
            | "set_allow_direct"
            | "set_listen"
            | "set_ask_download_folder"
            | "set_download_dir"
            | "set_download_categories"
            | "import_indexers_file"
            | "export_indexers_file"
            | "set_ui_language"
            | "set_download_settings"
            | "set_torrent_settings"
            | "export_settings"
            | "import_settings"
            // @personal-begin
            | "search_settings"
            | "set_search_provider"
            | "set_search_options"
            | "forget_search"
            | "save_indexer"
            | "remove_indexer"
            | "set_indexer_on"
            | "bookmark"
            | "import_bookmarks"
            | "search"
            | "export_bookmarks"
            | "download_hit"
            // @personal-end
            | "add_download"
            | "add_torrent_path"
            | "download_preview"
            | "folder_space"
            | "torrent_detail"
            | "confirm_torrent"
            | "pause_download"
            | "resume_download"
            | "replace_link"
            | "all_downloads"
            | "bulk_downloads"
            | "set_download_networks"
            | "reorder_download"
            | "configure_http"
            | "move_download"
            | "force_start"
            | "set_file_priority"
            | "set_torrent_limits"
            | "remove_download"
            | "download_path"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_snapshots_keep_live_transient_values() {
        let mut state = json!({
            "live": true, "reducedMotion": true, "alwaysRotateGlobes": true,
            "smoothSpeedChart": true, "desktopTheme": "midnight",
            // @personal-begin
            "notice": "Message", "search": {"busy": true},
            // @personal-end
            // @public: "notice": "Message",
            "transfer": {"openDownloads": true}, "shellResults": {"programs": ["app.exe"]},
            "downloads": [{"id": "old"}],
        });
        merge_snapshot(
            &mut state,
            json!({"downloads": [{"id": "new"}], "system": {"on": false}}),
            &mut NetworkOrder::default(),
        );
        assert_eq!(state["downloads"][0]["id"], "new");
        assert_eq!(state["system"]["on"], false);
        assert_eq!(state["live"], true);
        assert_eq!(state["reducedMotion"], true);
        assert_eq!(state["alwaysRotateGlobes"], true);
        assert_eq!(state["smoothSpeedChart"], true);
        assert_eq!(state["desktopTheme"], "midnight");
        assert_eq!(state["notice"], "Message");
        // @personal-begin
        assert_eq!(state["search"]["busy"], true);
        // @personal-end
        assert_eq!(state["transfer"]["openDownloads"], true);
        assert_eq!(state["shellResults"]["programs"][0], "app.exe");
    }

    fn network_order_test_dir() -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "twintunnel-network-order-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn network_order_survives_reload_and_membership_changes() {
        let dir = network_order_test_dir();
        let path = dir.join(NETWORK_ORDER_FILE);
        let mut order = NetworkOrder::load(&path).await.unwrap();
        let original = json!({
            "links": [
                {"id": "a", "color": "#60a5fa"},
                {"id": "b", "color": "#34d399"},
                {"id": "c", "color": "#f472b6"},
            ],
            "settings": {"allowDirect": false},
            "apps": [{"networks": ["b", "a"]}],
            "downloads": [{"networks": ["a", "c"]}],
        });
        let mut state = json!({});
        assert!(!merge_snapshot(&mut state, original.clone(), &mut order));
        assert!(!path.exists());
        let args = json!({"id": "a", "target": "c"});
        assert_eq!(order.reorder(&path, &mut state, &args).await, Ok(true));
        assert_eq!(
            NetworkOrder::load(&path).await.unwrap().ids,
            ["b", "c", "a"]
        );
        assert_eq!(model::network_ids(&state), ["b", "c", "a"]);
        assert_eq!(state["links"][2], original["links"][0]);

        let mut order = NetworkOrder::load(&path).await.unwrap();
        let mut refreshed = original.clone();
        let links = refreshed["links"].as_array_mut().unwrap();
        links.remove(1);
        links.insert(0, json!({"id": "d", "color": "#ffffff", "up": 55}));
        links.push(json!({"id": "e", "color": "#111111"}));
        assert!(merge_snapshot(&mut state, refreshed.clone(), &mut order));
        assert_eq!(model::network_ids(&state), ["c", "a", "d", "e"]);
        assert_eq!(state["links"][2], refreshed["links"][0]);
        for key in ["settings", "apps", "downloads"] {
            assert_eq!(state[key], original[key]);
        }
        NetworkOrder::save(&path, order.ids.clone()).await.unwrap();
        assert_eq!(
            NetworkOrder::load(&path).await.unwrap().ids,
            ["c", "a", "d", "e"]
        );
        assert!(!merge_snapshot(&mut state, refreshed, &mut order));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[tokio::test]
    async fn network_order_failures_and_noops_leave_the_display_unchanged() {
        let dir = network_order_test_dir();
        let path = dir.join(NETWORK_ORDER_FILE);
        let original = json!({"links": [{"id": "a"}, {"id": "b"}]});
        let mut state = original.clone();
        let mut order = NetworkOrder::default();
        order.reconcile(&mut state);

        let noop = json!({"id": "a", "target": "a"});
        assert_eq!(order.reorder(&path, &mut state, &noop).await, Ok(false));
        let stale = json!({"id": "a", "target": "missing"});
        assert_eq!(
            order.reorder(&path, &mut state, &stale).await,
            Err(model::NETWORK_ORDER_STALE)
        );
        assert!(!path.exists());

        std::fs::create_dir(&path).unwrap();
        let move_args = json!({"id": "a", "target": "b"});
        assert_eq!(
            order.reorder(&path, &mut state, &move_args).await,
            Err(NETWORK_ORDER_SAVE_FAILED)
        );
        assert_eq!(state, original);
        assert_eq!(order.ids, ["a", "b"]);
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "invalid").unwrap();
        assert!(matches!(
            NetworkOrder::load(&path).await,
            Err(NETWORK_ORDER_READ_FAILED)
        ));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn motion_preferences_are_independent_and_require_the_exact_trimmed_value() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("twintunnel-motion-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let globe = dir.join(GLOBE_MOTION_FILE);
        let speed_chart = dir.join(SPEED_CHART_MOTION_FILE);
        assert!(!always_animate(&dir, GLOBE_MOTION_FILE));
        assert!(!always_animate(&dir, SPEED_CHART_MOTION_FILE));
        for invalid in [
            b"".as_slice(),
            b"Always",
            b"always rotate",
            b"always\nfalse",
            b"\xff",
        ] {
            std::fs::write(&speed_chart, invalid).unwrap();
            assert!(!always_animate(&dir, SPEED_CHART_MOTION_FILE));
        }
        std::fs::write(&speed_chart, " \talways\r\n").unwrap();
        assert!(always_animate(&dir, SPEED_CHART_MOTION_FILE));
        assert!(!always_animate(&dir, GLOBE_MOTION_FILE));
        std::fs::remove_file(speed_chart).unwrap();

        std::fs::write(&globe, "always").unwrap();
        assert!(always_animate(&dir, GLOBE_MOTION_FILE));
        assert!(!always_animate(&dir, SPEED_CHART_MOTION_FILE));
        std::fs::remove_file(globe).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn desktop_theme_preference_defaults_and_round_trips() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("twintunnel-theme-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(read_desktop_theme(&dir), Ok(DesktopTheme::Midnight));
        save_desktop_theme(&dir, DesktopTheme::Midnight).unwrap();
        assert_eq!(read_desktop_theme(&dir), Ok(DesktopTheme::Midnight));
        save_desktop_theme(&dir, DesktopTheme::Classic).unwrap();
        assert_eq!(read_desktop_theme(&dir), Ok(DesktopTheme::Classic));
        std::fs::write(dir.join(THEME_FILE), "invalid").unwrap();
        assert!(read_desktop_theme(&dir).is_err());
        std::fs::remove_file(dir.join(THEME_FILE)).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[tokio::test]
    async fn replies_accumulate_before_the_next_native_frame() {
        let (send, mut receive) = mpsc::channel(QUEUE);
        let mut state = json!({"live": true});
        // @personal-begin
        send.send(Update::Started("search"))
            .await
            .map_err(|_| ())
            .unwrap();
        send.send(Update::Finished(
            Action("search", json!({})),
            Ok(json!({"hits": ["result"]})),
        ))
        .await
        .map_err(|_| ())
        .unwrap();
        // @personal-end
        send.send(Update::Finished(
            Action("inspect_backup", json!({"path": "example.ttbackup"})),
            Ok(json!({"networks": 2})),
        ))
        .await
        .map_err(|_| ())
        .unwrap();
        drop(send);
        while let Some(update) = receive.recv().await {
            apply_update(&mut state, update);
        }
        // @personal-begin
        assert_eq!(state["search"]["busy"], false);
        assert_eq!(state["search"]["hits"][0], "result");
        // @personal-end
        assert_eq!(
            state["shellResults"]["inspect_backup"]["path"],
            "example.ttbackup"
        );
        assert_eq!(state["shellResults"]["inspect_backup"]["networks"], 2);
        assert!(shell_result("inspect_backup"));
        assert!(shell_result("speedtest_weights"));
        assert!(core_action("apply_weights"));
        // @personal-begin
        assert!(private_error("save_indexer").is_some());
        // @personal-end
        assert!(!core_action("export_conf"));
    }
}
