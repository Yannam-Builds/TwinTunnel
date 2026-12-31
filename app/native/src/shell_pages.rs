use crate::{
    locale::Language,
    model::{Action, DesktopTheme},
    transfers::{pick_path, Picker},
    ui::{
        action_button, combo_chevron, headline, medium, motion_time, numeric, numeric_font,
        page_header, paint_icon, palette, panel, semibold, tight_semibold, toggle, Page,
    },
};
use eframe::egui::{
    self, Align, Color32, ComboBox, Layout, Response, RichText, ScrollArea, TextEdit, Ui,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const GREEN: Color32 = Color32::from_rgb(74, 222, 128);
const AMBER: Color32 = Color32::from_rgb(252, 205, 107);
const RED: Color32 = Color32::from_rgb(248, 113, 113);
const BLUE: Color32 = Color32::from_rgb(96, 165, 250);

#[derive(Default)]
pub struct ShellPages {
    modal: Option<Form>,
    previous: Option<Page>,
    temporary_kbps: String,
    temporary_minutes: u64,
    settings: Option<Preferences>,
}

enum Form {
    App(AppDraft),
    AddNetwork(NewNetwork),
    Network(NetworkDraft),
    RemoveNetwork(String, String, bool),
    Endpoint(Endpoint),
    Backup {
        path: String,
        include_downloads: bool,
        importing: bool,
    },
    SpeedWeights,
}

#[derive(Default)]
struct AppDraft {
    id: String,
    name: String,
    path: String,
    folder: bool,
    filter: String,
    networks: BTreeSet<String>,
    fallback: bool,
    enabled: bool,
}

impl AppDraft {
    fn from_value(app: &Value) -> Self {
        Self {
            id: string(app, "id").into(),
            name: string(app, "name").into(),
            path: string(app, "path").into(),
            folder: flag(app, "folder"),
            networks: list(app, "networks")
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            fallback: flag(app, "fallback"),
            enabled: flag(app, "enabled"),
            ..Self::default()
        }
    }

    fn rule(&self, networks: &[&str]) -> Value {
        json!({"id": self.id, "name": self.name, "path": self.path, "folder": self.folder,
            "networks": networks, "fallback": self.fallback, "children": false, "enabled": self.enabled})
    }

    fn select(&mut self, path: String, name: String, folder: bool) {
        self.path = path;
        self.name = name;
        self.folder = folder;
    }
}

#[derive(Default)]
struct NewNetwork {
    adapter: String,
    name: String,
    mode: String,
    config: Option<ConfigInput>,
}

enum ConfigInput {
    File(String),
    Paste(String),
    PreviewPaste,
}

struct NetworkDraft {
    id: String,
    name: String,
    priority: String,
    down: String,
    up: String,
    hotspot: bool,
    health_target: String,
    color: String,
    budget_available: bool,
    limit: String,
    day: u64,
}

struct Endpoint {
    id: String,
    name: String,
    port: String,
    route: String,
    fallback: bool,
    site: bool,
}

struct Preferences {
    dir: String,
    folder_rules: String,
    listen: String,
    max_http: String,
    days: [bool; 7],
    schedule: bool,
    start: String,
    end: String,
    down: u64,
    up: u64,
    max_torrents: u64,
    ratio: String,
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map(Vec::as_slice).unwrap_or_default()
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn number(value: &Value, key: &str) -> u64 {
    value[key].as_u64().unwrap_or_default()
}

fn flag(value: &Value, key: &str) -> bool {
    value[key] == true
}

fn emit(out: &mut Vec<Action>, command: &'static str, args: Value) {
    out.push(Action(command, args));
}

fn select_path(kind: Picker, initial: Option<&str>) -> Option<String> {
    pick_path(kind, initial.filter(|s| !s.is_empty()).map(Path::new))
        .map(|path| path.to_string_lossy().into_owned())
}

fn display_name(path: &str, folder: bool) -> String {
    let component = path
        .rsplit(['\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(path);
    if folder {
        component.to_owned()
    } else {
        component
            .strip_suffix(".exe")
            .unwrap_or(component)
            .to_owned()
    }
}

fn path_key(path: &str) -> String {
    path.replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn colored(ui: &mut Ui, label: impl Into<String>, color: Color32) -> Response {
    ui.label(RichText::new(label).size(13.0).color(color))
}

fn muted(ui: &mut Ui, label: impl Into<String>) -> Response {
    let colors = palette(ui);
    colored(ui, label, colors.muted)
}

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    card_padding(ui, egui::Margin::same(19), add);
}

fn card_padding(ui: &mut Ui, padding: egui::Margin, add: impl FnOnce(&mut Ui)) {
    let frame = panel(ui).inner_margin(padding);
    full_width(ui, frame, add);
}

fn globe_card_fill(surface: Color32) -> Color32 {
    surface.gamma_multiply(0.68)
}

fn globe_card(ui: &mut Ui, padding: egui::Margin, add: impl FnOnce(&mut Ui)) {
    let fill = globe_card_fill(palette(ui).surface);
    let frame = panel(ui).fill(fill).inner_margin(padding);
    full_width(ui, frame, add);
}

const COMPACT_GLOBE_WIDTH: f32 = 970.0;

fn globe_side_space(width: f32, growth: f32, fraction: f32) -> f32 {
    ((width - COMPACT_GLOBE_WIDTH) * growth).clamp(0.0, width * fraction)
}

fn globe_right_column(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let mut bounds = ui.available_rect_before_wrap();
    bounds.min.x += globe_side_space(bounds.width(), 1.15, 0.34);
    ui.scope_builder(egui::UiBuilder::new().max_rect(bounds), |ui| {
        ui.set_width(bounds.width());
        add(ui);
    });
}

fn network_speed_column(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    let width = width - globe_side_space(width, 1.4, 0.35);
    ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        add(ui);
    });
}

fn section(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    full_width(
        ui,
        egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8)),
        add,
    );
}

fn full_width(ui: &mut Ui, frame: egui::Frame, add: impl FnOnce(&mut Ui)) {
    frame.show(ui, |ui| {
        let width = ui.available_width();
        ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui);
        });
    });
}

fn faint(ui: &mut Ui, label: impl Into<String>, size: f32) -> Response {
    let colors = palette(ui);
    ui.label(RichText::new(label).size(size).color(colors.faint))
}

fn button(ui: &mut Ui, label: &str, tip: &str) -> bool {
    ui.add(action_button(label, false))
        .on_hover_text(tip)
        .clicked()
}

fn primary(ui: &mut Ui, label: &str, tip: &str, enabled: bool) -> bool {
    ui.add_enabled(enabled, action_button(label, true))
        .on_hover_text(tip)
        .on_disabled_hover_text(tip)
        .clicked()
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(semibold(text, 14.0));
}

fn input(ui: &mut Ui, value: &mut String, width: f32, hint: &str, tip: &str) -> Response {
    ui.add(edit_box(value, hint).desired_width((width - 22.0).max(0.0)))
        .on_hover_text(tip)
}

fn edit_box<'a>(value: &'a mut String, hint: &str) -> TextEdit<'a> {
    TextEdit::singleline(value)
        .hint_text(hint)
        .vertical_align(Align::Center)
        .margin(egui::Margin::symmetric(11, 8))
        .min_size(egui::vec2(0.0, 36.0))
}

fn confirm(ui: &mut Ui, label: &str, tip: &str, valid: bool) -> bool {
    let mut submit = false;
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if primary(ui, label, tip, valid) {
            submit = true;
            ui.close();
        }
        if button(ui, "Cancel", "Close this dialog.") {
            ui.close();
        }
    });
    submit
}

fn status(link: &Value, muted: Color32) -> (&'static str, Color32) {
    match string(&link["state"], "kind") {
        "up" => ("Connected", GREEN),
        "paused" if flag(link, "temporarilyPaused") => ("Temporarily paused", AMBER),
        "paused" => ("Paused", muted),
        "no_adapter" => ("Adapter disconnected", AMBER),
        "connecting" => ("Connecting", AMBER),
        "no_internet" => ("No internet", AMBER),
        "capped" => ("Data limit reached", AMBER),
        "error" => ("Error", RED),
        _ => ("Waiting for a connection", muted),
    }
}

fn color(link: &Value) -> Color32 {
    u32::from_str_radix(string(link, "color").trim_start_matches('#'), 16)
        .map(|rgb| Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
        .unwrap_or(BLUE)
}

fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 14.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

fn rate(bytes: u64) -> String {
    match bytes {
        0..=1_023 => format!("{bytes} B/s"),
        1_024..=1_048_575 => format!("{:.0} KB/s", bytes as f64 / 1_024.0),
        _ => format!("{:.1} MB/s", bytes as f64 / 1_048_576.0),
    }
}

fn items_by_columns(ui: &mut Ui, count: usize, minimum: f32, draw: impl FnMut(&mut Ui, usize)) {
    let mut draw = draw;
    if ui.available_width() < minimum * 2.0 + 16.0 {
        for index in 0..count {
            draw(ui, index);
            ui.add_space(16.0);
        }
        return;
    }
    for index in (0..count).step_by(2) {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            ui.columns(2, |cols| {
                draw(&mut cols[0], index);
                if index + 1 < count {
                    draw(&mut cols[1], index + 1);
                }
            });
        });
        ui.add_space(16.0);
    }
}

impl ShellPages {
    pub fn show(&mut self, ui: &mut Ui, page: Page, state: &Value, out: &mut Vec<Action>) {
        if page != self.previous.unwrap_or(Page::Overview) {
            self.previous = Some(page);
            if page == Page::Networks && flag(state, "live") {
                emit(out, "speedtest_status", json!({}));
            }
            if page == Page::Settings {
                self.settings = None;
                if flag(state, "live") {
                    for command in [
                        "startup_status",
                        "admin_status",
                        "extension_info",
                        "bridge_status",
                        "torrent_default_app",
                    ] {
                        emit(out, command, json!({}));
                    }
                }
            }
        }
        if flag(state, "restartRequired") {
            page_header(
                ui,
                "Restart required",
                "The restored settings will load when TwinTunnel restarts.",
                None,
            );
            if primary(
                ui,
                "Restart TwinTunnel",
                "Restart and load the restored settings.",
                true,
            ) {
                emit(out, "restart", json!({}));
            }
            return;
        }
        ScrollArea::vertical()
            .id_salt(page as u8)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.spacing_mut().item_spacing.x = 12.0;
                match page {
                    Page::Networks => self.networks(ui, state, out),
                    Page::WholePc => globe_right_column(ui, |ui| whole_pc(ui, state, out)),
                    Page::OtherApps => globe_right_column(ui, |ui| self.apps(ui, state, out)),
                    Page::Settings => self.settings(ui, state, out),
                    _ => {}
                }
                ui.add_space(48.0);
            });
        if let Some(form) = &mut self.modal {
            let width = (ui.available_width() - 32.0).clamp(430.0, 650.0);
            let max_height = (ui.ctx().content_rect().height() - 90.0).max(360.0);
            let modal = egui::Modal::new(ui.id().with("shell-form")).show(ui.ctx(), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 11.0;
                ScrollArea::vertical().max_height(max_height).show(ui, |ui| match form {
                    Form::App(draft) => app_form(ui, draft, state, out),
                    Form::AddNetwork(draft) => add_network_form(ui, draft, state, out),
                    Form::Network(draft) => network_form(ui, draft, out),
                    Form::RemoveNetwork(id, name, vpn) => {
                        ui.label(headline(format!("Remove {name}?")));
                        muted(ui, if *vpn {
                            "TwinTunnel will stop this tunnel and delete its local WireGuard config."
                        } else {
                            "TwinTunnel will remove this network from automatic routing and its program rules."
                        });
                        if confirm(ui, "Remove", "Remove this network.", true) {
                            emit(out, "remove_network", json!({"id": id}));
                        }
                    }
                    Form::Endpoint(draft) => endpoint_form(ui, draft, list(state, "links"), out),
                    Form::Backup { path, include_downloads, importing } => {
                        ui.label(headline(if *importing { "Restore settings" } else { "Back up settings" }));
                        muted(ui, if *importing {
                            "Restoring replaces your networks and settings. TwinTunnel first saves and verifies an unencrypted recovery copy in the app’s backups folder."
                        } else {
                            "This unencrypted backup can contain VPN private keys and download details. Store it somewhere private."
                        });
                        muted(ui, path.as_str());
                        let info = &state["shellResults"]["inspect_backup"];
                        let inspected = info["path"] == *path && info["version"].is_string();
                        if *importing {
                            if inspected {
                                muted(ui, format!("TwinTunnel {} backup · {} networks", string(info, "version"), number(info, "networks")));
                                if flag(info, "includesDownloads") {
                                    muted(ui, format!("This also replaces the download list with {} saved downloads.", number(info, "downloads")));
                                } else {
                                    muted(ui, "Your current download list will be kept.");
                                }
                                let omitted = number(info, "recoveryOmissions");
                                if omitted > 0 {
                                    colored(ui, format!("Partial recovery only. The recovery copy will omit {omitted} current network(s) with missing or unreadable VPN configs."), RED);
                                }
                                muted(ui, "Restart TwinTunnel after restoring to load the backup.");
                            } else if info["path"] == *path && info["error"].is_string() {
                                colored(ui, string(info, "error"), RED);
                            } else {
                                muted(ui, "Waiting for the backup to be verified…");
                            }
                        }
                        if !*importing {
                            ui.checkbox(include_downloads, "Include the download list")
                                .on_hover_text("Include download metadata and the queue so downloads can resume after restore.");
                        }
                        let caption = if *importing { "Restore" } else { "Export" };
                        let tip = if *importing { "Replace current settings from this backup." } else { "Write this settings backup to disk." };
                        if confirm(ui, caption, tip, !*importing || inspected) {
                            emit(out, if *importing { "import_settings" } else { "export_settings" },
                                json!({"path": path.trim(), "includeDownloads": include_downloads,
                                    "recoveryOmissions": number(info, "recoveryOmissions")}));
                        }
                    }
                    Form::SpeedWeights => {
                        ui.label(headline("Use the measured speeds"));
                        muted(ui, "Set each network’s share of new connections based on its measured download speed.");
                        let weights = list(&state["shellResults"], "speedtest_weights");
                        for row in weights {
                            egui::Sides::new().show(ui, |ui| muted(ui, string(row, "name")), |ui| {
                                muted(ui, format!("{}× → {}×", row["current"], row["proposed"]));
                            });
                        }
                        let changed = weights.len() >= 2 && weights.iter().any(|row| row["current"] != row["proposed"]);
                        if confirm(ui, "Apply", "Apply only the network shares shown here.", changed) {
                            let weights = weights.iter().map(|row| (string(row, "id").to_owned(), row["proposed"].clone()))
                                .collect::<serde_json::Map<_, _>>();
                            emit(out, "apply_weights", json!({"weights": weights}));
                        }
                    }
                });
            });
            if modal.should_close() {
                self.modal = None;
            }
        }
    }

    pub fn leave(&mut self) {
        self.previous = None;
        self.modal = None;
    }

    fn apps(&mut self, ui: &mut Ui, state: &Value, out: &mut Vec<Action>) {
        let colors = palette(ui);
        let links = list(state, "links");
        let apps = list(state, "apps");
        page_header(ui, Language::from_state(state).page(Page::OtherApps), "Choose which networks a program uses. Programs with a SOCKS5 proxy setting can also be pointed at TwinTunnel themselves.", None);
        section(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::Sides::new().height(32.0).show(
                ui,
                |ui| {
                    small_icon(ui, Icon::Route, colors.muted);
                    title(ui, "Route a program");
                },
                |ui| {
                    let tip = if links.is_empty() {
                        "Add a network first."
                    } else {
                        "Pick an app or folder and the networks it should use."
                    };
                    if ui
                        .add_enabled(
                            !links.is_empty(),
                            action_button("+  Add program", apps.is_empty())
                                .min_size(egui::vec2(124.0, 32.0)),
                        )
                        .on_hover_text(tip)
                        .on_disabled_hover_text(tip)
                        .clicked()
                    {
                        emit(out, "programs", json!({}));
                        self.modal = Some(Form::App(AppDraft {
                            enabled: true,
                            ..Default::default()
                        }));
                    }
                },
            );
            ui.add_space(6.0);
            let scope = if flag(&state["system"], "on") {
                "Whole PC is on, so traffic outside these rules uses the Whole PC route."
            } else {
                "With Whole PC off, other programs keep their normal route unless configured to use the local proxy."
            };
            paragraph(ui, &format!("Enabled executable rules take precedence over the deepest matching folder. Folder detection is best effort. Disabling a rule can let a folder rule apply. “Filter applied” means Windows accepted the executable’s firewall filters. Local traffic is exempt. {scope}"), 768.0, 12.0, 19.5, colors.muted);
            if !apps.is_empty() {
                ui.add_space(16.0);
                inset(ui, |ui| {
                    for (index, item) in apps.iter().enumerate() {
                        if index > 0 {
                            let line = ui
                                .allocate_exact_size(
                                    egui::vec2(ui.available_width(), 1.0),
                                    egui::Sense::hover(),
                                )
                                .0;
                            ui.painter().rect_filled(line, 0, colors.line);
                        }
                        ui.push_id(string(item, "id"), |ui| {
                            program_row(ui, item, state, out, &mut self.modal);
                        });
                    }
                });
            }
            for key in ["error", "warning"] {
                if apps.iter().any(|app| flag(app, "enabled")) {
                    if let Some(message) = state["system"][key].as_str() {
                        colored(ui, message, if key == "error" { RED } else { AMBER });
                    }
                }
            }
        });
        if let Some(error) = state["proxyError"].as_str() {
            colored(ui, error, RED);
        }
        ui.add_space(16.0);
        let (host, port) = string(&state["settings"], "listen")
            .rsplit_once(':')
            .unwrap_or(("127.0.0.1", "1080"));
        if ui.available_width() >= 730.0 {
            let right = (ui.available_width() - 356.0).max(0.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                ui.allocate_ui_with_layout(
                    egui::vec2(340.0, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(340.0);
                        proxy_details(ui, host, port);
                    },
                );
                ui.allocate_ui_with_layout(
                    egui::vec2(right, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(right);
                        qbittorrent(ui, host, port);
                    },
                );
            });
        } else {
            proxy_details(ui, host, port);
            ui.add_space(16.0);
            qbittorrent(ui, host, port);
        }
        ui.add_space(16.0);
        items_by_columns(ui, 2, 310.0, |ui, index| {
            let site = index == 1;
            let rows = list(state, if site { "rules" } else { "profiles" });
            globe_card(ui, egui::Margin::same(19), |ui| {
                egui::Sides::new().show(
                    ui,
                    |ui| title(ui, if site { "Pin a site" } else { "Proxy profiles" }),
                    |ui| {
                        if button(
                            ui,
                            if site { "+ Add rule" } else { "+ Add profile" },
                            "Set up a route through TwinTunnel.",
                        ) {
                            self.modal = Some(Form::Endpoint(Endpoint {
                                id: String::new(),
                                name: String::new(),
                                port: String::new(),
                                route: if site { "same" } else { "auto" }.into(),
                                fallback: false,
                                site,
                            }));
                        }
                    },
                );
                muted(
                    ui,
                    if site {
                        "Set a route for a hostname or IP address. Whole PC matches IP address rules."
                    } else {
                        "Give an app its own SOCKS5 port with a preset route."
                    },
                );
                for item in rows {
                    ui.separator();
                    ui.push_id(string(item, "id"), |ui| {
                        egui::Sides::new().shrink_left().wrap().show(
                            ui,
                            |ui| {
                                ui.vertical(|ui| {
                                    let name = string(item, if site { "host" } else { "name" });
                                    ui.label(semibold(name, 14.0));
                                    let route = route_name(&item["route"], links);
                                    if site {
                                        muted(ui, route);
                                    } else {
                                        muted(
                                            ui,
                                            format!("{host}:{} · {route}", number(item, "port")),
                                        );
                                    }
                                    if let Some(error) = item["error"].as_str() {
                                        colored(ui, error, RED);
                                    }
                                });
                            },
                            |ui| {
                                ui.horizontal(|ui| {
                                    if !site
                                        && button(
                                            ui,
                                            "Copy port",
                                            "Copy this profile’s SOCKS5 port.",
                                        )
                                    {
                                        ui.ctx().copy_text(number(item, "port").to_string());
                                    }
                                    if button(ui, "Edit", "Change this route.") {
                                        let route = &item["route"];
                                        self.modal = Some(Form::Endpoint(Endpoint {
                                            id: string(item, "id").into(),
                                            name: string(item, if site { "host" } else { "name" })
                                                .into(),
                                            port: number(item, "port").to_string(),
                                            route: string(
                                                route,
                                                if route["kind"] == "link" {
                                                    "id"
                                                } else {
                                                    "kind"
                                                },
                                            )
                                            .into(),
                                            fallback: flag(route, "fallback"),
                                            site,
                                        }));
                                    }
                                    if button(ui, "Remove", "Remove this route.") {
                                        emit(
                                            out,
                                            if site {
                                                "remove_rule"
                                            } else {
                                                "remove_profile"
                                            },
                                            json!({"id": item["id"]}),
                                        );
                                    }
                                });
                            },
                        );
                    });
                }
            });
        });
    }
}

fn paragraph(
    ui: &mut Ui,
    copy: &str,
    max_width: f32,
    size: f32,
    leading: f32,
    color: Color32,
) -> Response {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = max_width.min(ui.available_width()).max(1.0);
    job.append(
        copy,
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(size),
            color,
            line_height: Some(leading),
            ..Default::default()
        },
    );
    ui.add(egui::Label::new(job).wrap())
}

fn described_control(
    ui: &mut Ui,
    heading: &str,
    description: &str,
    control_size: egui::Vec2,
    control: impl FnOnce(&mut Ui),
) {
    let colors = palette(ui);
    let width = (ui.available_width() - control_size.x - ui.spacing().item_spacing.x).max(1.0);
    let galley = |text: RichText| {
        egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            width,
            egui::TextStyle::Body,
        )
    };
    let title = galley(medium(heading, 14.0));
    let copy = galley(RichText::new(description).size(13.0).color(colors.muted));
    let spacing = 3.0;
    egui::Sides::new()
        .height((title.size().y + spacing + copy.size().y).max(control_size.y))
        .shrink_left()
        .show(
            ui,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = spacing;
                    ui.label(title);
                    ui.label(copy);
                });
            },
            control,
        );
}

#[derive(Clone, Copy)]
enum Icon {
    Route,
    Edit,
    Remove,
    Copy,
    Folder,
    Warning,
    Info,
}

fn paint_small(painter: &egui::Painter, center: egui::Pos2, icon: Icon, color: Color32) {
    let stroke = egui::Stroke::new(1.1_f32, color);
    let at = |x, y| center + egui::vec2(x, y);
    let path = |points: &[(f32, f32)]| {
        painter.add(egui::Shape::line(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            stroke,
        ));
    };
    let rectangle = |x, y, width, height| {
        painter.rect_stroke(
            egui::Rect::from_min_size(at(x, y), egui::vec2(width, height)),
            1,
            stroke,
            egui::StrokeKind::Inside,
        );
    };
    match icon {
        Icon::Route => {
            painter.circle_stroke(at(-4.5, -4.0), 2.0, stroke);
            painter.circle_stroke(at(4.5, 4.0), 2.0, stroke);
            path(&[
                (-2.5, -4.0),
                (4.0, -4.0),
                (5.5, -2.0),
                (4.0, 0.0),
                (-4.0, 0.0),
                (-5.5, 2.0),
                (-4.0, 4.0),
                (2.5, 4.0),
            ]);
        }
        Icon::Edit => {
            path(&[
                (-5.5, 5.5),
                (-4.6, 2.0),
                (3.9, -6.0),
                (6.0, -3.9),
                (-2.0, 4.6),
                (-5.5, 5.5),
            ]);
            path(&[(2.0, -4.0), (4.0, -2.0)]);
        }
        Icon::Remove => {
            path(&[(-6.0, -3.5), (6.0, -3.5)]);
            path(&[(-2.5, -3.5), (-2.5, -5.0), (2.5, -5.0), (2.5, -3.5)]);
            path(&[(-4.5, -3.5), (-3.5, 5.5), (3.5, 5.5), (4.5, -3.5)]);
            path(&[(-1.5, -1.5), (-1.5, 3.0)]);
            path(&[(1.5, -1.5), (1.5, 3.0)]);
        }
        Icon::Copy => {
            rectangle(-2.5, -2.5, 8.0, 8.0);
            path(&[
                (-4.5, 3.0),
                (-5.5, 2.0),
                (-5.5, -4.5),
                (-4.5, -5.5),
                (2.0, -5.5),
                (3.0, -4.5),
            ]);
        }
        Icon::Folder => {
            path(&[
                (-6., 4.5),
                (-6., -4.5),
                (-1., -4.5),
                (0.5, -2.5),
                (6., -2.5),
                (6., 4.5),
                (-6., 4.5),
            ]);
        }
        Icon::Warning => {
            path(&[(0., -6.), (6.5, 5.5), (-6.5, 5.5), (0., -6.)]);
            path(&[(0., -2.3), (0., 1.6)]);
            painter.circle_filled(at(0., 3.5), 0.65, color);
        }
        Icon::Info => {
            painter.circle_stroke(center, 5.5, stroke);
            painter.circle_filled(at(0.0, -2.0), 0.7, color);
            path(&[(0.0, 0.0), (0.0, 2.7)]);
        }
    }
}

fn small_icon(ui: &mut Ui, icon: Icon, ink: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
    paint_small(ui.painter(), rect.center(), icon, ink);
}

fn icon_button(ui: &mut Ui, icon: Icon, label: &str, size: egui::Vec2, framed: bool) -> bool {
    let colors = palette(ui);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let hovered = response.hovered() || response.has_focus();
    if framed || hovered {
        ui.painter().rect_filled(
            rect,
            6,
            if hovered {
                Color32::from_gray(35)
            } else {
                colors.raised
            },
        );
        if framed || response.has_focus() {
            ui.painter().rect_stroke(
                rect,
                6,
                egui::Stroke::new(
                    1.0_f32,
                    if response.has_focus() {
                        colors.faint
                    } else {
                        colors.line
                    },
                ),
                egui::StrokeKind::Inside,
            );
        }
    }
    paint_small(
        ui.painter(),
        rect.center(),
        icon,
        if hovered || framed {
            Color32::WHITE
        } else {
            colors.muted
        },
    );
    response.on_hover_text(label).clicked()
}

fn inset(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
}

fn protection_label(item: &Value) -> &'static str {
    if !flag(item, "enabled") { return "Off"; }
    match string(item, "protection") {
        "protected" if flag(item, "running") && !flag(item, "folder") && !flag(item, "fallback") => "Filter applied",
        "best_effort" => "Best effort",
        "fallback" => "Fallback allowed",
        "requested" => "Protection requested",
        _ => "Protection unavailable",
    }
}

fn program_row(
    ui: &mut Ui,
    item: &Value,
    state: &Value,
    out: &mut Vec<Action>,
    modal: &mut Option<Form>,
) {
    let colors = palette(ui);
    let links = list(state, "links");
    let on = flag(item, "enabled");
    let protection = protection_label(item);
    let verified = protection == "Filter applied" && !item["error"].is_string()
        && !state["system"]["error"].is_string() && !state["system"]["warning"].is_string();
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(13, 0))
        .show(ui, |ui| {
            egui::Sides::new().height(55.0).shrink_left().show(
                ui,
                |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    dot(
                        ui,
                        if !on {
                            colors.faint
                        } else if verified {
                            GREEN
                        } else {
                            AMBER
                        },
                    );
                    let width = ui.available_width();
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, 36.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            let name = string(item, "name");
                            let caption = if flag(item, "folder") {
                                format!("{name} · Folder")
                            } else {
                                name.to_owned()
                            };
                            ui.add(egui::Label::new(RichText::new(caption).size(14.0)).truncate())
                                .on_hover_text(string(item, "path"));
                            let selected = list(item, "networks")
                                .iter()
                                .filter_map(|id| links.iter().find(|link| link["id"] == *id))
                                .map(|link| string(link, "name"))
                                .collect::<Vec<_>>()
                                .join(" + ");
                            let selected = if selected.is_empty() {
                                "Its networks were removed".to_owned()
                            } else {
                                selected
                            };
                            let fallback = if !flag(item, "fallback") {
                                ""
                            } else if flag(&state["system"], "on") {
                                ", Whole PC if they can’t"
                            } else {
                                ", normal way if they can’t"
                            };
                            if let Some(error) = item["error"].as_str().filter(|_| on) {
                                let message = format!("{protection} · {error}");
                                ui.add(
                                    egui::Label::new(RichText::new(&message).size(13.0).color(AMBER))
                                        .truncate(),
                                )
                                .on_hover_text(message);
                            } else {
                                let routes = format!("{protection} · {selected}{fallback}");
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&routes).size(12.0).color(colors.muted),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(routes);
                            }
                        },
                    );
                },
                |ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    if icon_button(
                        ui,
                        Icon::Remove,
                        "Remove this routing rule.",
                        egui::vec2(28.0, 28.0),
                        false,
                    ) {
                        emit(out, "remove_app_rule", json!({"id": item["id"]}));
                    }
                    if icon_button(
                        ui,
                        Icon::Edit,
                        "Change the networks or fallback for this rule.",
                        egui::vec2(28.0, 28.0),
                        false,
                    ) {
                        *modal = Some(Form::App(AppDraft::from_value(item)));
                    }
                    if toggle(
                        ui,
                        true,
                        on,
                        "Enable program rule",
                        "Enable or disable this routing rule.",
                    ) {
                        emit(out, "enable_app_rule", json!({"id": item["id"], "on": !on}));
                    }
                    if on && number(item, "active") > 0 {
                        ui.label(
                            numeric(
                                format!(
                                    "↓ {} · ↑ {}",
                                    rate(number(item, "down")),
                                    rate(number(item, "up"))
                                ),
                                12.0,
                                false,
                            )
                            .color(colors.muted),
                        )
                        .on_hover_text("Current download and upload traffic through this rule.");
                    }
                },
            );
        });
}

fn proxy_details(ui: &mut Ui, host: &str, port: &str) {
    let colors = palette(ui);
    section(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        title(ui, "Proxy details");
        ui.add_space(16.0);
        inset(ui, |ui| {
            for (index, (label, value, tip)) in [
                (
                    "Type",
                    "SOCKS5",
                    "Select SOCKS5 in the program’s proxy settings.",
                ),
                ("Host", host, "Only programs on this PC can use the proxy."),
                ("Port", port, "Change the port in Settings."),
                ("Login", "none", "No username or password is required."),
            ]
            .into_iter()
            .enumerate()
            {
                if index > 0 {
                    let line = ui
                        .allocate_exact_size(
                            egui::vec2(ui.available_width(), 1.0),
                            egui::Sense::hover(),
                        )
                        .0;
                    ui.painter().rect_filled(line, 0, colors.line);
                }
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(13, 0))
                    .show(ui, |ui| {
                        let can_copy = matches!(label, "Host" | "Port");
                        let row_height = if can_copy { 44.0 } else { 35.0 };
                        egui::Sides::new()
                            .height(row_height)
                            .shrink_right()
                            .truncate()
                            .show(
                                ui,
                                |ui| {
                                    ui.label(
                                        RichText::new(label)
                                            .size(12.0)
                                            .color(colors.muted)
                                            .underline(),
                                    )
                                    .on_hover_text(tip);
                                },
                                |ui| {
                                    if can_copy
                                        && icon_button(
                                            ui,
                                            Icon::Copy,
                                            "Copy this value.",
                                            egui::vec2(28.0, 28.0),
                                            false,
                                        )
                                    {
                                        ui.ctx().copy_text(value.to_owned());
                                    }
                                    ui.add(
                                        egui::Label::new(numeric(value, 14.0, false)).truncate(),
                                    )
                                    .on_hover_text(format!("{value}\n{tip}"));
                                },
                            );
                    });
            }
        });
    });
}

fn qbittorrent(ui: &mut Ui, host: &str, port: &str) {
    let colors = palette(ui);
    section(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        title(ui, "qBittorrent");
        ui.add_space(14.0);
        for (index, text) in [
            format!("Tools › Options › Connection › Proxy server: type SOCKS5, host {host}, port {port}."),
            "Tick Use proxy for peer connections, Use proxy for BitTorrent purposes and Perform hostname lookup via proxy.".into(),
            "Options › BitTorrent › peer connection protocol TCP. TCP peers are spread over all networks; µTP and DHT ride one tunnel at a time.".into(),
            "Raise the connection limits (global about 500, per torrent about 150). More peers means a more even split.".into(),
        ].into_iter().enumerate() {
            ui.horizontal_top(|ui| {
                let (badge, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
                ui.painter().circle_filled(badge.center(), 10.0, colors.raised);
                ui.painter().text(badge.center(), egui::Align2::CENTER_CENTER, index + 1,
                    numeric_font(11.0, true), Color32::WHITE);
                paragraph(ui, &text, f32::INFINITY, 14.0, 22.75, colors.muted);
            });
            ui.add_space(10.0);
        }
        ui.add_space(5.0);
        paragraph(ui, "Or skip all of this: TwinTunnel’s own Downloads page handles torrents and does the setup for you, including announcing to UDP trackers through the tunnels.", f32::INFINITY, 12.0, 19.5, colors.faint);
    });
}

fn app_form(ui: &mut Ui, draft: &mut AppDraft, state: &Value, out: &mut Vec<Action>) {
    let apps = list(state, "apps");
    let detected_title = &state["shellResults"]["program_name"];
    if draft.id.is_empty() && !draft.folder && detected_title["path"] == draft.path {
        if let Some(title) = detected_title["name"]
            .as_str()
            .filter(|title| !title.is_empty())
        {
            draft.name = title.to_owned();
        }
    }
    ui.label(headline(if draft.id.is_empty() {
        "Route a program".to_owned()
    } else {
        format!("Networks for {}", draft.name)
    }));
    title(ui, "Program or folder");
    if draft.path.is_empty() {
        ui.horizontal_wrapped(|ui| {
            input(
                ui,
                &mut draft.filter,
                210.0,
                "Find an app",
                "Filter apps by name or executable.",
            );
            if button(ui, "Refresh", "Refresh the list of running apps.") {
                emit(out, "programs", json!({}));
            }
            if button(
                ui,
                "Browse EXE",
                "Choose an executable, including an app that is closed.",
            ) {
                if let Some(path) = select_path(Picker::Executable, None) {
                    let name = display_name(&path, false);
                    emit(out, "program_name", json!({"path": path}));
                    draft.select(path, name, false);
                }
            }
            if button(
                ui,
                "Choose folder",
                "Route every executable in this folder and its subfolders.",
            ) {
                if let Some(path) = select_path(Picker::Folder, None) {
                    let name = display_name(&path, true);
                    draft.select(path, name, true);
                }
            }
        });
        let mut seen = BTreeSet::new();
        let mut programs = list(&state["shellResults"], "programs")
            .iter()
            .collect::<Vec<_>>();
        programs.sort_by_key(|program| string(program, "name").to_lowercase());
        let search = draft.filter.trim().to_lowercase();
        ScrollArea::vertical()
            .id_salt("program-picker")
            .max_height(182.0)
            .show(ui, |ui| {
                let mut matches = 0;
                for program in programs {
                    let path = string(program, "path");
                    let name = string(program, "name");
                    let key = path_key(path);
                    if path.is_empty()
                        || !seen.insert(key.clone())
                        || (!name.to_lowercase().contains(&search) && !key.contains(&search))
                    {
                        continue;
                    }
                    matches += 1;
                    let taken = apps
                        .iter()
                        .any(|app| !flag(app, "folder") && path_key(string(app, "path")) == key);
                    let label = format!(
                        "{name}{}\n{path}",
                        if taken { " · already added" } else { "" }
                    );
                    if ui
                        .add_enabled(
                            !taken,
                            egui::Button::new(label)
                                .min_size(egui::vec2(ui.available_width(), 39.0))
                                .frame(false),
                        )
                        .on_hover_text(format!("Route {name}."))
                        .on_disabled_hover_text("This executable already has a rule.")
                        .clicked()
                    {
                        draft.select(path.into(), name.into(), false);
                    }
                }
                if matches == 0 {
                    muted(
                        ui,
                        "No apps match. Refresh after opening an app or browse for its executable.",
                    );
                }
            });
    } else {
        let mut change = false;
        card(ui, |ui| {
            egui::Sides::new().show(
                ui,
                |ui| {
                    ui.vertical(|ui| {
                        ui.label(semibold(&draft.name, 14.0));
                        muted(ui, &draft.path);
                        if draft.folder {
                            muted(
                                ui,
                                "Includes executables in this folder and its subfolders.",
                            );
                        }
                    });
                },
                |ui| {
                    if draft.id.is_empty() && button(ui, "Change", "Pick another app or folder.") {
                        change = true;
                    }
                },
            );
        });
        if change {
            draft.select(String::new(), String::new(), false);
        }
    }
    title(ui, "Networks");
    muted(ui, "Ethernet and Wi-Fi are the underlying adapters. VPN-enabled networks carry traffic out through their tunnels.");
    let links = list(state, "links");
    items_by_columns(ui, links.len(), 265.0, |ui, index| {
        let link = &links[index];
        let id = string(link, "id");
        let mut checked = draft.networks.contains(id);
        let provider = if flag(link, "vpn") {
            string(link, "provider")
        } else {
            "No VPN"
        };
        if ui
            .checkbox(
                &mut checked,
                format!("{} · {provider}", string(link, "name")),
            )
            .on_hover_text(if flag(link, "vpn") {
                "This route goes out through its VPN tunnel."
            } else {
                "This route uses the adapter directly and exposes your usual public IP address."
            })
            .changed()
        {
            if checked {
                draft.networks.insert(id.into());
            } else {
                draft.networks.remove(id);
            }
        }
    });
    let networks = links
        .iter()
        .filter(|link| draft.networks.contains(string(link, "id")))
        .collect::<Vec<_>>();
    if networks.iter().any(|link| !flag(link, "vpn")) {
        colored(
            ui,
            "The selected networks without a VPN expose your real public address.",
            AMBER,
        );
    }
    let whole = flag(&state["system"], "on");
    ui.checkbox(&mut draft.fallback, if whole {
        "Use the Whole PC route when the selected networks are unavailable"
    } else {
        "Use the normal connection when the selected networks are unavailable"
    }).on_hover_text("Turn this off to request blocking when the selected networks are unavailable. Check the filter status after saving.");
    if !whole {
        muted(
            ui,
            "Windows system DNS lookups can still use your normal connection.",
        );
    }
    let duplicate = apps.iter().any(|app| {
        app["id"] != draft.id
            && flag(app, "folder") == draft.folder
            && path_key(string(app, "path")) == path_key(&draft.path)
    });
    let reason = if draft.path.is_empty() {
        Some("Pick an app or folder first.")
    } else if duplicate {
        Some("This app or folder already has a rule.")
    } else if networks.is_empty() {
        Some("Pick at least one network.")
    } else {
        None
    };
    if confirm(
        ui,
        "Save",
        reason.unwrap_or("Save this routing rule."),
        reason.is_none(),
    ) {
        let ids = networks
            .iter()
            .map(|link| string(link, "id"))
            .collect::<Vec<_>>();
        emit(out, "save_app_rule", json!({"rule": draft.rule(&ids)}));
    }
}

fn route_name(route: &Value, links: &[Value]) -> String {
    match string(route, "kind") {
        "same" => "Same exit".to_owned(),
        "link" => {
            let id = string(route, "id");
            let name = links
                .iter()
                .find(|link| link["id"] == id)
                .map(|link| string(link, "name"))
                .unwrap_or("Removed network");
            format!(
                "{name}{}",
                if flag(route, "fallback") {
                    ", others if it can’t"
                } else {
                    " only"
                }
            )
        }
        _ => "Balanced".to_owned(),
    }
}

fn endpoint_form(ui: &mut Ui, draft: &mut Endpoint, links: &[Value], out: &mut Vec<Action>) {
    ui.label(headline(if draft.site {
        "Pin a site"
    } else {
        "Proxy profile"
    }));
    input(
        ui,
        &mut draft.name,
        ui.available_width(),
        if draft.site {
            "Hostname or IP address"
        } else {
            "Name"
        },
        "Enter the hostname or the display name of the profile.",
    );
    if !draft.site {
        input(
            ui,
            &mut draft.port,
            180.0,
            "Automatic port",
            "Choose a port from 1024 to 65535 or leave blank.",
        );
    }
    let default = if draft.site { "same" } else { "auto" };
    let name = if draft.site { "Same exit" } else { "Balanced" };
    let selected = links
        .iter()
        .find(|link| link["id"] == draft.route)
        .map(|link| string(link, "name"))
        .unwrap_or(name)
        .to_owned();
    ComboBox::from_id_salt("endpoint-route")
        .icon(combo_chevron)
        .width(ui.available_width().min(320.0))
        .truncate()
        .selected_text(&selected)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut draft.route, default.into(), name)
                .on_hover_text("Use TwinTunnel’s automatic network selection.");
            for link in links {
                let id = string(link, "id");
                let name = string(link, "name");
                if ui
                    .add(egui::Button::selectable(draft.route == id, name).truncate())
                    .on_hover_text(format!("Use this specific network.\n{name}"))
                    .clicked()
                {
                    draft.route = id.into();
                }
            }
        })
        .response
        .on_hover_text(format!("Choose which route applies.\n{selected}"));
    let pinned = draft.route != default;
    if pinned {
        ui.checkbox(
            &mut draft.fallback,
            "Use other networks if this one is unavailable",
        )
        .on_hover_text(
            "Allow a different network to carry connections when this one is unavailable.",
        );
    }
    let valid = !draft.name.trim().is_empty()
        && (draft.site
            || draft.port.trim().is_empty()
            || draft
                .port
                .trim()
                .parse::<u16>()
                .is_ok_and(|port| port >= 1024))
        && (!pinned || links.iter().any(|link| link["id"] == draft.route));
    if confirm(ui, "Save", "Save this route.", valid) {
        let route = if pinned {
            json!({"kind": "link", "id": draft.route, "fallback": draft.fallback})
        } else {
            json!({"kind": default})
        };
        let id = (!draft.id.is_empty()).then_some(draft.id.as_str());
        if draft.site {
            emit(
                out,
                "save_rule",
                json!({"id": id, "host": draft.name.trim(), "route": route}),
            );
        } else {
            emit(
                out,
                "save_profile",
                json!({"id": id, "name": draft.name.trim(), "port": draft.port.trim().parse::<u16>().ok(), "route": route}),
            );
        }
    }
}

fn whole_pc(ui: &mut Ui, state: &Value, out: &mut Vec<Action>) {
    let colors = palette(ui);
    let links = list(state, "links");
    let system = &state["system"];
    let usable = links.iter().filter(|link| flag(link, "usable")).count();
    let on = flag(system, "on");
    let admin = flag(system, "admin");
    let windows = system["platform"] == "windows";
    page_header(ui, Language::from_state(state).page(Page::WholePc), "Route PC traffic through TwinTunnel. With Whole PC off, TwinTunnel routes its downloads, enabled program rules and apps configured for its proxy.", None);
    globe_card(ui, egui::Margin::symmetric(16, 15), |ui| {
        let badge_size = 40.0;
        let switch_width = 36.0;
        let gap = 12.0;
        let caption_width = (ui.available_width() - badge_size - switch_width - gap * 2.0).max(1.0);
        let title = if !on {
            "Off"
        } else if system["warning"].is_string() {
            "Routing is on with a warning"
        } else {
            "Routing is on"
        };
        let subtitle = if on {
            format!(
                "TwinTunnel can use {usable} network{}.",
                if usable == 1 { "" } else { "s" }
            )
        } else if windows && !admin {
            "Switching on needs administrator rights.".into()
        } else {
            "Switch on to route PC traffic.".into()
        };
        let caption = |text: RichText| {
            egui::WidgetText::from(text).into_galley(
                ui,
                Some(egui::TextWrapMode::Wrap),
                caption_width,
                egui::TextStyle::Body,
            )
        };
        let title = caption(semibold(title, 16.0));
        let subtitle = caption(RichText::new(subtitle).size(14.0).color(colors.muted));
        let height = badge_size.max(title.size().y + 2.0 + subtitle.size().y);
        egui::Sides::new()
            .height(height)
            .spacing(gap)
            .shrink_left()
            .show(
                ui,
                |ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    let badge = ui
                        .allocate_exact_size(egui::Vec2::splat(badge_size), egui::Sense::hover())
                        .0;
                    ui.painter().rect_filled(
                        badge,
                        6,
                        if on {
                            GREEN.gamma_multiply(0.10)
                        } else {
                            colors.raised
                        },
                    );
                    paint_icon(
                        ui.painter(),
                        Page::WholePc,
                        badge.center(),
                        if on { GREEN } else { colors.muted },
                    );
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(title);
                        ui.label(subtitle);
                    });
                },
                |ui| {
                    if toggle(
                        ui,
                        on || usable > 0,
                        on,
                        "Route the whole PC",
                        if on {
                            "Turn off Whole PC routing."
                        } else if usable == 0 {
                            "Add or enable a network first."
                        } else {
                            "Turn on Whole PC routing."
                        },
                    ) {
                        if windows && !admin && !on && flag(state, "live") {
                            emit(out, "elevate", json!({"whole": true}));
                        } else {
                            emit(out, "system_wide", json!({"on": !on}));
                        }
                    }
                },
            );
    });
    if windows {
        ui.add_space(12.0);
        paragraph(
            ui,
            "Windows can still send DNS queries through your physical adapters.",
            f32::INFINITY,
            14.0,
            22.75,
            colors.muted,
        );
    }
    if let Some(message) = system["error"].as_str() {
        colored(ui, message, RED);
    } else if let Some(message) = system["warning"].as_str().filter(|_| on) {
        colored(ui, message, AMBER);
    }
    if !on && usable == 0 {
        ui.horizontal(|ui| {
            colored(ui, "No network is up yet.", AMBER);
            if button(
                ui,
                "Add a network",
                "Open Networks to add or enable a connection.",
            ) {
                emit(out, "navigate", json!({"page": "networks"}));
            }
        });
    }
    ui.add_space(24.0);
    items_by_columns(ui, 2, 300.0, |ui, index| {
        section(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if index == 0 {
                    let glyph = ui
                        .allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover())
                        .0;
                    paint_shield(ui, glyph.center(), GREEN);
                    title(ui, "What it does");
                } else {
                    small_icon(ui, Icon::Warning, AMBER);
                    title(ui, "Good to know");
                }
            });
            ui.add_space(12.0);
            let bullets: &[&str] = if index == 0 {
                &[
                "Adds a virtual network adapter called “TwinTunnel” and points the PC’s traffic at it.",
                "Ethernet and Wi-Fi are the underlying adapters. VPN-enabled networks carry traffic out through their tunnels. Direct networks use your regular public IP address when allowed.",
                "Your real connections keep their settings. The change is undone when you switch off, and Windows forgets it at the next restart even if the app crashes.",
            ]
            } else {
                &[
                "One single connection (a game, a video call) still uses one network at a time; many connections add up.",
                "Sites that check your address may ask you to log in again, since it changes between connections.",
                "Close other VPN apps (WARP, Surfshark) first. Two programs both trying to route everything get in each other’s way.",
                "An enabled program or folder rule (Other apps page) takes precedence over the Whole PC route.",
                "Devices on your local network (printers, the router page) are reached directly, not through the tunnels.",
            ]
            };
            for text in bullets {
                paragraph(ui, text, f32::INFINITY, 14.0, 22.75, colors.muted);
                ui.add_space(10.0);
            }
            if index == 1 && windows && !admin {
                ui.add_space(6.0);
                if button(
                    ui,
                    "Restart as administrator",
                    "Restart with administrator rights without turning on Whole PC.",
                ) {
                    emit(out, "elevate", json!({"whole": false}));
                }
            }
        });
    });
}

impl ShellPages {
    fn networks(&mut self, ui: &mut Ui, state: &Value, out: &mut Vec<Action>) {
        let links = list(state, "links");
        if page_header(ui, Language::from_state(state).page(Page::Networks), "For direct HTTP downloads, the operating system resolves DNS before TwinTunnel connects. DNS may use a different adapter from the one you selected. VPN downloads resolve names through the tunnel.",
            Some(("+  Add network", "Add a connection with its own tunnel."))) {
            self.modal = Some(Form::AddNetwork(NewNetwork::new(state)));
        }
        if links.is_empty() {
            network_speed_column(ui, |ui| {
                globe_card(ui, egui::Margin::same(19), |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(36.0);
                        title(ui, "Add your first two networks");
                        muted(ui, "For example, combine Ethernet and a phone over USB tethering, each with a Cloudflare WARP tunnel.");
                        if primary(ui, "+ Add network", "Choose a connection and its VPN tunnel.", true) {
                            self.modal = Some(Form::AddNetwork(NewNetwork::new(state)));
                        }
                        ui.add_space(36.0);
                    });
                });
            });
            return;
        }
        if self.temporary_kbps.is_empty() {
            self.temporary_kbps = "1000".into();
        }
        if self.temporary_minutes == 0 {
            self.temporary_minutes = 30;
        }
        let settings = &state["settings"];
        let any_vpn = links.iter().any(|link| flag(link, "vpn"));
        let any_direct = links.iter().any(|link| !flag(link, "vpn"));
        network_speed_column(ui, |ui| {
            self.network_presets(ui, settings, out);
            ui.add_space(14.0);
            speed_test(ui, state, out, &mut self.modal);
            if any_vpn && any_direct {
                ui.add_space(20.0);
                direct_privacy(ui, state, out, false);
            }
        });
        ui.add_space(20.0);
        self.network_cards(ui, state, out, any_vpn);
    }

    fn network_presets(&mut self, ui: &mut Ui, settings: &Value, out: &mut Vec<Action>) {
        section(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size.y = 36.0;
                ui.spacing_mut().item_spacing.x = 8.0;
                ComboBox::from_id_salt("network-preset")
                    .icon(combo_chevron)
                    .width(142.0)
                    .selected_text("Network presets")
                    .show_ui(ui, |ui| {
                        for (label, mode, tip) in [
                            (
                                "Maximum speed",
                                "speed",
                                "Use every configured network allowed by your privacy settings.",
                            ),
                            (
                                "Save mobile data",
                                "save",
                                "Pause metered and phone connections.",
                            ),
                            (
                                "Gaming and calls",
                                "gaming",
                                "Protect call and game traffic.",
                            ),
                            (
                                "Wi-Fi only",
                                "wifi",
                                "Pause connections that use other adapter types.",
                            ),
                        ] {
                            if ui
                                .selectable_label(false, label)
                                .on_hover_text(tip)
                                .clicked()
                            {
                                emit(out, "network_preset", json!({"mode": mode}));
                            }
                        }
                    })
                    .response
                    .on_hover_text("Apply a preset to your configured networks.");
                ui.add_sized([96.0, 36.0], edit_box(&mut self.temporary_kbps, "KB/s"))
                    .on_hover_text("Set the temporary download limit in KB/s.");
                ComboBox::from_id_salt("temporary-minutes")
                    .icon(combo_chevron)
                    .width(86.0)
                    .selected_text(format!("{} min", self.temporary_minutes))
                    .show_ui(ui, |ui| {
                        for minutes in [15, 30, 60, 120] {
                            ui.selectable_value(
                                &mut self.temporary_minutes,
                                minutes,
                                format!("{minutes} min"),
                            )
                            .on_hover_text(format!(
                                "Restore normal speed after {minutes} minutes."
                            ));
                        }
                    })
                    .response
                    .on_hover_text("Choose how long the download limit lasts.");
                let value = self
                    .temporary_kbps
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .and_then(|kb| kb.checked_mul(1000))
                    .filter(|rate| *rate >= 16_000);
                if ui
                    .add_enabled(
                        value.is_some(),
                        action_button("Apply temporary limit", false)
                            .min_size(egui::vec2(0.0, 36.0)),
                    )
                    .on_hover_text("Limit download speed for the chosen duration.")
                    .on_disabled_hover_text("Enter at least 16 KB/s.")
                    .clicked()
                {
                    emit(
                        out,
                        "temporary_speed",
                        json!({"minutes": self.temporary_minutes, "limit": value}),
                    );
                }
                let until = number(settings, "temporarySpeedUntil");
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                if until > now {
                    muted(
                        ui,
                        format!(
                            "{} · {} min left",
                            rate(number(settings, "temporarySpeed")),
                            (until - now).div_ceil(60_000)
                        ),
                    );
                    if button(ui, "End limit", "Restore normal download speed now.") {
                        emit(out, "temporary_speed", json!({"minutes": 0}));
                    }
                }
            });
        });
    }

    fn network_cards(&mut self, ui: &mut Ui, state: &Value, out: &mut Vec<Action>, any_vpn: bool) {
        let colors = palette(ui);
        let links = list(state, "links");
        let settings = &state["settings"];
        let combined = links
            .iter()
            .map(|link| number(link, "down") as f64)
            .sum::<f64>();
        let mut card_rects = Vec::with_capacity(links.len());
        items_by_columns(ui, links.len(), 320.0, |ui, index| {
            let link = &links[index];
            let id = string(link, "id");
            let name = string(link, "name");
            let vpn = flag(link, "vpn");
            let enabled = flag(link, "enabledInSettings");
            let (mut label, mut ink) = status(link, colors.muted);
            if !vpn
                && any_vpn
                && !flag(settings, "allowDirect")
                && enabled
                && !list(state, "apps").iter().any(|app| {
                    flag(app, "enabled")
                        && list(app, "networks").iter().any(|network| network == id)
                })
            {
                label = "VPN required";
                ink = AMBER;
            }
            let card_response = ui.push_id(id, |ui| globe_card(ui, egui::Margin::same(19), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::Sides::new().height(36.0).shrink_left().show(ui, |ui| {
                    let header = ui.max_rect();
                    if links.len() > 1 {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (grip, _) = ui.allocate_exact_size(
                            egui::vec2(16.0, 36.0), egui::Sense::hover(),
                        );
                        network_reorder_handle(ui, header, grip.center(), id);
                    }
                    ui.spacing_mut().item_spacing.x = 12.0;
                    adapter_badge(ui, string(link, "adapterKind"), color(link));
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(tight_semibold(name, 16.0)).selectable(false).truncate()).on_hover_text(name);
                        ui.add_space(2.0);
                        let adapter = string(link, "adapter");
                        let ip = link["adapterIp"].as_str().map(|ip| format!(" · {ip}")).unwrap_or_default();
                        let adapter_info = format!("{adapter}{ip}");
                        ui.add(egui::Label::new(RichText::new(&adapter_info).color(colors.faint).size(12.0)).selectable(false).truncate())
                            .on_hover_text(format!("Physical adapter and its local IP address.\n{adapter_info}"));
                    });
                }, |ui| {
                    ui.allocate_ui_with_layout(egui::vec2(80.0, 36.0), Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let menu = ui.add(egui::Button::new(medium("…", 14.0).color(colors.muted)).frame_when_inactive(false).min_size(egui::vec2(32.0, 32.0)))
                            .on_hover_text("More network actions.");
                        egui::Popup::menu(&menu).show(|ui| {
                            if button(ui, "Settings", "Change the name, color, role, speeds or data allowance.") {
                                self.modal = Some(Form::Network(NetworkDraft::from_value(link)));
                                ui.close();
                            }
                            if links.len() > 1 {
                                ui.separator();
                                let earlier = index.checked_sub(1).and_then(|index| links.get(index));
                                move_network_menu(ui, out, id, earlier, "Move earlier",
                                    "Move this card one place earlier.", "This network is already first.");
                                move_network_menu(ui, out, id, links.get(index + 1), "Move later",
                                    "Move this card one place later.", "This network is already last.");
                            }
                            ui.separator();
                            title(ui, "Share of new connections");
                            for weight in [0.5, 1.0, 2.0, 3.0] {
                                let on = link["weight"].as_f64() == Some(weight);
                                if ui.selectable_label(on, format!("{weight}×")).on_hover_text("Weight this network’s share of new connections.").clicked() {
                                    emit(out, "update_network", json!({"id": id, "weight": weight}));
                                    ui.close();
                                }
                            }
                            ui.separator();
                            let paused = flag(link, "temporarilyPaused");
                            if enabled {
                                let options = if paused { &[0][..] } else { &[15, 60][..] };
                                for minutes in options {
                                    let text = if *minutes == 0 { "End temporary pause".to_owned() } else { format!("Pause for {minutes} min") };
                                    if button(ui, &text, "Temporarily stop using this network or end its scheduled pause.") {
                                        emit(out, "temporary_pause", json!({"id": id, "minutes": minutes}));
                                        ui.close();
                                    }
                                }
                            }
                            if vpn && button(ui, "Export WireGuard config", "Save this network’s config to a file. It contains a private key.") {
                                if let Some(path) = select_path(Picker::ExportWireGuard, None) {
                                    emit(out, "export_network_file", json!({"id": id, "path": path}));
                                    ui.close();
                                }
                            }
                            if button(ui, "Remove", "Review and confirm removal of this network.") {
                                self.modal = Some(Form::RemoveNetwork(id.into(), name.into(), vpn));
                                ui.close();
                            }
                        });
                        if toggle(ui, true, enabled, "Enable network", "Allow TwinTunnel to use this network.") {
                            emit(out, "update_network", json!({"id": id, "enabled": !enabled}));
                        }
                    });
                });
                ui.add_space(19.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let provider = if vpn { string(link, "provider") } else { "No VPN" };
                    let caption = egui::Frame::new().fill(colors.raised)
                        .corner_radius(6).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                            ui.spacing_mut().interact_size.y = 16.0;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let (glyph, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                                paint_shield(ui, glyph.center(), if vpn { Color32::WHITE } else { AMBER });
                                ui.label(medium(provider, 12.0).color(if vpn { Color32::from_gray(250) } else { AMBER }));
                            });
                        }).response;
                    caption.on_hover_text(if vpn { "This route goes out through its VPN tunnel." } else { "Direct traffic uses your regular public IP address." });
                    if link["priority"] == "backup" {
                        faint(ui, if flag(state, "backupInUse") { "Backup in use" } else { "Backup" }, 12.0)
                            .on_hover_text("Used when the main networks cannot carry traffic.");
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        dot(ui, ink);
                        ui.label(RichText::new(label).size(12.0).color(colors.muted)).on_hover_text("Current connection status.");
                    });
                });
                if let Some(message) = link["state"]["detail"].as_str() { colored(ui, message, RED); }
                ui.add_space(20.0);
                ui.columns(3, |cols| {
                    let (down, down_unit) = rate_parts(number(link, "down"));
                    let (up, up_unit) = rate_parts(number(link, "up"));
                    for (index, (label, value, unit, tip)) in [
                        ("↓  Download", down, down_unit.to_owned(), "Download speed through this network."),
                        ("↑  Upload", up, up_unit.to_owned(), "Upload speed through this network."),
                        ("Connections", number(link, "active").to_string(), format!("{} total", number(link, "total")), "Open connections and the total this network has carried."),
                    ].into_iter().enumerate() {
                        network_metric(&mut cols[index], label, &value, &unit, tip);
                    }
                });
                let budget = &link["budget"];
                if let Some(limit) = budget["limit"].as_u64().filter(|v| *v > 0) {
                    let used = number(budget, "used");
                    ui.add_space(19.0);
                    egui::Sides::new().height(16.0).show(ui, |ui| faint(ui, "Data this month", 11.0),
                        |ui| ui.label(numeric(format!("{} / {} GB", gigabytes(used), gigabytes(limit)), 11.0, false).color(colors.faint)));
                    ui.add_space(4.0);
                    bar_track(ui, "network-data", used as f32 / limit as f32, Color32::from_gray(175))
                        .on_hover_text("Data used this month against the connection’s monthly allowance.");
                }
                let share = number(link, "down") as f64 / combined.max(1.0);
                ui.add_space(18.0);
                egui::Sides::new().height(16.0).show(ui,
                    |ui| faint(ui, "Share of combined speed", 11.0),
                    |ui| ui.label(numeric(format!("{:.0}% · {}", share * 100.0, bytes_text(number(link, "downTotal"))), 11.0, false).color(colors.faint)));
                ui.add_space(4.0);
                bar_track(ui, "network-share", share as f32, color(link))
                    .on_hover_text("Share of TwinTunnel’s current download speed on this network.");
            })).response;
            card_rects.push(card_response.rect);
        });
        network_reorder_drop(ui, out, links, &card_rects);
    }
}

struct NetworkDrag(String);

fn network_reorder_handle(ui: &Ui, header: egui::Rect, grip_center: egui::Pos2, id: &str) {
    let colors = palette(ui);
    let response = ui.interact(header, ui.id().with("network-reorder"), egui::Sense::drag());
    if response.drag_started_by(egui::PointerButton::Primary) {
        egui::DragAndDrop::set_payload(ui.ctx(), NetworkDrag(id.to_owned()));
    }
    let ink = if response.hovered() || response.dragged() {
        colors.fg
    } else {
        colors.muted
    };
    paint_network_grip(ui.painter(), grip_center, ink);
    response
        .on_hover_cursor(egui::CursorIcon::Grab)
        .on_hover_text("Drag to rearrange this network card.");
}

fn paint_network_grip(painter: &egui::Painter, center: egui::Pos2, ink: Color32) {
    for x in [-2.5, 2.5] {
        for y in [-5.0, 0.0, 5.0] {
            painter.circle_filled(center + egui::vec2(x, y), 1.25, ink);
        }
    }
}

fn move_network_menu(
    ui: &mut Ui,
    out: &mut Vec<Action>,
    id: &str,
    target: Option<&Value>,
    label: &str,
    tip: &str,
    disabled_tip: &str,
) {
    let response = ui
        .add_enabled(target.is_some(), action_button(label, false))
        .on_hover_text(tip)
        .on_disabled_hover_text(disabled_tip);
    if let Some(target) = target.filter(|_| response.clicked()) {
        move_network(out, id, target);
        ui.close();
    }
}

fn move_network(out: &mut Vec<Action>, id: &str, target: &Value) {
    emit(
        out,
        "reorder_network",
        json!({"id": id, "target": string(target, "id")}),
    );
}

fn network_reorder_drop(
    ui: &Ui,
    out: &mut Vec<Action>,
    links: &[Value],
    card_rects: &[egui::Rect],
) {
    let Some(source) = egui::DragAndDrop::payload::<NetworkDrag>(ui.ctx()) else {
        return;
    };
    let Some(source_index) = links.iter().position(|link| string(link, "id") == source.0) else {
        egui::DragAndDrop::clear_payload(ui.ctx());
        return;
    };
    let (pointer, released, held, dt) = ui.input(|input| {
        (
            input.pointer.interact_pos(),
            input.pointer.primary_released(),
            input.pointer.primary_down(),
            input.stable_dt.min(0.05),
        )
    });
    let viewport = ui.clip_rect();
    let target_index = pointer
        .filter(|&pos| viewport.contains(pos))
        .and_then(|pos| card_rects.iter().position(|rect| rect.contains(pos)))
        .filter(|&index| index != source_index);
    if released || !held {
        egui::DragAndDrop::clear_payload(ui.ctx());
        if let Some(index) = target_index.filter(|_| released) {
            move_network(out, &source.0, &links[index]);
        }
        return;
    }

    if let Some(pointer) = pointer {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if let Some(index) = target_index {
            let frame = panel(ui);
            ui.painter().rect_stroke(
                card_rects[index],
                frame.corner_radius,
                egui::Stroke::new(2.0_f32, BLUE),
                egui::StrokeKind::Inside,
            );
        }
        let scroll = network_drag_scroll(viewport, pointer);
        if scroll != 0.0 {
            ui.scroll_with_delta_animation(
                egui::vec2(0.0, scroll * dt),
                egui::style::ScrollAnimation::none(),
            );
            ui.ctx().request_repaint();
        }
        paint_network_drag_preview(ui, pointer, string(&links[source_index], "name"));
    }
}

fn network_drag_scroll(viewport: egui::Rect, pointer: egui::Pos2) -> f32 {
    if !viewport.contains(pointer) {
        return 0.0;
    }
    let edge = (viewport.height() * 0.25).min(60.0);
    if edge <= 0.0 {
        return 0.0;
    }
    let top = (1.0 - (pointer.y - viewport.top()) / edge).max(0.0);
    let bottom = (1.0 - (viewport.bottom() - pointer.y) / edge).max(0.0);
    650.0 * (top - bottom)
}

fn paint_network_drag_preview(ui: &Ui, pointer: egui::Pos2, name: &str) {
    let bounds = ui.ctx().content_rect().shrink(4.0);
    if bounds.width() < 50.0 || bounds.height() < 36.0 {
        return;
    }
    let colors = palette(ui);
    let painter = ui
        .ctx()
        .layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("network-reorder-preview"),
        ))
        .with_clip_rect(bounds);
    let mut job = egui::text::LayoutJob::simple_singleline(
        name.to_owned(),
        egui::FontId::proportional(14.0),
        colors.fg,
    );
    job.wrap.max_width = 220.0_f32.min(bounds.width() - 40.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let title = painter.layout_job(job);
    let size = egui::vec2(title.size().x + 40.0, 36.0);
    let x = if pointer.x + 14.0 + size.x <= bounds.right() {
        pointer.x + 14.0
    } else {
        pointer.x - 14.0 - size.x
    };
    let y = if pointer.y + 16.0 + size.y <= bounds.bottom() {
        pointer.y + 16.0
    } else {
        pointer.y - 16.0 - size.y
    };
    // Galley widths are rounded to the nearest pixel and can exceed the requested wrap width.
    let rect = egui::Rect::from_min_size(
        egui::pos2(
            x.clamp(bounds.left(), (bounds.right() - size.x).max(bounds.left())),
            y.clamp(bounds.top(), bounds.bottom() - size.y),
        ),
        size,
    );
    painter.rect(
        rect,
        panel(ui).corner_radius,
        colors.raised,
        egui::Stroke::new(1.0_f32, BLUE),
        egui::StrokeKind::Inside,
    );
    paint_network_grip(
        &painter,
        egui::pos2(rect.left() + 15.0, rect.center().y),
        colors.muted,
    );
    painter.galley(
        egui::pos2(rect.left() + 29.0, rect.center().y - title.size().y / 2.0),
        title,
        colors.fg,
    );
}

fn rate_parts(bytes: u64) -> (String, &'static str) {
    match bytes {
        0..=1_023 => (bytes.to_string(), "B/s"),
        1_024..=1_048_575 => (format!("{:.0}", bytes as f64 / 1_024.0), "KB/s"),
        1_048_576..=104_857_599 => (format!("{:.1}", bytes as f64 / 1_048_576.0), "MB/s"),
        _ => (format!("{:.0}", bytes as f64 / 1_048_576.0), "MB/s"),
    }
}

fn gigabytes(bytes: u64) -> String {
    let gigabytes = bytes as f64 / 1e9;
    let digits = if gigabytes >= 100.0 {
        0
    } else if gigabytes >= 10.0 {
        1
    } else {
        2
    };
    format!("{gigabytes:.digits$}")
}

fn adapter_badge(ui: &mut Ui, adapter: &str, ink: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
    let center = rect.center();
    let stroke = egui::Stroke::new(1.25_f32, ink);
    ui.painter().rect_filled(rect, 6, ink.gamma_multiply(0.14));
    let line = |points: &[(f32, f32)]| {
        ui.painter().add(egui::Shape::line(
            points
                .iter()
                .map(|&(x, y)| center + egui::vec2(x, y))
                .collect(),
            stroke,
        ));
    };
    match adapter {
        "wifi" => {
            line(&[(-7., -2.), (-4., -4.5), (0., -5.5), (4., -4.5), (7., -2.)]);
            line(&[(-5., 0.5), (-2.5, -1.5), (0., -2.), (2.5, -1.5), (5., 0.5)]);
            line(&[(-2.5, 2.5), (0., 1.2), (2.5, 2.5)]);
            ui.painter()
                .circle_filled(center + egui::vec2(0.0, 4.0), 1.0, ink);
        }
        "phone" => {
            ui.painter().rect_stroke(
                rect.shrink2(egui::vec2(13.5, 10.0)),
                2,
                stroke,
                egui::StrokeKind::Inside,
            );
            line(&[(-0.8, 5.), (0.8, 5.)]);
        }
        _ => {
            line(&[
                (-5., -6.),
                (-5., -3.),
                (-3., -3.),
                (-3., 2.),
                (-4.5, 3.5),
                (-6., 2.0),
                (-6., -1.),
            ]);
            line(&[
                (0., -5.),
                (0., 4.),
                (2., 6.),
                (4., 4.),
                (4., -1.),
                (6.5, -1.),
                (6.5, 2.),
            ]);
        }
    }
}

fn paint_shield(ui: &Ui, center: egui::Pos2, ink: Color32) {
    let stroke = egui::Stroke::new(1.15_f32, ink);
    let shape = |points: &[(f32, f32)]| {
        egui::Shape::line(
            points
                .iter()
                .map(|&(x, y)| center + egui::vec2(x, y))
                .collect(),
            stroke,
        )
    };
    ui.painter().add(shape(&[
        (0., -5.5),
        (4.5, -3.5),
        (4.2, 0.5),
        (2.8, 3.6),
        (0., 5.5),
        (-2.8, 3.6),
        (-4.2, 0.5),
        (-4.5, -3.5),
        (0., -5.5),
    ]));
    ui.painter()
        .add(shape(&[(-1.8, 0.), (-0.5, 1.4), (2., -1.5)]));
}

fn direct_privacy(ui: &mut Ui, state: &Value, out: &mut Vec<Action>, settings: bool) {
    let allowed = flag(&state["settings"], "allowDirect");
    section(ui, |ui| {
        let heading = if settings {
            "Use networks without a VPN"
        } else {
            "Networks without a VPN"
        };
        let info = if settings {
            "Off: automatic routing uses VPN networks when you have any configured. Program rules can still use a network without a VPN. On: automatic routing can also use networks that show your real address."
        } else if allowed {
            "They are used alongside the tunnels. Their traffic shows your real address."
        } else {
            "Automatic routing uses VPN networks. Program rules can still use a network without a VPN."
        };
        described_control(ui, heading, info, egui::vec2(36.0, 20.0), |ui| {
            if toggle(ui, true, allowed, "Use networks without a VPN",
                "Control direct traffic for automatic routing. Program rules can allow it separately.") {
                emit(out, "set_allow_direct", json!({"on": !allowed}));
            }
        });
        let direct = list(state, "links")
            .iter()
            .filter(|link| !flag(link, "vpn"))
            .map(|link| &link["id"])
            .collect::<Vec<_>>();
        let exceptions = list(state, "apps")
            .iter()
            .filter(|app| {
                flag(app, "enabled")
                    && list(app, "networks")
                        .iter()
                        .any(|network| direct.contains(&network))
            })
            .map(|app| string(app, "name"))
            .collect::<Vec<_>>();
        if !allowed && !exceptions.is_empty() {
            colored(
                ui,
                format!(
                    "Direct traffic allowed by program rules for {}.",
                    exceptions.join(", ")
                ),
                AMBER,
            );
        }
    });
}

#[path = "speed_test_card.rs"]
mod speed_test_card;
use speed_test_card::show as speed_test;

fn bytes_text(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.2} GB", bytes as f64 / (1u64 << 30) as f64)
    } else if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f64 / (1u64 << 20) as f64)
    } else if bytes >= 1 << 10 {
        format!("{:.0} KB", bytes as f64 / (1u64 << 10) as f64)
    } else {
        format!("{bytes} B")
    }
}

fn bar_track(ui: &mut Ui, key: &str, fraction: f32, fill: Color32) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 4.0), egui::Sense::hover());
    let shown = ui.ctx().animate_value_with_time(
        ui.id().with(key),
        fraction.clamp(0.0, 1.0),
        motion_time(ui, 0.15),
    );
    ui.painter().rect_filled(rect, 2, Color32::from_gray(32));
    if shown > 0.0 {
        ui.painter()
            .rect_filled(rect.with_max_x(rect.left() + rect.width() * shown), 1, fill);
    }
    response
}

fn metric_number(ui: &Ui, value: &str, size: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        value,
        0.0,
        egui::TextFormat {
            font_id: numeric_font(size, true),
            color: Color32::from_gray(250),
            extra_letter_spacing: -0.02 * size,
            ..Default::default()
        },
    );
    ui.painter().layout_job(job)
}

fn network_metric(ui: &mut Ui, label: &str, value: &str, unit: &str, tip: &str) {
    let colors = palette(ui);
    let response = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let (arrow, label) = if let Some(label) = label.strip_prefix("↓  ") {
                (Some((1.0, GREEN)), label)
            } else if let Some(label) = label.strip_prefix("↑  ") {
                (Some((-1.0, BLUE)), label)
            } else {
                (None, label)
            };
            let heading =
                egui::Label::new(RichText::new(label).size(11.0).color(colors.faint)).wrap();
            ui.spacing_mut().interact_size.y = 0.0;
            if let Some((direction, ink)) = arrow {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let (icon, _) =
                        ui.allocate_exact_size(egui::Vec2::splat(11.0), egui::Sense::hover());
                    let center = icon.center();
                    let point = |x: f32, y: f32| center + egui::vec2(x, y * direction);
                    let stroke = egui::Stroke::new(1.15_f32, ink);
                    ui.painter()
                        .line_segment([point(0.0, -4.0), point(0.0, 4.0)], stroke);
                    ui.painter().add(egui::Shape::line(
                        vec![point(-2.7, 1.0), point(0.0, 4.0), point(2.7, 1.0)],
                        stroke,
                    ));
                    ui.add(heading);
                });
            } else {
                ui.add(heading);
            }
            let amount = metric_number(ui, value, 18.0);
            let units = ui.painter().layout_no_wrap(
                unit.to_owned(),
                egui::FontId::proportional(11.0),
                colors.faint,
            );
            let gap = if unit.is_empty() { 0.0 } else { 4.0 };
            let width = amount.size().x + gap + units.size().x;
            if width > ui.available_width() {
                ui.add(egui::Label::new(numeric(value, 18.0, true)).truncate());
                if !unit.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(unit).size(11.0).color(colors.faint)).wrap(),
                    );
                }
                return;
            }
            let rect = ui
                .allocate_exact_size(egui::vec2(width, 26.0), egui::Sense::hover())
                .0;
            let baseline = |text: &egui::Galley| {
                text.rows
                    .first()
                    .and_then(|row| row.glyphs.first())
                    .map_or(0.0, |glyph| glyph.pos.y)
            };
            let unit_origin = rect.left_top()
                + egui::vec2(amount.size().x + gap, baseline(&amount) - baseline(&units));
            let painter = ui.painter().with_clip_rect(rect);
            painter.galley(rect.left_top(), amount, Color32::WHITE);
            painter.galley(unit_origin, units, colors.faint);
        })
        .response;
    response.on_hover_text(if unit.is_empty() {
        format!("{value}\n{tip}")
    } else {
        format!("{value} {unit}\n{tip}")
    });
}

impl NewNetwork {
    fn new(state: &Value) -> Self {
        let adapters = list(state, "adapters");
        let adapter = adapters
            .iter()
            .find(|adapter| !flag(adapter, "used"))
            .or_else(|| adapters.first());
        Self {
            adapter: adapter
                .map(|adapter| string(adapter, "name"))
                .unwrap_or_default()
                .into(),
            name: adapter
                .map(|adapter| string(adapter, "name"))
                .unwrap_or_default()
                .into(),
            mode: "warp".into(),
            config: None,
        }
    }
}

fn add_network_form(ui: &mut Ui, draft: &mut NewNetwork, state: &Value, out: &mut Vec<Action>) {
    ui.label(headline("Add network"));
    title(ui, "Connection");
    let adapters = list(state, "adapters");
    if flag(state, "adapterScanStale") {
        muted(ui, "Waiting for the system to refresh the adapter list.");
    } else if adapters.is_empty() {
        muted(
            ui,
            "No connected adapters found. Plug in a cable or turn on USB tethering.",
        );
    }
    for adapter in adapters {
        let name = string(adapter, "name");
        let description = string(adapter, "description");
        let used = flag(adapter, "used");
        let matching = draft.adapter == name;
        let text = if used {
            format!("{name} · {description} · already added")
        } else {
            format!("{name} · {description}")
        };
        if ui
            .add(egui::Button::selectable(matching, text))
            .on_hover_text(if used {
                "This adapter already has a network. Both networks will share the same line."
            } else {
                "Use this physical connection."
            })
            .clicked()
        {
            if draft.name.is_empty() || draft.name == draft.adapter {
                draft.name = name.into();
            }
            draft.adapter = name.into();
        }
    }
    if adapters
        .iter()
        .any(|adapter| adapter["name"] == draft.adapter && flag(adapter, "used"))
    {
        colored(
            ui,
            "Another network uses this adapter. Both share the same line capacity.",
            AMBER,
        );
    }
    title(ui, "Name");
    input(
        ui,
        &mut draft.name,
        ui.available_width(),
        "Network name",
        "Choose its display name.",
    );
    title(ui, "VPN");
    ui.horizontal_wrapped(|ui| {
        for (mode, label, tip) in [
            (
                "warp",
                "Cloudflare WARP",
                "Register a free Cloudflare WARP tunnel for this network.",
            ),
            (
                "file",
                "WireGuard config",
                "Use your own WireGuard config file.",
            ),
            (
                "direct",
                "No VPN",
                "Use the adapter directly with your regular public IP address.",
            ),
        ] {
            ui.selectable_value(&mut draft.mode, mode.into(), label)
                .on_hover_text(tip);
        }
    });
    if draft.mode == "file" {
        wireguard_input(ui, &mut draft.config, flag(state, "live"));
    } else {
        draft.config = None;
    }
    if draft.mode == "direct" {
        colored(
            ui,
            "Direct traffic exposes your regular public IP address.",
            AMBER,
        );
    }
    let ready = adapters
        .iter()
        .any(|adapter| adapter["name"] == draft.adapter)
        && !list(state, "links")
            .iter()
            .any(|link| string(link, "name").eq_ignore_ascii_case(draft.name.trim()))
        && !draft.name.trim().is_empty()
        && draft.name.chars().count() <= 40
        && (draft.mode != "file" || draft.config.is_some());
    if confirm(
        ui,
        "Add network",
        "Add the adapter with this VPN choice.",
        ready,
    ) {
        let mut args = json!({"name": draft.name.trim(), "adapter": draft.adapter});
        let command = match draft.mode.as_str() {
            "warp" => "warp_network",
            "file" => match draft.config.take() {
                Some(ConfigInput::File(path)) => {
                    args["path"] = Value::String(path);
                    "add_network_file"
                }
                Some(ConfigInput::Paste(config)) if flag(state, "live") => {
                    args["conf"] = Value::String(config);
                    "add_network_paste"
                }
                Some(ConfigInput::PreviewPaste) => "add_network_paste",
                _ => return,
            },
            _ => {
                args["conf"] = Value::Null;
                "add_network"
            }
        };
        emit(out, command, args);
    }
}

fn wireguard_input(ui: &mut Ui, config: &mut Option<ConfigInput>, live: bool) {
    ui.horizontal(|ui| {
        if button(
            ui,
            "Browse .conf",
            "Select a local WireGuard config without displaying its contents.",
        ) {
            if let Some(path) = select_path(Picker::WireGuard, None) {
                *config = Some(ConfigInput::File(path));
            }
        }
        if config.is_some() && button(ui, "Clear", "Discard the selected WireGuard config.") {
            *config = None;
        }
    });
    let caption = match config {
        Some(ConfigInput::File(path)) => Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("WireGuard file selected")
            .to_owned(),
        Some(ConfigInput::Paste(_) | ConfigInput::PreviewPaste) => "Configuration pasted".into(),
        None => "Drop a .conf file here, or click and paste".into(),
    };
    let response = ui
        .add_sized([ui.available_width(), 56.0], egui::Button::new(caption))
        .on_hover_text(
            "Drop a local .conf file, or focus here and press Ctrl+V. Pasted text stays hidden.",
        );
    if response.clicked() {
        response.request_focus();
    }
    if response.has_focus() {
        let pasted = ui.input_mut(|input| {
            let mut pasted = None;
            input.events.retain_mut(|event| {
                if let egui::Event::Paste(text) = event {
                    if !text.trim().is_empty() && text.len() <= 32 * 1024 {
                        pasted = Some(std::mem::take(text));
                    }
                    false
                } else {
                    true
                }
            });
            if pasted.is_some() {
                input
                    .raw
                    .events
                    .retain(|event| !matches!(event, egui::Event::Paste(_)));
            }
            pasted
        });
        if let Some(pasted) = pasted {
            *config = Some(if live {
                ConfigInput::Paste(pasted)
            } else {
                ConfigInput::PreviewPaste
            });
        }
    }
    if response.hovered() || ui.rect_contains_pointer(response.rect) {
        let dropped = ui.input_mut(|input| {
            input.raw.dropped_files.iter_mut().find_map(|file| {
                let is_config = file
                    .path
                    .as_deref()
                    .and_then(Path::extension)
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("conf"));
                is_config.then(|| file.path.take()).flatten()
            })
        });
        if let Some(path) = dropped {
            *config = Some(ConfigInput::File(path.to_string_lossy().into_owned()));
        }
    }
}

impl NetworkDraft {
    fn from_value(link: &Value) -> Self {
        fn optional_number(value: &Value) -> String {
            value
                .as_f64()
                .filter(|v| *v > 0.0)
                .map(|v| v.to_string())
                .unwrap_or_default()
        }
        let budget = &link["budget"];
        Self {
            id: string(link, "id").into(),
            name: string(link, "name").into(),
            priority: string(link, "priority").into(),
            down: optional_number(&link["downMbps"]),
            up: optional_number(&link["upMbps"]),
            hotspot: flag(link, "hotspot"),
            health_target: string(link, "healthTarget").into(),
            color: string(link, "color").into(),
            budget_available: budget.is_object(),
            limit: budget["limit"]
                .as_u64()
                .map(|bytes| (bytes as f64 / 1e9).to_string())
                .unwrap_or_default(),
            day: number(budget, "resetDay").clamp(1, 31),
        }
    }
}

fn parse_optional_amount(value: &str, minimum: f64, maximum: f64) -> Result<Option<f64>, ()> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| (minimum..=maximum).contains(v))
        .map(Some)
        .ok_or(())
}

fn network_form(ui: &mut Ui, draft: &mut NetworkDraft, out: &mut Vec<Action>) {
    ui.label(headline(format!("{} settings", draft.name)));
    title(ui, "Name and color");
    input(
        ui,
        &mut draft.name,
        ui.available_width(),
        "Network name",
        "Set the network’s display name.",
    );
    ui.horizontal_wrapped(|ui| {
        for (name, color) in [
            ("Blue", "#60a5fa"),
            ("Pink", "#f472b6"),
            ("Green", "#34d399"),
            ("Yellow", "#fbbf24"),
            ("Purple", "#a78bfa"),
            ("Orange", "#fb923c"),
        ] {
            if ui
                .selectable_label(draft.color == color, name)
                .on_hover_text(format!("Use {name} in charts and lists."))
                .clicked()
            {
                draft.color = color.into();
            }
        }
    });
    title(ui, "Role");
    ui.horizontal(|ui| {
        ui.selectable_value(&mut draft.priority, "balanced".to_owned(), "Main")
            .on_hover_text("Share connections with the other main networks.");
        ui.selectable_value(&mut draft.priority, "backup".to_owned(), "Backup")
            .on_hover_text("Only carry traffic when main networks are unavailable.");
    });
    if draft.budget_available {
        title(ui, "Monthly data limit");
        ui.horizontal_wrapped(|ui| {
            input(
                ui,
                &mut draft.limit,
                100.0,
                "No limit",
                "Set the allowance in decimal gigabytes, or leave blank.",
            );
            ui.add(
                egui::DragValue::new(&mut draft.day)
                    .range(1..=31)
                    .prefix("Reset day "),
            )
            .on_hover_text("Choose the day of the month to reset usage.");
            if button(
                ui,
                "Reset counter",
                "Reset the recorded data usage to zero.",
            ) {
                emit(out, "reset_budget", json!({"id": draft.id}));
            }
        });
    }
    title(ui, "Speed limits");
    ui.horizontal_wrapped(|ui| {
        input(
            ui,
            &mut draft.down,
            145.0,
            "Download Mbit/s",
            "Enter a download limit in Mbit/s or leave blank.",
        );
        input(
            ui,
            &mut draft.up,
            145.0,
            "Upload Mbit/s",
            "Enter an upload limit in Mbit/s or leave blank.",
        );
    });
    ui.checkbox(&mut draft.hotspot, "Hotspot battery saving")
        .on_hover_text("Treat this as a phone hotspot for the save-mobile-data preset.");
    title(ui, "Internet check");
    input(
        ui,
        &mut draft.health_target,
        ui.available_width(),
        "Default",
        "Leave blank for the default check. Enter an IPv4 address and TCP port to check a different server through this network.",
    );
    let limit = parse_optional_amount(&draft.limit, 0.000_000_001, 1e6);
    let down = parse_optional_amount(&draft.down, 0.1, 100_000.0);
    let up = parse_optional_amount(&draft.up, 0.1, 100_000.0);
    let valid = !draft.name.trim().is_empty()
        && draft.name.chars().count() <= 40
        && limit.is_ok()
        && down.is_ok()
        && up.is_ok();
    if confirm(
        ui,
        "Save",
        if valid {
            "Save these network settings."
        } else {
            "Enter a valid name, speed and data limit."
        },
        valid,
    ) {
        let mut args = json!({"id": draft.id, "name": draft.name.trim(), "priority": draft.priority,
            "downMbps": down.ok().flatten().unwrap_or_default(), "upMbps": up.ok().flatten().unwrap_or_default(),
            "hotspot": draft.hotspot, "color": draft.color, "healthTarget": draft.health_target.trim()});
        if draft.budget_available {
            args["budget"] = json!({"limitGb": limit.ok().flatten(), "resetDay": draft.day});
        }
        emit(out, "update_network", args);
    }
}

fn clock_text(minutes: u64) -> String {
    format!("{:02}:{:02}", (minutes / 60).min(23), minutes % 60)
}

fn clock_time(input: &str) -> Option<u64> {
    let (hour, minute) = input.trim().split_once(':')?;
    let (hour, minute) = (hour.parse::<u64>().ok()?, minute.parse::<u64>().ok()?);
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

impl Preferences {
    fn new(settings: &Value) -> Self {
        let schedule = &settings["schedule"];
        Self {
            dir: string(settings, "downloadDir").into(),
            folder_rules: string(settings, "downloadCategories").into(),
            listen: string(settings, "listen").into(),
            max_http: number(settings, "maxActiveHttp").to_string(),
            schedule: flag(schedule, "enabled"),
            days: std::array::from_fn(|i| schedule["days"][i].as_bool().unwrap_or(true)),
            start: clock_text(number(schedule, "start")),
            end: clock_text(number(schedule, "end")),
            down: number(settings, "torrentDownLimit") / 1_000,
            up: number(settings, "torrentUpLimit") / 1_000,
            max_torrents: number(settings, "maxActiveTorrents"),
            ratio: settings["seedRatio"]
                .as_f64()
                .map(|ratio| ratio.to_string())
                .unwrap_or_default(),
        }
    }
}

impl ShellPages {
    fn settings(&mut self, ui: &mut Ui, state: &Value, out: &mut Vec<Action>) {
        let colors = palette(ui);
        let settings = &state["settings"];
        let results = &state["shellResults"];
        let windows = state["system"]["platform"] == "windows";
        let draft = self
            .settings
            .get_or_insert_with(|| Preferences::new(settings));
        let language = Language::from_state(state);
        page_header(ui, language.page(Page::Settings), "Privacy rules, where and when downloads run, torrent limits, and the proxy for other apps.", None);
        let active_theme = DesktopTheme::from_state(state);
        section(ui, |ui| {
            egui::Sides::new().height(36.0).show(
                ui,
                |ui| ui.label(medium("Appearance", 14.0)),
                |ui| {
                    ui.horizontal(|ui| {
                        for (theme, label, tip) in [
                            (
                                DesktopTheme::Classic,
                                "Classic",
                                "Use TwinTunnel’s charcoal palette and labeled navigation.",
                            ),
                            (
                                DesktopTheme::Midnight,
                                "Midnight",
                                "Use the black palette, compact icon rail, and Nunito font.",
                            ),
                        ] {
                            if ui
                                .selectable_label(active_theme == theme, label)
                                .on_hover_text(tip)
                                .clicked()
                            {
                                emit(out, "set_desktop_theme", json!({"theme": theme.key()}));
                            }
                        }
                    });
                },
            );
        });
        ui.add_space(16.0);
        section(ui, |ui| {
            let help = language.text(
                "Changes navigation and page titles. Other text is shown in English.",
                "Cambia la navegación y los títulos de las páginas. El resto del texto aparece en inglés.",
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(medium(language.text("Language", "Idioma"), 14.0));
                for choice in [Language::English, Language::Spanish] {
                    if ui.selectable_label(language == choice, choice.native_name()).on_hover_text(help).clicked()
                        && language != choice
                    {
                        emit(out, "set_ui_language", json!({"language": choice.code()}));
                    }
                }
            });
            muted(ui, help);
        });
        ui.add_space(16.0);
        direct_privacy(ui, state, out, true);
        ui.add_space(16.0);
        ui.separator();
        section(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(medium("Download folder", 13.0));
                ui.horizontal(|ui| small_icon(ui, Icon::Info, colors.faint))
                    .response
                    .on_hover_text(
                        "Where finished files are saved. Each download can be moved afterwards.",
                    );
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let field_width = (ui.available_width() - 160.0).max(140.0);
                let field = ui
                    .add_sized(
                        [field_width, 36.0],
                        edit_box(&mut draft.dir, "Default download folder")
                            .font(numeric_font(12.0, false)),
                    )
                    .on_hover_text("Choose where new downloads go. Clear it to reset.");
                let browsed = icon_button(
                    ui,
                    Icon::Folder,
                    "Choose the default download folder.",
                    egui::vec2(48.0, 36.0),
                    true,
                );
                let dirty = draft.dir.trim() != string(settings, "downloadDir");
                let (caption, tip) = if dirty {
                    ("Save", "Use this folder for new downloads.")
                } else {
                    ("Saved", "The download folder is saved.")
                };
                let save = ui
                    .add_enabled(
                        dirty,
                        action_button(caption, dirty)
                            .frame_when_inactive(dirty)
                            .min_size(egui::vec2(96.0, 36.0)),
                    )
                    .on_hover_text(tip)
                    .on_disabled_hover_text(tip)
                    .clicked();
                let mut submit = dirty && (field.lost_focus() || save);
                if browsed {
                    if let Some(path) = select_path(Picker::Folder, Some(&draft.dir)) {
                        draft.dir = path;
                        submit = true;
                    }
                }
                if submit {
                    emit(out, "set_download_dir", json!({"dir": draft.dir.trim()}));
                }
            });
        });
        ui.add_space(16.0);
        section(ui, |ui| {
            setting_toggle(
                ui,
                out,
                settings,
                "askDownloadFolder",
                "set_ask_download_folder",
                "Ask where to save every time",
                "Choose a destination before each download starts.",
            );
            setting_toggle(
                ui, out, settings, "organizeDownloads", "set_download_categories",
                "Organize direct downloads by file type",
                "Put new downloads that use the default folder into folders such as Documents and Images.",
            );
            if flag(settings, "organizeDownloads") {
                ui.label(medium("Custom extension rules", 13.0));
                ui.add(egui::TextEdit::multiline(&mut draft.folder_rules).desired_rows(3)
                    .hint_text("pdf=Manuals").desired_width(ui.available_width()))
                    .on_hover_text("Use one extension=Folder rule per line.");
                let dirty = draft.folder_rules != string(settings, "downloadCategories");
                if ui.add_enabled(dirty, action_button("Save folder rules", false))
                    .on_hover_text("Save these rules for new downloads.").clicked() {
                    emit(out, "set_download_categories", json!({"on": true, "rules": draft.folder_rules}));
                }
            }
        });
        ui.add_space(16.0);
        if windows {
            section(ui, |ui| {
                setting_toggle(
                    ui,
                    out,
                    settings,
                    "preventSleep",
                    "set_prevent_sleep",
                    "Keep the PC awake during downloads",
                    "Keep Windows awake while a download is active.",
                );
                egui::Sides::new().height(36.0).show(ui, |ui| ui.label(medium("Play finished media with mpv", 14.0)), |ui| {
                    let on = flag(settings, "useMpv");
                    let caption = if on { "Disable mpv" } else { "Enable mpv" };
                    if ui.add(action_button(caption, false).min_size(egui::vec2(108.0, 36.0)))
                        .on_hover_text("Use mpv for local playback. Enabling can install mpv through Windows Package Manager.").clicked() {
                        emit(out, "set_mpv", json!({"on": !on}));
                    }
                });
            });
            ui.add_space(16.0);
        }
        ui.separator();
        section(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                let icon = ui
                    .allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover())
                    .0;
                paint_icon(ui.painter(), Page::Downloads, icon.center(), colors.muted);
                ui.label(medium("Downloads", 14.0));
            });
            ui.add_space(16.0);
            let mut save_max = false;
            described_control(
                ui,
                "Link downloads at once",
                "The rest wait in line. 0 means no limit. Torrents have their own limit below.",
                egui::vec2(96.0, 36.0),
                |ui| {
                    let max = ui.add_sized([96.0, 36.0], edit_box(&mut draft.max_http, "0"))
                    .on_hover_text("Set how many link downloads can run at once. Use 0 for no limit, or 1 to 32.");
                    save_max = max.lost_focus();
                },
            );
            let max = draft.max_http.trim();
            let max = if max.is_empty() {
                Some(0)
            } else {
                max.parse::<u64>().ok().filter(|limit| *limit <= 32)
            };
            if let Some(max) =
                max.filter(|max| save_max && *max != number(settings, "maxActiveHttp"))
            {
                emit(out, "set_download_settings", json!({"maxActiveHttp": max}));
            }
            if max.is_none() {
                colored(ui, "Use a link download limit from 0 to 32.", RED);
            }
            ui.add_space(16.0);
            ui.separator();
            ui.add_space(16.0);
            let mut toggle_window = false;
            described_control(ui, "Download window",
                "Downloads run only on these days and hours, for example on a night-time data plan. Outside it they wait; Start now runs one anyway. Sharing finished torrents isn’t affected.",
                egui::vec2(36.0, 20.0), |ui| {
                toggle_window = toggle(ui, true, draft.schedule, "Download window", "On: downloads wait outside the window. Off: they run any time.");
            });
            if toggle_window {
                draft.schedule = !draft.schedule;
            }
            let mut save_window = toggle_window;
            if draft.schedule {
                ui.add_space(16.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let one_day = draft.days.iter().filter(|&&on| on).count() == 1;
                    for (index, day) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].into_iter().enumerate() {
                        let permitted = draft.days[index];
                        if ui.add_enabled(!one_day || !permitted, action_button(&day[..1], permitted).min_size(egui::vec2(32.0, 32.0)))
                            .on_hover_text(format!("Allow downloads to begin on {day}.")).on_disabled_hover_text("Keep at least one day selected.").clicked() {
                            draft.days[index] = !permitted;
                            save_window = true;
                        }
                    }
                    ui.add_space(18.0);
                    let start = input(ui, &mut draft.start, 112.0, "00:00", "When the window opens, using local time.");
                    faint(ui, "to", 12.0);
                    let end = input(ui, &mut draft.end, 112.0, "00:00", "When the window closes. Earlier means overnight. The same time means all day.");
                    save_window |= start.lost_focus() || end.lost_focus();
                });
            }
            let times = clock_time(&draft.start)
                .zip(clock_time(&draft.end))
                .or_else(|| {
                    (!draft.schedule).then(|| {
                        (
                            number(&settings["schedule"], "start"),
                            number(&settings["schedule"], "end"),
                        )
                    })
                });
            match times {
                Some((start, end)) if save_window => {
                    emit(
                        out,
                        "set_download_settings",
                        json!({"schedule": {"enabled": draft.schedule, "days": draft.days, "start": start, "end": end}}),
                    );
                }
                None if draft.schedule => {
                    colored(ui, "Enter times in 24-hour HH:MM format.", RED);
                }
                _ => {}
            }
        });
        ui.add_space(16.0);
        ui.separator();
        section(ui, |ui| {
            title(ui, "Back up settings");
            muted(ui, "Back up your settings, VPN tunnels and routes. Optionally include the download queue.");
            ui.horizontal_wrapped(|ui| {
                if button(
                    ui,
                    "Export backup",
                    "Choose a file to save a private backup.",
                ) {
                    if let Some(path) = select_path(Picker::ExportBackup, None) {
                        self.modal = Some(Form::Backup {
                            path,
                            include_downloads: true,
                            importing: false,
                        });
                    }
                }
                if button(
                    ui,
                    "Restore backup",
                    "Choose a backup and review before replacing current settings.",
                ) {
                    if let Some(path) = select_path(Picker::Backup, None) {
                        emit(out, "inspect_backup", json!({"path": path}));
                        self.modal = Some(Form::Backup {
                            path,
                            include_downloads: false,
                            importing: true,
                        });
                    }
                }
            });
        });
        if windows {
            ui.add_space(16.0);
            ui.separator();
            section(ui, |ui| {
                if results["startup_status"].is_object() {
                    setting_toggle(
                        ui,
                        out,
                        &results["startup_status"],
                        "enabled",
                        "set_startup",
                        "Start with Windows",
                        "Start TwinTunnel when you sign in.",
                    );
                } else {
                    egui::Sides::new().show(
                        ui,
                        |ui| title(ui, "Start with Windows"),
                        |ui| {
                            if button(
                                ui,
                                "Check status",
                                "Check whether TwinTunnel starts when you sign in.",
                            ) {
                                emit(out, "startup_status", json!({}));
                            }
                        },
                    );
                }
                ui.separator();
                egui::Sides::new().show(
                    ui,
                    |ui| title(ui, "Administrator rights"),
                    |ui| {
                        let admin = &results["admin_status"];
                        if flag(admin, "askOnce") && flag(admin, "admin") {
                            if button(
                                ui,
                                "Ask when needed",
                                "Remove the saved startup permission and ask only when required.",
                            ) {
                                emit(out, "remove_admin_tasks", json!({}));
                            }
                        } else if !flag(&state["system"], "admin")
                            && button(
                                ui,
                                "Restart as administrator",
                                "Restart with administrator rights.",
                            )
                        {
                            emit(out, "elevate", json!({"whole": false}));
                        }
                    },
                );
                muted(
                    ui,
                    if flag(&state["system"], "admin") {
                        "Running with administrator rights."
                    } else {
                        "Windows may ask for administrator rights when a routing feature needs them."
                    },
                );
            });
            ui.add_space(16.0);
            ui.separator();
            section(ui, |ui| {
                title(ui, "Browser extension");
                let info = &results["extension_info"];
                let bridge = &results["bridge_status"];
                if flag(bridge, "connected") {
                    colored(ui, "Extension connected.", GREEN);
                } else {
                    muted(
                        ui,
                        "Use the TwinTunnel browser extension to send links to Downloads.",
                    );
                }
                for (key, label) in [
                    ("path", "Copy Chrome folder"),
                    ("firefox", "Copy Firefox folder"),
                ] {
                    let path = string(info, key);
                    if !path.is_empty()
                        && button(ui, label, "Copy the extension’s local folder path.")
                    {
                        ui.ctx().copy_text(path.to_owned());
                    }
                }
                if button(
                    ui,
                    "Refresh extension status",
                    "Check for the browser extension connection.",
                ) {
                    emit(out, "extension_info", json!({}));
                    emit(out, "bridge_status", json!({}));
                }
            });
        }
        ui.add_space(16.0);
        ui.separator();
        section(ui, |ui| {
            title(ui, "Torrents");
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::DragValue::new(&mut draft.down)
                        .range(0..=1_000_000)
                        .prefix("Down ")
                        .suffix(" KB/s"),
                )
                .on_hover_text("Set the combined torrent download limit. Zero means unlimited.");
                ui.add(
                    egui::DragValue::new(&mut draft.up)
                        .range(0..=1_000_000)
                        .prefix("Up ")
                        .suffix(" KB/s"),
                )
                .on_hover_text("Set the combined torrent upload limit. Zero means unlimited.");
                ui.add(
                    egui::DragValue::new(&mut draft.max_torrents)
                        .range(0..=32)
                        .prefix("Active "),
                )
                .on_hover_text("Set the maximum active torrents. Zero means unlimited.");
            });
            input(
                ui,
                &mut draft.ratio,
                180.0,
                "Seed ratio (unlimited)",
                "Enter a positive share ratio or leave it empty to seed without a ratio limit.",
            );
            let ratio = parse_optional_amount(&draft.ratio, f64::MIN_POSITIVE, f64::MAX);
            if primary(
                ui,
                "Save",
                "Save the torrent limits and share ratio.",
                ratio.is_ok(),
            ) {
                emit(
                    out,
                    "set_torrent_settings",
                    json!({"downLimit": draft.down * 1_000, "upLimit": draft.up * 1_000,
                    "maxActive": draft.max_torrents, "seedRatio": ratio.ok().flatten()}),
                );
            }
            if windows {
                let is_default = flag(&results["torrent_default_app"], "isDefault");
                ui.separator();
                egui::Sides::new().shrink_left().wrap().show(
                    ui,
                    |ui| {
                        muted(
                            ui,
                            if is_default {
                                "Magnet links and .torrent files open in TwinTunnel."
                            } else {
                                "Open magnet links and .torrent files in TwinTunnel."
                            },
                        )
                    },
                    |ui| {
                        if !is_default
                            && button(
                                ui,
                                "Set as default",
                                "Ask Windows to use TwinTunnel for magnets and torrents.",
                            )
                        {
                            emit(out, "set_torrent_default_app", json!({}));
                        }
                    },
                );
            }
        });
        ui.add_space(16.0);
        ui.separator();
        section(ui, |ui| {
            title(ui, "Proxy address");
            ui.horizontal_wrapped(|ui| {
                let field = input(
                    ui,
                    &mut draft.listen,
                    300.0,
                    "127.0.0.1:1080",
                    "Set the loopback address and port other apps use.",
                );
                if button(ui, "Save", "Restart the proxy on this address.")
                    || field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))
                {
                    emit(out, "set_listen", json!({"listen": draft.listen.trim()}));
                }
            });
            if let Some(error) = state["proxyError"].as_str() {
                colored(ui, error, RED);
            }
        });
        ui.add_space(16.0);
        panel(ui)
            .fill(colors.surface.gamma_multiply(0.90))
            .show(ui, |ui| crate::ui::recent_activity(ui, &state["events"]));
        ui.add_space(16.0);
        ui.separator();
        section(ui, |ui| {
            title(ui, "About");
            muted(ui, "TwinTunnel 0.3.0 beta · WireGuard tunnels with boringtun and smoltcp, torrents with librqbit, and Whole PC routing with Wintun and tun2proxy.");
            muted(
                ui,
                "MIT licensed. Bundled libraries retain their own licenses.",
            );
        });
    }
}

fn setting_toggle(
    ui: &mut Ui,
    out: &mut Vec<Action>,
    settings: &Value,
    key: &str,
    command: &'static str,
    label: &str,
    tip: &str,
) {
    let on = flag(settings, key);
    egui::Sides::new().height(24.0).shrink_left().wrap().show(
        ui,
        |ui| ui.label(medium(label, 14.0)),
        |ui| {
            if toggle(ui, true, on, label, tip) {
                emit(out, command, json!({"on": !on}));
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_liveness_alone_cannot_claim_a_firewall_filter() {
        let mut item = json!({"running": true, "enabled": true});
        assert_eq!(protection_label(&item), "Protection unavailable");
        item["protection"] = json!("requested");
        assert_eq!(protection_label(&item), "Protection requested");
        item["protection"] = json!("protected");
        assert_eq!(protection_label(&item), "Filter applied");
        item["folder"] = json!(true);
        assert_ne!(protection_label(&item), "Filter applied");
        item["protection"] = json!("best_effort");
        assert_eq!(protection_label(&item), "Best effort");
        item["enabled"] = json!(false);
        assert_eq!(protection_label(&item), "Off");
    }

    #[test]
    fn network_card_grip_reorders_across_rows_and_leaves_the_toggle_clickable() {
        let state = json!({"links": [
            {"id": "ethernet", "name": "Ethernet", "enabledInSettings": true},
            {"id": "wifi", "name": "Wi-Fi", "enabledInSettings": true},
            {"id": "phone", "name": "Phone", "enabledInSettings": true},
        ]});
        let ctx = egui::Context::default();
        let mut desktop = crate::ui::Desktop::default();
        let mut page = ShellPages::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(920.0, 700.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input.clone(), |ctx| {
            desktop.show(ctx, &state);
        });
        let mut frame = |events| {
            let mut out = Vec::new();
            let output = ctx.run(
                egui::RawInput {
                    events,
                    ..input.clone()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ScrollArea::vertical()
                            .show(ui, |ui| page.network_cards(ui, &state, &mut out, false));
                    });
                },
            );
            (output, out)
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let (render, _) = frame(vec![]);
        let colors = crate::ui::Palette::for_theme(DesktopTheme::Midnight);
        let cards: Vec<_> = render
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect)
                    if rect.fill == globe_card_fill(colors.surface)
                        && rect.rect.height() > 100.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(cards.len(), 3);
        assert!(cards[0].top() < cards[2].top());
        let grip = render
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle)
                    if circle.radius == 1.25 && cards[0].contains(circle.center) =>
                {
                    Some(circle.center)
                }
                _ => None,
            })
            .expect("visible grip");
        let toggle = render
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.size() - egui::vec2(36.0, 20.0)).length() < 0.1
                        && cards[0].contains_rect(rect.rect) =>
                {
                    Some(rect.rect.center())
                }
                _ => None,
            })
            .expect("enable toggle");
        let (hover, _) = frame(vec![egui::Event::PointerMoved(grip)]);
        assert_eq!(hover.platform_output.cursor_icon, egui::CursorIcon::Grab);
        let (_, actions) = frame(vec![button(grip, true)]);
        assert!(actions.is_empty());

        let target = cards[2].center();
        let (drag, actions) = frame(vec![egui::Event::PointerMoved(target)]);
        assert_eq!(drag.platform_output.cursor_icon, egui::CursorIcon::Grabbing);
        assert!(drag.shapes.iter().any(|shape| matches!(
            &shape.shape,
            egui::Shape::Rect(rect) if rect.stroke.color == BLUE && rect.rect.contains(target)
        )));
        assert!(drag.shapes.iter().any(|shape| matches!(
            &shape.shape,
            egui::Shape::Rect(rect) if rect.stroke.color == BLUE && rect.fill == colors.raised
        )));
        assert!(actions.is_empty());
        let (_, actions) = frame(vec![button(target, false)]);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].0, "reorder_network");
        assert_eq!(actions[0].1, json!({"id": "ethernet", "target": "phone"}));

        let (_, actions) = frame(vec![
            egui::Event::PointerMoved(toggle),
            button(toggle, true),
        ]);
        assert!(actions.is_empty());
        let (_, actions) = frame(vec![button(toggle, false)]);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].0, "update_network");
        assert_eq!(actions[0].1, json!({"id": "ethernet", "enabled": false}));
    }

    #[test]
    fn network_card_drag_scrolls_only_near_vertical_edges() {
        let viewport = egui::Rect::from_min_max(egui::pos2(80.0, 60.0), egui::pos2(800.0, 680.0));
        assert!(network_drag_scroll(viewport, egui::pos2(440.0, 65.0)) > 0.0);
        assert!(network_drag_scroll(viewport, egui::pos2(440.0, 675.0)) < 0.0);
        assert_eq!(network_drag_scroll(viewport, viewport.center()), 0.0);
        assert_eq!(network_drag_scroll(viewport, egui::pos2(60.0, 65.0)), 0.0);
    }

    #[test]
    fn whole_pc_off_card_fits_and_centers_its_controls_at_desktop_scales() {
        let state = json!({
            "links": [{"usable": true}],
            "system": {"on": false, "platform": "windows", "admin": false}
        });
        for (width, scale) in [
            (980.0, 1.0),
            (980.0, 1.25),
            (980.0, 1.5),
            (1240.0, 1.0),
            (1240.0, 1.25),
            (1240.0, 1.5),
        ] {
            let ctx = egui::Context::default();
            let mut desktop = crate::ui::Desktop::default();
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width / scale, 640.0),
                )),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let _ = ctx.run(input.clone(), |ctx| {
                desktop.show(ctx, &state);
            });
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(60, 0)))
                    .show(ctx, |ui| whole_pc(ui, &state, &mut Vec::new()));
            });
            let rectangles: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) => Some(rect),
                    _ => None,
                })
                .collect();
            let surface = crate::ui::Palette::for_theme(DesktopTheme::Midnight).surface;
            let card = rectangles
                .iter()
                .find(|r| r.fill == globe_card_fill(surface) && r.rect.width() > 300.0)
                .expect("Whole PC routing card")
                .rect;
            assert!(
                (68.0..=80.0).contains(&card.height()),
                "{width} at {scale}: {card:?}"
            );
            for (width, height) in [(40.0_f32, 40.0), (36.0, 20.0)] {
                let control = rectangles
                    .iter()
                    .find(|r| {
                        card.contains_rect(r.rect)
                            && (r.rect.width() - width).abs() < 1.0
                            && (r.rect.height() - height).abs() < 1.0
                    })
                    .expect("badge or toggle")
                    .rect;
                assert!((control.center().y - card.center().y).abs() < 1.0);
            }
        }
    }

    #[test]
    fn globe_columns_keep_compact_space_and_open_the_wide_page_edges() {
        for width in [880.0, 1440.0] {
            let ctx = egui::Context::default();
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 400.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new())
                        .show(ctx, |ui| {
                            let page_left = ui.min_rect().left();
                            let compact = width < COMPACT_GLOBE_WIDTH;
                            let speed_width = if compact { width } else { width * 0.65 };
                            network_speed_column(ui, |ui| {
                                assert!((ui.min_rect().left() - page_left).abs() < 1.0);
                                assert!((ui.available_width() - speed_width).abs() < 1.0);
                                ui.add_space(8.0);
                            });
                            let inset = if compact { 0.0 } else { width * 0.34 };
                            globe_right_column(ui, |ui| {
                                assert!((ui.min_rect().left() - page_left - inset).abs() < 1.0);
                                assert!((ui.available_width() - (width - inset)).abs() < 1.0);
                                ui.add_space(8.0);
                            });
                            assert!((ui.available_width() - width).abs() < 1.0);
                        });
                },
            );
        }
    }

    #[test]
    fn legacy_program_rules_save_without_process_inheritance() {
        let app = json!({"id": "app", "name": "App", "path": "C:/Apps/App.exe",
            "networks": ["wifi"], "enabled": true, "children": true});
        let draft = AppDraft::from_value(&app);
        let rule = draft.rule(&["wifi"]);
        assert_eq!(rule["children"], false);
        assert_eq!(rule["path"], app["path"]);
        assert_eq!(rule["folder"], false);
    }

    #[test]
    fn picking_a_folder_submits_a_folder_scope() {
        let mut draft = AppDraft {
            enabled: true,
            ..AppDraft::default()
        };
        draft.select(r"C:\Apps\Studio".to_owned(), "Studio".to_owned(), true);
        let rule = draft.rule(&["ethernet"]);
        assert_eq!(rule["folder"], true);
        assert_eq!(rule["children"], false);
        assert_eq!(rule["networks"], json!(["ethernet"]));
        assert_eq!(path_key(r"C:\Apps\Studio\"), path_key("c:/apps/studio"));
    }
}
