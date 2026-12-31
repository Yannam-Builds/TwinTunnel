use crate::{
    locale::Language,
    model::{Action, DesktopTheme},
    pages::Pages,
    transfers::globe,
};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Painter,
    Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType,
};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "caption.rs"]
mod caption;
#[cfg(windows)]
#[path = "cjk_fonts.rs"]
mod cjk_fonts;

pub(crate) fn request_filename_font(ctx: &egui::Context, name: &str) {
    #[cfg(windows)]
    cjk_fonts::request(ctx, name);
    #[cfg(not(windows))]
    let _ = (ctx, name);
}

const FG: Color32 = Color32::from_gray(250);

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub(crate) bg: Color32,
    pub(crate) rail: Color32,
    pub(crate) surface: Color32,
    pub(crate) raised: Color32,
    pub(crate) line: Color32,
    pub(crate) fg: Color32,
    pub(crate) muted: Color32,
    pub(crate) faint: Color32,
}

impl Palette {
    pub(crate) fn for_theme(theme: DesktopTheme) -> Self {
        match theme {
            DesktopTheme::Classic => Self {
                bg: Color32::from_rgb(9, 9, 11),
                rail: Color32::from_rgb(12, 12, 14),
                surface: Color32::from_rgb(17, 17, 19),
                raised: Color32::from_rgb(24, 24, 27),
                line: Color32::from_rgb(35, 35, 38),
                fg: FG,
                muted: Color32::from_rgb(161, 161, 170),
                faint: Color32::from_rgb(113, 113, 122),
            },
            DesktopTheme::Midnight => Self {
                bg: Color32::BLACK,
                rail: Color32::BLACK,
                surface: Color32::from_gray(11),
                raised: Color32::from_gray(21),
                line: Color32::from_gray(28),
                fg: FG,
                muted: Color32::from_gray(161),
                faint: Color32::from_gray(129),
            },
        }
    }
}

fn classic(ui: &Ui) -> bool {
    ui.visuals().panel_fill == Palette::for_theme(DesktopTheme::Classic).bg
}

pub(crate) fn palette(ui: &Ui) -> Palette {
    Palette::for_theme(if classic(ui) {
        DesktopTheme::Classic
    } else {
        DesktopTheme::Midnight
    })
}
const OK: Color32 = Color32::from_rgb(74, 222, 128);
const WARN: Color32 = Color32::from_rgb(252, 205, 107);
const BAD: Color32 = Color32::from_rgb(248, 113, 113);
const SIDEBAR: f32 = 64.0;
const CLASSIC_SIDEBAR: f32 = 200.0;
const RAIL_BUTTON_SIZE: f32 = 44.0;
const CONTENT_MAX: f32 = 1440.0;
const HISTORY_MS: f64 = 120_000.0;
const HISTORY_BUFFER_MS: f64 = 1_500.0;
const MAX_SAMPLE_GAP_MS: i64 = 4_000;
const MOTION_PREFERENCE: &str = "desktop-reduced-motion";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Overview,
    Networks,
    // @personal-begin
    Search,
    // @personal-end
    Downloads,
    WholePc,
    OtherApps,
    Settings,
}

// @personal-begin
const NAV: [(Page, &str); 7] = [
// @personal-end
// @public: const NAV: [(Page, &str); 6] = [
    (Page::Overview, "Check traffic, networks and their exit locations."),
    (Page::Networks, "View connections and their tunnels."),
    // @personal-begin
    (Page::Search, "Find torrents on the sites you choose."),
    // @personal-end
    (Page::Downloads, "Download files and torrents across your networks."),
    (Page::WholePc, "View whole-PC routing."),
    (Page::OtherApps, "View program routes and the local proxy."),
    (Page::Settings, "View download and routing settings."),
];

pub struct Desktop {
    page: Page,
    pages: Pages,
    themed: Option<DesktopTheme>,
    chart_sample: Option<i64>,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            page: Page::Overview,
            pages: Pages::default(),
            themed: None,
            chart_sample: None,
        }
    }
}

impl Desktop {
    pub fn show(&mut self, ctx: &egui::Context, state: &Value) -> Vec<Action> {
        let appearance = DesktopTheme::from_state(state);
        if self.themed != Some(appearance) {
            let first = self.themed.is_none();
            theme(ctx, appearance);
            self.themed = Some(appearance);
            ctx.request_repaint();
            if first {
                return Vec::new();
            }
        } else {
            #[cfg(windows)]
            if cjk_fonts::changed(ctx) {
                let mut fonts = ctx.fonts(|fonts| fonts.definitions().clone());
                cjk_fonts::attach(ctx, &mut fonts);
                ctx.set_fonts(fonts);
            }
        }
        let colors = Palette::for_theme(appearance);
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new(MOTION_PREFERENCE),
                state["reducedMotion"].as_bool().unwrap_or(true),
            )
        });
        let mut actions = Vec::new();
        self.sidebar(ctx, state, &mut actions);
        egui::CentralPanel::default()
            .frame(Frame::new().fill(colors.bg))
            .show(ctx, |ui| {
                self.pages.show_backdrop(ui, self.page, state);
                let old = appearance == DesktopTheme::Classic;
                let side = if old && ui.available_width() < 824.0 {
                    24
                } else if ui.available_width() >= 1_200.0 && !old {
                    44
                } else {
                    32
                };
                let rect = content_column(ui.max_rect(), appearance);
                let mut column = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("content-column")
                        .max_rect(rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                column.spacing_mut().item_spacing.y = 0.0;
                Frame::new()
                    .inner_margin(Margin {
                        left: side,
                        right: side,
                        top: if old { 44 } else { 42 },
                        bottom: 0,
                    })
                    .show(&mut column, |ui| {
                        if let Some(notice) = state["notice"].as_str().filter(|s| !s.is_empty()) {
                            Frame::new()
                                .fill(colors.raised)
                                .stroke(Stroke::new(1.0_f32, colors.line))
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    egui::Sides::new().truncate().show(
                                        ui,
                                        |ui| ui.label(text(notice, 13.0, FG)),
                                        |ui| {
                                            if ui
                                                .button("Dismiss")
                                                .on_hover_text("Dismiss this message.")
                                                .clicked()
                                            {
                                                actions.push(Action("dismiss", json!({})));
                                            }
                                        },
                                    );
                                });
                            ui.add_space(8.0);
                        }
                        if self.page == Page::Overview && !yes(&state["restartRequired"]) {
                            self.pages.leave_shell();
                            egui::ScrollArea::vertical()
                                .id_salt("overview")
                                .show(ui, |ui| {
                                    self.overview(ui, state, &mut actions);
                                    ui.add_space(48.0);
                                });
                        } else {
                            self.chart_sample = None;
                            self.pages.show(ui, self.page, state, &mut actions);
                        }
                    });
            });
        actions.retain(|action| {
            if action.0 != "navigate" {
                return true;
            }
            if let Some(page) = match action.1["page"].as_str() {
                Some("overview") => Some(Page::Overview),
                Some("networks") => Some(Page::Networks),
                // @personal-begin
                Some("search") => Some(Page::Search),
                // @personal-end
                Some("downloads") => Some(Page::Downloads),
                Some("wholepc") => Some(Page::WholePc),
                Some("apps") => Some(Page::OtherApps),
                Some("settings") => Some(Page::Settings),
                _ => None,
            } {
                self.page = page;
                ctx.request_repaint();
            }
            false
        });
        caption::show(ctx, appearance);
        actions
    }

    fn sidebar(&mut self, ctx: &egui::Context, state: &Value, actions: &mut Vec<Action>) {
        let appearance = DesktopTheme::from_state(state);
        let old = appearance == DesktopTheme::Classic;
        let colors = Palette::for_theme(appearance);
        let padding = if old { 12 } else { 9 };
        egui::SidePanel::left("desktop-nav")
            .exact_width(if old { CLASSIC_SIDEBAR } else { SIDEBAR })
            .resizable(false)
            .frame(Frame::new().fill(colors.rail).inner_margin(Margin {
                left: padding,
                right: padding,
                top: if old { 16 } else { 8 },
                bottom: if old { 11 } else { 10 },
            }))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if old {
                    let edge = ui.max_rect().right() + f32::from(padding) - 0.5;
                    ui.painter().vline(
                        edge,
                        ui.clip_rect().y_range(),
                        Stroke::new(1.0_f32, colors.line),
                    );
                }
                ui.vertical_centered(|ui| {
                    let width = if old {
                        ui.available_width()
                    } else {
                        RAIL_BUTTON_SIZE
                    };
                    let (brand, response) =
                        ui.allocate_exact_size(vec2(width, 36.0), Sense::hover());
                    let mark = if old {
                        Rect::from_min_size(brand.min + vec2(8.0, 4.0), Vec2::splat(32.0))
                    } else {
                        Rect::from_center_size(brand.center(), Vec2::splat(29.0))
                    };
                    paint_logo(ui.painter(), mark);
                    if old {
                        paint_run(
                            ui.painter(),
                            brand.left_center() + vec2(50.0, 2.0),
                            Align2::LEFT_CENTER,
                            tracked_run("TwinTunnel", strong_font(15.0), FG, -0.375),
                            FG,
                        );
                    }
                    response
                        .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, "TwinTunnel"));
                });
                ui.add_space(if old { 18.0 } else { 14.0 });

                let links = items(&state["links"]);
                let up = links.iter().filter(|l| yes(&l["usable"])).count();
                let running = items(&state["downloads"])
                    .iter()
                    .filter(|d| d["status"] == "running")
                    .count();
                let offline = yes(&state["offline"]);
                let network_color = if offline {
                    BAD
                } else if up > 0 {
                    OK
                } else {
                    WARN
                };
                let whole_pc = yes(&state["system"]["on"]);
                let reduced = state["reducedMotion"].as_bool().unwrap_or(true);
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = if old { 2.0 } else { 4.0 };
                    let language = Language::from_state(state);
                    for (page, tip) in NAV {
                        let status = match page {
                            Page::Networks => Some(NavStatus {
                                caption: if offline {
                                    "Engine not responding".into()
                                } else {
                                    format!("{up} of {} networks up", links.len())
                                },
                                badge: format!("{up}/{}", links.len()),
                                color: network_color,
                            }),
                            Page::Downloads if running > 0 => Some(NavStatus {
                                caption: format!("{running} active downloads"),
                                badge: running.to_string(),
                                color: OK,
                            }),
                            Page::WholePc if whole_pc => Some(NavStatus {
                                caption: "Whole PC routed".into(),
                                badge: String::new(),
                                color: OK,
                            }),
                            _ => None,
                        };
                        if nav_button(
                            ui,
                            page,
                            language.page(page),
                            tip,
                            status.as_ref(),
                            self.page == page,
                            reduced,
                        ) {
                            self.page = page;
                        }
                    }
                });
                ui.with_layout(
                    Layout::bottom_up(if old { Align::Min } else { Align::Center }),
                    |ui| {
                        if old {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            classic_status(ui, up, offline, network_color, whole_pc);
                        }
                        slow_mode(ui, state, actions);
                    },
                );
            });
    }

    fn overview(&mut self, ui: &mut Ui, state: &Value, out: &mut Vec<Action>) {
        let colors = palette(ui);
        let heading = Language::from_state(state).page(Page::Overview);
        if classic(ui) {
            ui.label(tight_semibold(heading, 20.0));
            ui.add_space(24.0);
        } else {
            page_header(
                ui,
                heading,
                "Monitor traffic and see where your networks reach the internet.",
                None,
            );
        }
        let links = items(&state["links"]);
        if links.len() < 2 {
            panel(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(semibold("Getting started", 14.0));
                ui.add_space(12.0);
                for (label, tip, complete, page) in [
                    (
                        "Add your first network",
                        "Add a connection, such as Ethernet with a Cloudflare WARP tunnel.",
                        !links.is_empty(),
                        Page::Networks,
                    ),
                    (
                        "Add a second network",
                        "Add another adapter, such as your phone over USB tethering.",
                        false,
                        Page::Networks,
                    ),
                    (
                        "Use it",
                        "Start a download, turn on Whole PC, or set up the SOCKS5 proxy in an app.",
                        !items(&state["downloads"]).is_empty() || yes(&state["system"]["on"]),
                        Page::Downloads,
                    ),
                ] {
                    if ui
                        .add(
                            egui::Button::new(text(
                                format!("{}   {label}", if complete { "✓" } else { "○" }),
                                14.0,
                                if complete { colors.faint } else { FG },
                            ))
                            .frame(false),
                        )
                        .on_hover_text(tip)
                        .clicked()
                    {
                        self.page = page;
                        ui.ctx().request_repaint();
                    }
                }
            });
            ui.add_space(24.0);
        }
        let active = links.iter().filter(|l| yes(&l["usable"])).count();
        let down = sum(links, "down");
        let up = sum(links, "up");
        panel(ui).show(ui, |ui| {
            let width = ui.available_width();
            ui.set_min_width(width);
            let (metrics, response) = ui.allocate_exact_size(vec2(width, 85.0), Sense::hover());
            let counter_rect = Rect::from_min_size(metrics.min, vec2(width, 60.0));
            let (down_num, down_unit) =
                live_rate(ui, response.id.with("download"), counter_rect, down);
            let (up_num, up_unit) = live_rate(ui, response.id.with("upload"), counter_rect, up);
            let counters = [
                ("Combined download", down_num, down_unit, 32.0, "Download speed of everything going through TwinTunnel, all networks added together."),
                ("Upload", up_num, up_unit, 22.0, "Upload speed, all networks together."),
                (
                    "Connections",
                    links
                        .iter()
                        .fold(0u64, |n, l| {
                            n.saturating_add(l["active"].as_u64().unwrap_or_default())
                        })
                        .to_string(),
                    "open",
                    22.0,
                    "Connections open right now. Each one goes over a single network.",
                ),
                ("Networks", format!("{active}/{}", links.len()), "up", 22.0, "Networks that can carry traffic right now, out of all you have added."),
            ];
            for (index, (label, n, unit, size, tip)) in counters.into_iter().enumerate()
            {
                let available = (width - 48.0).max(0.0);
                let x = metrics.left() + available * [0.0, 1.4, 2.4, 3.4][index] / 4.4 + 16.0 * index as f32;
                ui.painter().text(
                    pos2(x, metrics.top() + 2.0),
                    Align2::LEFT_TOP,
                    label,
                    FontId::proportional(12.0),
                    colors.muted,
                );
                let number = paint_run(ui.painter(),
                    pos2(x, metrics.top() + 55.0),
                    Align2::LEFT_BOTTOM,
                    tracked_run(&n, numeric_font(size, true), FG, -0.02 * size),
                    FG,
                );
                ui.painter().text(
                    pos2(number.right() + 6.0, metrics.top() + 52.0),
                    Align2::LEFT_BOTTOM,
                    unit,
                    FontId::proportional(12.0),
                    colors.muted,
                );
                ui.interact(
                    Rect::from_min_size(pos2(x, metrics.top()), vec2(available / 4.4, 60.0)),
                    ui.id().with(label),
                    Sense::hover(),
                ).on_hover_text(tip);
            }
            ui.painter().hline((metrics.left() - 19.0)..=(metrics.right() + 19.0), metrics.bottom() - 5.0, Stroke::new(1.0_f32, colors.line));
            ui.add_space(9.0);
            egui::Sides::new().show(
                ui,
                |ui| ui.label(semibold("Download history", 14.0)),
                |ui| ui.label(text("Last 2 minutes", 12.0, colors.muted)),
            );
            ui.add_space(9.0);
            self.chart(
                ui,
                items(&state["history"]),
                links,
                if down + up == 0.0 {
                    Some(if active == 0 {
                        "Add a network to get started"
                    } else {
                        "Nothing is downloading right now"
                    })
                } else {
                    None
                },
            );
            if !links.is_empty() {
                ui.add_space(12.0);
                chart_legend(ui, links);
            }
        });
        ui.add_space(24.0);

        let gap = 20.0;
        let width = (ui.available_width() - gap).max(0.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(
                vec2(width * (1.55 / 2.55), 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    panel(ui).show(ui, |ui| {
                        self.networks(ui, links, down);
                        self.overview_shortcuts(ui);
                    });
                },
            );
            ui.allocate_ui_with_layout(
                vec2(width * (1.0 / 2.55), 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    Frame::new()
                        .inner_margin(Margin {
                            left: 18,
                            right: 0,
                            top: 16,
                            bottom: 0,
                        })
                        .show(ui, |ui| network_locations(ui, state, links, out));
                },
            );
        });
    }

    fn networks(&mut self, ui: &mut Ui, links: &[Value], down: f64) {
        let colors = palette(ui);
        ui.set_min_width(ui.available_width());
        egui::Sides::new().show(
            ui,
            |ui| ui.label(tight_semibold("Networks", 14.0)),
            |ui| {
                if ui
                    .add(
                        egui::Button::new(medium("Manage", 13.0).color(colors.muted))
                            .frame_when_inactive(false)
                            .min_size(vec2(72.0, 32.0)),
                    )
                    .on_hover_text("Open the Networks page.")
                    .clicked()
                {
                    self.page = Page::Networks;
                    ui.ctx().request_repaint();
                }
            },
        );
        ui.add_space(12.0);
        if links.is_empty() {
            ui.add_space(18.0);
            ui.vertical_centered(|ui| ui.label(text("No networks yet.", 14.0, colors.faint)));
            ui.add_space(18.0);
        }
        for link in links {
            let name = field(link, "name", "Network");
            let provider = if yes(&link["vpn"]) {
                field(link, "provider", "WireGuard")
            } else {
                "No VPN"
            };
            let (status, color) = match link["state"]["kind"].as_str() {
                Some("up") => ("Connected", OK),
                Some("connecting") => ("Connecting", WARN),
                Some("paused") => ("Paused", colors.muted),
                Some("no_adapter") => ("Adapter disconnected", WARN),
                Some("no_internet") => ("No internet", WARN),
                Some("capped") => ("Data limit reached", WARN),
                Some("error") => ("Network error", BAD),
                _ => ("Waiting for a connection", colors.muted),
            };
            let speed = number(link, "down");
            let share = if down > 0.0 {
                speed * 100.0 / down
            } else {
                0.0
            };

            let (row, hover) =
                ui.allocate_exact_size(vec2(ui.available_width(), 37.0), Sense::hover());
            if link != &links[0] {
                ui.painter()
                    .hline(row.x_range(), row.top(), Stroke::new(1.0_f32, colors.line));
            }
            ui.painter()
                .circle_filled(row.left_center() + vec2(4.0, 0.0), 4.0, color);
            let provider_x = row.left() + row.width() * 0.51;
            let id = field(link, "id", name);
            let (value, units) = live_rate(ui, ui.id().with(("network-download", id)), row, speed);
            ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("network-name", id))
                    .max_rect(Rect::from_min_max(
                        pos2(row.left() + 20.0, row.top()),
                        pos2(provider_x - 8.0, row.bottom()),
                    ))
                    .layout(Layout::left_to_right(Align::Center)),
            )
            .add(egui::Label::new(text(name, 14.0, FG)).truncate())
            .on_hover_text(format!(
                "{name}. {status}. {share:.0}% of current download speed."
            ));
            ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("network-provider", id))
                    .max_rect(Rect::from_min_max(
                        pos2(provider_x, row.top()),
                        pos2(row.right() - 85.0, row.bottom()),
                    ))
                    .layout(Layout::left_to_right(Align::Center)),
            )
            .add(egui::Label::new(text(provider, 12.0, colors.muted)).truncate())
            .on_hover_text(provider);
            paint_run(
                ui.painter(),
                row.right_center(),
                Align2::RIGHT_CENTER,
                tracked_run(
                    &format!("{value} {units}"),
                    numeric_font(12.0, false),
                    colors.muted,
                    -0.24,
                ),
                colors.muted,
            );
            hover.on_hover_text(format!("{status}. {share:.0}% of current download speed."));
        }
        if !links.is_empty() && links.iter().all(|link| !yes(&link["vpn"])) {
            ui.add_space(12.0);
            ui.label(text("None of your networks has a VPN tunnel, so traffic leaves with your real IP address.", 12.0, WARN));
        }
    }

    fn overview_shortcuts(&mut self, ui: &mut Ui) {
        ui.add_space(16.0);
        ui.horizontal_wrapped(|ui| {
            if overview_action(
                ui,
                Page::Downloads,
                "Download",
                "Paste a link or magnet, or open a .torrent file.",
                true,
            ) {
                self.page = Page::Downloads;
                ui.ctx().request_repaint();
            }
            if overview_action(
                ui,
                Page::WholePc,
                "Whole PC",
                "Route PC traffic through your networks and tunnels.",
                false,
            ) {
                self.page = Page::WholePc;
                ui.ctx().request_repaint();
            }
        });
    }

    fn chart(&mut self, ui: &mut Ui, history: &[Value], links: &[Value], empty: Option<&str>) {
        let colors = palette(ui);
        let animate = motion_time(ui, 1.0) > 0.0;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
            * 1_000.0;
        let window = HistoryWindow::new(now, animate, history.last().map(sample_time));
        let range = window.samples(history);
        let visible_samples = &history[range.clone()];
        let start = range.start.saturating_sub(1);
        let end = (range.end + 1).min(history.len());
        let (outer, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), 160.0),
            if visible_samples.is_empty() || links.is_empty() {
                Sense::hover()
            } else {
                Sense::click()
            },
        );
        if !ui.is_rect_visible(outer) {
            self.chart_sample = None;
            return;
        }

        let graph = outer;
        let x = |sample: &Value| window.x(graph, sample_time(sample));
        let connected = |a: &Value, b: &Value| {
            (1..=MAX_SAMPLE_GAP_MS).contains(&sample_time(b).saturating_sub(sample_time(a)))
        };
        let history = &history[start..end];
        let counts = links
            .iter()
            .map(|link| {
                let id = field(link, "id", "");
                history
                    .iter()
                    .map(|sample| sample["down"][id].as_f64())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut totals = vec![0.0; history.len()];
        for series in &counts {
            for (total, value) in totals.iter_mut().zip(series) {
                *total += value.unwrap_or_default().max(0.0);
            }
        }
        let peak = history
            .iter()
            .zip(&totals)
            .filter(|(sample, _)| window.contains(sample_time(sample)))
            .map(|(_, total)| *total)
            .chain(
                history
                    .windows(2)
                    .zip(totals.windows(2))
                    .filter(|(samples, _)| connected(&samples[0], &samples[1]))
                    .flat_map(|(samples, values)| {
                        [window.start, window.end]
                            .into_iter()
                            .filter_map(move |edge| {
                                let first = sample_time(&samples[0]) as f64;
                                let last = sample_time(&samples[1]) as f64;
                                (first < edge && edge < last).then(|| {
                                    let t = (edge - first) / (last - first);
                                    values[0] + (values[1] - values[0]) * t
                                })
                            })
                    }),
            )
            .fold(0.0, f64::max);
        let incoming_traffic = history
            .last()
            .zip(totals.last())
            .is_some_and(|(sample, total)| {
                *total > 0.0
                    && (0.0..=MAX_SAMPLE_GAP_MS as f64)
                        .contains(&(sample_time(sample) as f64 - window.end))
            });
        if animate && (peak > 0.0 || incoming_traffic) {
            ui.ctx().request_repaint();
        }
        let max = ui.ctx().animate_value_with_time(
            response.id.with("history-scale"),
            chart_scale(peak) as f32,
            motion_time(ui, 0.24),
        );
        let max = f64::from(max).max(peak * 1.005);
        let y = |value: f64| graph.bottom() - graph.height() * (value / max) as f32;
        let painter = ui.painter().with_clip_rect(outer);
        for fraction in [0.75, 0.5, 0.25, 0.005] {
            let y = y(max * fraction);
            painter.hline(graph.x_range(), y, Stroke::new(1.0_f32, colors.line));
        }

        let mut bottom = vec![0.0; history.len()];
        for (link, series) in links.iter().zip(counts) {
            let color = series_color(link);
            let fill = color.gamma_multiply(0.14);
            let mut mesh = egui::Mesh::default();
            let mut edge = Vec::with_capacity(history.len());
            let draw_edge = |edge: &mut Vec<Pos2>| {
                match edge.as_slice() {
                    [] => {}
                    [point] => {
                        painter.line_segment(
                            [*point - vec2(1.0, 0.0), *point + vec2(1.0, 0.0)],
                            Stroke::new(1.4_f32, color),
                        );
                    }
                    _ => {
                        painter.add(Shape::line(
                            std::mem::take(edge),
                            Stroke::new(1.4_f32, color),
                        ));
                    }
                };
                edge.clear();
            };
            for (i, value) in series.into_iter().enumerate() {
                let Some(value) = value else {
                    draw_edge(&mut edge);
                    continue;
                };
                if i > 0 && !connected(&history[i - 1], &history[i]) {
                    draw_edge(&mut edge);
                }
                let low = bottom[i];
                let high = low + value.max(0.0);
                bottom[i] = high;
                let top = pos2(x(&history[i]), y(high));
                let k = mesh.vertices.len() as u32;
                if !edge.is_empty() {
                    mesh.add_triangle(k - 2, k, k - 1);
                    mesh.add_triangle(k - 1, k, k + 1);
                }
                edge.push(top);
                mesh.colored_vertex(top, fill);
                mesh.colored_vertex(pos2(top.x, y(low)), fill);
            }
            draw_edge(&mut edge);
            if !mesh.indices.is_empty() {
                painter.add(Shape::mesh(mesh));
            }
        }

        // A missing sample is a gap in history, not a network dropping offline.
        for pair in history.windows(2) {
            let [before, after] = [&pair[0], &pair[1]];
            let timestamp = sample_time(after);
            if !window.contains(timestamp) || !connected(before, after)
                || before["online"] == after["online"]
            {
                continue;
            }
            let at = x(after);
            let mut marks = [false; 2];
            for link in links {
                let Some(up) = network_change(before, after, field(link, "id", "")) else { continue };
                marks[usize::from(up)] = true;
            }
            if marks.iter().any(|&marked| marked) {
                painter.vline(at, graph.y_range(), Stroke::new(1.0_f32, colors.muted.gamma_multiply(0.35)));
            }
            for (lane, up) in [true, false].into_iter().enumerate() {
                if !marks[usize::from(up)] { continue; }
                let center = pos2(at, graph.top() + 8.0 + lane as f32 * 10.0);
                let direction = if up { -1.0 } else { 1.0 };
                let color = if up { Color32::from_rgb(74, 222, 128) } else { Color32::from_rgb(251, 191, 36) };
                painter.add(Shape::convex_polygon(
                    vec![center + vec2(0.0, direction * 3.5), center + vec2(-3.5, -direction * 3.0),
                         center + vec2(3.5, -direction * 3.0)],
                    color, Stroke::NONE,
                ));
            }
        }

        if let Some(msg) = empty.filter(|_| peak == 0.0) {
            painter.text(
                graph.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(13.0),
                colors.muted,
            );
        }
        if visible_samples.is_empty() || links.is_empty() {
            self.chart_sample = None;
            return;
        }
        response.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Other,
                true,
                "Download history. Triangles mark network connections and disconnections. Inspect samples with the left and right arrow keys.",
            )
        });
        let mouse = response
            .hover_pos()
            .and_then(|pos| window.nearest(visible_samples, graph, pos));
        if response.clicked() {
            response.request_focus();
            self.chart_sample = mouse.map(|i| sample_time(&visible_samples[i]));
        }
        let mut selected = mouse;
        if response.has_focus() {
            if mouse.is_some() && ui.input(|input| input.pointer.delta().length_sq() > 0.0) {
                self.chart_sample = mouse.map(|i| sample_time(&visible_samples[i]));
            }
            let last = visible_samples.len() - 1;
            let mut i = self
                .chart_sample
                .map(|t| visible_samples.partition_point(|sample| sample_time(sample) < t))
                .unwrap_or(last)
                .min(last);
            ui.input(|input| {
                if input.key_pressed(egui::Key::ArrowLeft) {
                    i = i.saturating_sub(1);
                }
                if input.key_pressed(egui::Key::ArrowRight) {
                    i = (i + 1).min(last);
                }
                if input.key_pressed(egui::Key::Home) {
                    i = 0;
                }
                if input.key_pressed(egui::Key::End) {
                    i = last;
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                response.surrender_focus();
                self.chart_sample = None;
                selected = None;
            } else {
                self.chart_sample = Some(sample_time(&visible_samples[i]));
                selected = Some(i);
                painter.rect_stroke(
                    outer.shrink(1.0),
                    6,
                    Stroke::new(1.0_f32, colors.muted),
                    StrokeKind::Inside,
                );
            }
        } else {
            self.chart_sample = None;
        }
        if let Some(i) = selected {
            let sample = &visible_samples[i];
            let sample_x = x(sample);
            painter.vline(
                sample_x,
                graph.y_range(),
                Stroke::new(1.0_f32, colors.muted),
            );
            let before = (range.start + i - start)
                .checked_sub(1)
                .and_then(|index| history.get(index))
                .filter(|previous| connected(previous, sample));
            chart_tooltip(&painter, outer, sample_x, sample, before, links, colors);
        }
    }
}

fn content_column(rect: Rect, appearance: DesktopTheme) -> Rect {
    let width = rect.width().min(if appearance == DesktopTheme::Classic {
        1100.0
    } else {
        CONTENT_MAX
    });
    Rect::from_center_size(rect.center(), vec2(width, rect.height()))
}

fn network_locations(ui: &mut Ui, state: &Value, links: &[Value], out: &mut Vec<Action>) {
    let colors = palette(ui);
    let active = links.iter().any(|link| yes(&link["usable"]));
    let checking = yes(&state["routeLocationsChecking"]);
    let locations = &state["routeLocations"];

    let list_width = ui.available_width().min(204.0);
    ui.set_min_width(ui.available_width());
    egui::Sides::new().wrap().show(
        ui,
        |ui| ui.label(tight_semibold("Network locations", 14.0)),
        |ui| {
            if ui
                .add_enabled(
                    active && !checking,
                    action_button(if checking { "Checking…" } else { "Check locations" }, false),
                )
                .on_hover_text("Send one small Cloudflare request through each connected network to estimate its internet exit country.")
                .on_disabled_hover_text(if checking {
                    "Waiting for location checks to finish."
                } else {
                    "Connect a network before checking its exit location."
                })
                .clicked()
            {
                out.push(Action("check_route_locations", json!({})));
            }
        },
    );
    if !active {
        ui.add_space(10.0);
        ui.label(text("No connected networks.", 12.0, colors.muted));
        return;
    }

    ui.add_space(8.0);
    ui.allocate_ui_with_layout(
        vec2(list_width, 0.0),
        Layout::top_down(Align::Min),
        |ui| {
            for link in links.iter().filter(|link| yes(&link["usable"])) {
                let name = field(link, "name", "Network");
                let country = globe::route_location(link, locations);
                ui.horizontal(|ui| {
                    let (swatch, _) = ui.allocate_exact_size(vec2(8.0, 15.0), Sense::hover());
                    ui.painter().circle_filled(swatch.center(), 3.0, series_color(link));
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(medium(name, 13.0)).truncate())
                            .on_hover_text(name);
                        ui.add(egui::Label::new(text(
                            country.unwrap_or("Location unknown"),
                            12.0,
                            colors.muted,
                        )).truncate())
                        .on_hover_text(match country {
                            Some(country) => format!("{country}. Approximate exit country reported by Cloudflare."),
                            None => "Check locations to see whether Cloudflare can identify this network’s exit country.".into(),
                        });
                    });
                });
                ui.add_space(7.0);
            }
        },
    );
}

pub(crate) fn recent_activity(ui: &mut Ui, events: &Value) {
    let colors = palette(ui);
    let mut latest: Vec<_> = items(events).iter().collect();
    latest.sort_unstable_by_key(|event| std::cmp::Reverse(event["id"].as_u64()));
    ui.set_min_width(ui.available_width());
    ui.label(tight_semibold("Recent activity", 14.0));
    ui.add_space(12.0);
    if latest.is_empty() {
        ui.label(text("Nothing yet.", 12.0, colors.faint));
    }
    for (index, event) in latest.into_iter().take(7).enumerate() {
        if index > 0 {
            ui.separator();
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (mark, _) = ui.allocate_exact_size(vec2(7.0, 18.0), Sense::hover());
            let color = match event["kind"].as_str() {
                Some("up") => OK,
                Some("down" | "error") => BAD,
                _ => colors.muted,
            };
            ui.painter().circle_filled(mark.center(), 3.0, color);
            let time = event["at"].as_u64().map(|milliseconds| {
                let minutes = milliseconds / 60_000;
                format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60)
            });
            egui::Sides::new().wrap().show(
                ui,
                |ui| ui.label(text(field(event, "msg", ""), 12.0, colors.muted)),
                |ui| {
                    if let Some(time) = time {
                        ui.label(numeric(time, 12.0, false).color(colors.faint))
                            .on_hover_text("Event time in UTC.");
                    }
                },
            );
        });
        ui.add_space(7.0);
    }
}

fn overview_action(ui: &mut Ui, page: Page, label: &str, tip: &str, primary: bool) -> bool {
    let colors = palette(ui);
    let ink = if primary { colors.bg } else { colors.muted };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), medium_font(13.0), ink);
    let (rect, response) =
        ui.allocate_exact_size(vec2(galley.size().x + 48.0, 32.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    if primary || response.hovered() {
        ui.painter()
            .rect_filled(rect, 8, if primary { FG } else { colors.raised });
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            8,
            Stroke::new(1.0_f32, colors.muted),
            StrokeKind::Inside,
        );
    }
    paint_icon(
        ui.painter(),
        page,
        rect.left_center() + vec2(19.0, 0.0),
        ink,
    );
    let height = galley.size().y;
    ui.painter()
        .galley(rect.left_center() + vec2(36.0, -height / 2.0), galley, ink);
    response.on_hover_text(tip).clicked()
}

fn theme(ctx: &egui::Context, appearance: DesktopTheme) {
    ctx.set_theme(egui::Theme::Dark);
    let old = appearance == DesktopTheme::Classic;
    let colors = Palette::for_theme(appearance);
    let (regular, medium, strong): (&[u8], &[u8], &[u8]) = if old {
        (
            include_bytes!("../assets/Geist-Regular.ttf"),
            include_bytes!("../assets/Geist-Medium.ttf"),
            include_bytes!("../assets/Geist-Semibold.ttf"),
        )
    } else {
        (
            include_bytes!("../assets/Nunito-Regular.ttf"),
            include_bytes!("../assets/Nunito-Medium.ttf"),
            include_bytes!("../assets/Nunito-Bold.ttf"),
        )
    };
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        ("Desktop Regular", regular),
        ("Desktop Medium", medium),
        ("Desktop Strong", strong),
        (
            "Geist Mono",
            include_bytes!("../assets/GeistMono-Regular.ttf").as_slice(),
        ),
        (
            "Geist Mono Medium",
            include_bytes!("../assets/GeistMono-Medium.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.to_owned(), egui::FontData::from_static(bytes).into());
    }
    let proportional = fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default();
    proportional.insert(0, "Desktop Regular".to_owned());
    let regular = proportional.clone();
    for name in ["Desktop Medium", "Desktop Strong"] {
        let mut fallbacks = regular.clone();
        fallbacks.insert(0, name.to_owned());
        fonts
            .families
            .insert(egui::FontFamily::Name(name.into()), fallbacks);
    }
    let monospace = fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default();
    monospace.insert(0, "Geist Mono".to_owned());
    let mut mono_medium = monospace.clone();
    mono_medium.insert(0, "Geist Mono Medium".to_owned());
    fonts.families.insert(
        egui::FontFamily::Name("Geist Mono Medium".into()),
        mono_medium,
    );
    #[cfg(windows)]
    cjk_fonts::attach(ctx, &mut fonts);
    ctx.set_fonts(fonts);
    let mut style = egui::Style {
        visuals: egui::Visuals::dark(),
        ..Default::default()
    };
    style.visuals.panel_fill = colors.bg;
    style.visuals.window_fill = colors.surface;
    style.visuals.extreme_bg_color = colors.bg;
    style.visuals.faint_bg_color = colors.surface;
    style.visuals.text_edit_bg_color = Some(colors.raised);
    style.visuals.override_text_color = Some(colors.fg);
    style.visuals.weak_text_color = Some(colors.muted);
    style.visuals.text_alpha_from_coverage = egui::epaint::AlphaFromCoverage::Gamma(0.78);
    style.visuals.selection.bg_fill = if old {
        Color32::from_rgb(44, 44, 49)
    } else {
        Color32::from_gray(43)
    };
    style.visuals.selection.stroke = Stroke::new(1.0_f32, FG);
    style.visuals.window_corner_radius = CornerRadius::same(if old { 12 } else { 6 });
    style.visuals.window_stroke = Stroke::new(1.0_f32, colors.line);
    for widget in [
        &mut style.visuals.widgets.noninteractive,
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        widget.bg_fill = colors.raised;
        widget.weak_bg_fill = colors.raised;
        widget.bg_stroke = Stroke::new(1.0_f32, colors.line);
        widget.fg_stroke = Stroke::new(1.0_f32, FG);
        widget.corner_radius = CornerRadius::same(6);
        widget.expansion = 0.0;
    }
    style.visuals.widgets.hovered.weak_bg_fill = if old {
        Color32::from_rgb(41, 41, 45)
    } else {
        Color32::from_gray(36)
    };
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, colors.muted);
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(12.0, 5.0);
    style.spacing.interact_size.y = 26.0;
    style.spacing.scroll = egui::style::ScrollStyle::solid();
    style.animation_time = 0.0;
    style.text_styles.insert(
        egui::TextStyle::Heading,
        strong_font(if old { 20.0 } else { 23.0 }),
    );
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(12.0));
    ctx.set_style(style);
}

fn chart_legend(ui: &mut Ui, links: &[Value]) {
    let colors = palette(ui);
    let width = ui.available_width();
    let mut row = ui.allocate_exact_size(vec2(width, 12.0), Sense::hover()).0;
    let mut x = row.left();
    for link in links {
        let name = field(link, "name", "Network");
        let mut job = egui::text::LayoutJob::simple(
            name.to_owned(),
            FontId::proportional(12.0),
            colors.muted,
            (width - 14.0).max(1.0),
        );
        job.wrap.max_rows = 1;
        let label = ui.painter().layout_job(job);
        let size = 14.0 + label.size().x;
        if x != row.left() && x + size > row.right() {
            ui.add_space(7.0);
            row = ui.allocate_exact_size(vec2(width, 12.0), Sense::hover()).0;
            x = row.left();
        }
        let y = row.center().y;
        let painter = ui.painter().with_clip_rect(row.expand2(vec2(0.0, 3.0)));
        painter.rect_filled(
            Rect::from_center_size(pos2(x + 4.0, y), vec2(8.0, 8.0)),
            3,
            series_color(link),
        );
        let top = y - label.size().y / 2.0;
        painter.galley(pos2(x + 14.0, top), label, colors.muted);
        ui.interact(
            Rect::from_min_size(pos2(x, row.top()), vec2(size.min(width), row.height())),
            ui.id().with(("legend", field(link, "id", name))),
            Sense::hover(),
        )
        .on_hover_text(name);
        x += size + 16.0;
    }
}

pub(crate) fn panel(ui: &Ui) -> Frame {
    let colors = palette(ui);
    Frame::new()
        .fill(colors.surface)
        .stroke(Stroke::new(1.0_f32, colors.line))
        .corner_radius(if classic(ui) { 16 } else { 6 })
        .inner_margin(Margin::same(19))
}

fn strong_font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("Desktop Strong".into()))
}

pub(crate) fn medium_font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("Desktop Medium".into()))
}

pub(crate) fn combo_chevron(ui: &Ui, rect: Rect, visual: &egui::style::WidgetVisuals, _: bool) {
    let center = rect.center();
    ui.painter().add(Shape::line(
        vec![
            center + vec2(-3.5, -1.5),
            center + vec2(0.0, 2.0),
            center + vec2(3.5, -1.5),
        ],
        Stroke::new(1.35_f32, visual.fg_stroke.color),
    ));
}

pub(crate) fn numeric_font(size: f32, medium: bool) -> FontId {
    if medium {
        FontId::new(size, egui::FontFamily::Name("Geist Mono Medium".into()))
    } else {
        FontId::monospace(size)
    }
}

pub(crate) fn medium(value: impl Into<String>, size: f32) -> RichText {
    RichText::new(value).font(medium_font(size))
}

pub(crate) fn numeric(value: impl Into<String>, size: f32, medium: bool) -> RichText {
    RichText::new(value)
        .font(numeric_font(size, medium))
        .extra_letter_spacing(-0.02 * size)
}

pub(crate) fn semibold(value: impl Into<String>, size: f32) -> RichText {
    RichText::new(value).font(strong_font(size)).color(FG)
}

pub(crate) fn tight_semibold(value: impl Into<String>, size: f32) -> RichText {
    semibold(value, size).extra_letter_spacing(-0.025 * size)
}

pub(crate) fn headline(value: impl Into<String>) -> RichText {
    tight_semibold(value, 23.0)
}

fn tracked_run(value: &str, font: FontId, color: Color32, spacing: f32) -> egui::text::LayoutJob {
    let mut run = egui::text::LayoutJob::default();
    run.append(
        value,
        0.0,
        egui::TextFormat {
            font_id: font,
            color,
            extra_letter_spacing: spacing,
            ..Default::default()
        },
    );
    run
}

fn paint_run(
    painter: &Painter,
    anchor: Pos2,
    align: Align2,
    run: egui::text::LayoutJob,
    color: Color32,
) -> Rect {
    let galley = painter.layout_job(run);
    let rect = align.anchor_size(anchor, galley.size());
    painter.galley(rect.min, galley, color);
    rect
}

pub(crate) fn page_header(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    action: Option<(&str, &str)>,
) -> bool {
    let colors = palette(ui);
    let old = classic(ui);
    let title_size = if old { 20.0 } else { 23.0 };
    let width = ui.available_width();
    let reservation = if action.is_some() { 166.0 } else { 0.0 };
    let copy_width = (width - reservation).clamp(1.0, 672.0);
    let description = if subtitle.is_empty() {
        None
    } else {
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = copy_width;
        job.append(
            subtitle,
            0.0,
            egui::TextFormat {
                font_id: FontId::proportional(if old { 14.0 } else { 15.0 }),
                color: colors.muted,
                line_height: Some(23.0),
                ..Default::default()
            },
        );
        Some(ui.painter().layout_job(job))
    };
    let height = (31.0
        + description
            .as_ref()
            .map_or(0.0, |galley| 4.0 + galley.size().y))
    .max(if action.is_some() { 36.0 } else { 0.0 });
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    paint_run(
        ui.painter(),
        rect.min + vec2(0.0, 14.0),
        Align2::LEFT_CENTER,
        tracked_run(title, strong_font(title_size), FG, -0.025 * title_size),
        FG,
    );
    if let Some(galley) = description {
        ui.painter()
            .galley(rect.min + vec2(0.0, 34.6), galley, colors.muted);
    }
    let clicked = action.is_some_and(|(label, tip)| {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(title)
                .max_rect(Rect::from_min_max(
                    pos2(rect.right() - 140.0, rect.bottom() - 36.0),
                    rect.max,
                ))
                .layout(Layout::right_to_left(Align::Center)),
        );
        child
            .add(button_with_size(label, true, 14.0, 36.0).min_size(vec2(140.0, 36.0)))
            .on_hover_text(tip)
            .clicked()
    });
    if old {
        ui.add_space((24.0 - ui.spacing().item_spacing.y).max(0.0));
    } else {
        ui.add_space(18.0);
        let (divider, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
        ui.painter().hline(
            divider.x_range(),
            divider.center().y,
            Stroke::new(1.0_f32, colors.line),
        );
        ui.add_space(22.0);
    }
    clicked
}

pub(crate) fn action_button(value: &str, primary: bool) -> egui::Button<'_> {
    button_with_size(value, primary, 13.0, 32.0)
}

fn button_with_size(value: &str, primary: bool, size: f32, height: f32) -> egui::Button<'_> {
    let button =
        egui::Button::new(medium(value, size).color(if primary { Color32::BLACK } else { FG }))
            .corner_radius(8)
            .min_size(vec2(0.0, height));
    if primary {
        button.fill(FG).stroke(Stroke::NONE)
    } else {
        button
    }
}

pub(crate) fn toggle(ui: &mut Ui, enabled: bool, on: bool, label: &str, tip: &str) -> bool {
    let colors = palette(ui);
    let (rect, response) = ui.allocate_exact_size(
        vec2(36.0, 20.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, on, label));
    let transition = ui.ctx().animate_bool_with_time_and_easing(
        response.id.with("position"),
        on,
        motion_time(ui, 0.2),
        |t| 1.0 - (1.0 - t).powi(5),
    );
    let track = Color32::from_gray(egui::lerp(39.0..=250.0, transition).round() as u8);
    let thumb = Color32::from_gray(egui::lerp(250.0..=9.0, transition).round() as u8);
    let opacity = if enabled { 1.0 } else { 0.45 };
    ui.painter()
        .rect_filled(rect, 10, track.gamma_multiply(opacity));
    ui.painter().circle_filled(
        pos2(rect.left() + 10.0 + 16.0 * transition, rect.center().y),
        8.0,
        thumb.gamma_multiply(opacity),
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            11,
            Stroke::new(1.0_f32, colors.faint),
            StrokeKind::Outside,
        );
    }
    response.on_hover_text(tip).clicked() && enabled
}

pub(crate) fn motion_time(ui: &Ui, duration: f32) -> f32 {
    if ui
        .ctx()
        .data(|data| data.get_temp::<bool>(egui::Id::new(MOTION_PREFERENCE)))
        .unwrap_or(true)
    {
        0.0
    } else {
        duration
    }
}

fn classic_status(ui: &mut Ui, up: usize, offline: bool, color: Color32, whole_pc: bool) {
    let colors = palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        ui.add_space(9.0);
        let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
        ui.painter().circle_filled(dot.center(), 3.0, color);
        let caption = if offline {
            "Engine not responding".to_owned()
        } else {
            match up {
                0 => "No network up".to_owned(),
                1 => "1 network up".to_owned(),
                _ => format!("{up} networks up"),
            }
        };
        ui.add(egui::Label::new(text(caption, 12.0, colors.muted)).truncate())
            .on_hover_text(format!("{up} networks can carry traffic right now."));
    });
    if whole_pc {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::hover());
        let rect = rect.shrink2(vec2(4.0, 0.0));
        ui.painter().rect_filled(rect, 8, OK.gamma_multiply(0.1));
        paint_icon(
            ui.painter(),
            Page::WholePc,
            rect.left_center() + vec2(17.0, 0.0),
            OK,
        );
        ui.painter().text(
            rect.left_center() + vec2(30.0, 0.0),
            Align2::LEFT_CENTER,
            "Whole PC routed",
            FontId::proportional(12.0),
            OK,
        );
        response.on_hover_text("Traffic outside program rules uses the Whole PC route.");
    }
}

fn paint_turtle(ui: &Ui, center: Pos2, ink: Color32) {
    let turtle = Stroke::new(1.4_f32, ink);
    ui.painter().add(Shape::line(
        [
            (-9.0, 3.0),
            (-7.0, -1.0),
            (-4.0, -4.0),
            (0.0, -5.0),
            (4.0, -3.0),
            (6.0, 0.0),
            (9.0, 0.0),
            (9.0, 3.0),
            (-9.0, 3.0),
        ]
        .map(|(x, y)| center + vec2(x, y))
        .to_vec(),
        turtle,
    ));
    for x in [-5.0, 4.0] {
        ui.painter()
            .line_segment([center + vec2(x, 3.0), center + vec2(x - 1.0, 6.0)], turtle);
    }
}

fn slow_mode(ui: &mut Ui, state: &Value, actions: &mut Vec<Action>) {
    let colors = palette(ui);
    let old = classic(ui);
    let settings = &state["settings"];
    let on = yes(&settings["slowMode"]);
    let protect = yes(&settings["protectRealtime"]);
    let limit = settings["slowLimit"].as_u64().unwrap_or_default();
    let (value, unit) = formatted_rate(limit as f64, 1_000.0);
    let cap = format!("≤ {value} {unit}");
    let status = if on {
        format!("Downloads and torrents {cap} ({limit} bytes per second).")
    } else {
        "Download speed limit off.".into()
    };
    let protection = if protect {
        " Call and game protection on."
    } else {
        ""
    };
    let toggle_label = format!("Limit downloads and torrents to {limit} bytes per second");
    let toggle_tip = "Switch the combined download and torrent speed limit on or off.";
    let response = if old {
        Frame::new()
            .stroke(Stroke::new(1.0_f32, colors.line))
            .corner_radius(8)
            .inner_margin(Margin::symmetric(8, 6))
            .outer_margin(Margin::symmetric(4, 3))
            .fill(if on { colors.raised } else { colors.rail })
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.horizontal(|ui| {
                    let (glyph, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                    paint_turtle(ui, glyph.center(), if on { FG } else { colors.faint });
                    let width = (ui.available_width() - 42.0).max(0.0);
                    let (label, response) =
                        ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
                    let ink = ui.painter().with_clip_rect(label);
                    ink.text(
                        label.left_top(),
                        Align2::LEFT_TOP,
                        "Slow mode",
                        FontId::proportional(13.0),
                        FG,
                    );
                    let summary = if on {
                        cap.as_str()
                    } else if protect {
                        "Calls protected"
                    } else {
                        "Off"
                    };
                    let font = if on {
                        numeric_font(11.0, false)
                    } else {
                        FontId::proportional(11.0)
                    };
                    ink.text(
                        label.left_bottom(),
                        Align2::LEFT_BOTTOM,
                        summary,
                        font,
                        colors.muted,
                    );
                    if response.has_focus() {
                        ui.painter().rect_stroke(
                            label,
                            4,
                            Stroke::new(1.0_f32, colors.muted),
                            StrokeKind::Inside,
                        );
                    }
                    if toggle(ui, true, on, &toggle_label, toggle_tip) {
                        actions.push(Action("set_slow_mode", json!({"on": !on})));
                    }
                    response
                })
                .inner
            })
            .inner
    } else {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::splat(RAIL_BUTTON_SIZE), Sense::click());
        let selected =
            on || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
        paint_rail_button(
            ui,
            rect,
            &response,
            selected,
            if response.hovered() { 1.0 } else { 0.0 },
        );
        paint_turtle(
            ui,
            rect.center(),
            if selected { colors.bg } else { colors.muted },
        );
        if on || protect {
            rail_indicator(ui, rect, OK, selected);
        }
        response
    };
    response.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            true,
            format!("Slow mode settings. {status}{protection}"),
        )
    });
    egui::Popup::from_toggle_button_response(&response)
        .align(egui::RectAlign::RIGHT_END)
        .gap(12.0)
        .show(|ui| {
            ui.set_min_width(248.0);
            ui.horizontal(|ui| {
                ui.label(semibold("Slow mode", 15.0));
                if !old && toggle(ui, true, on, &toggle_label, toggle_tip) {
                    actions.push(Action("set_slow_mode", json!({"on": !on})));
                }
            });
            ui.label(text(
                format!("Downloads and torrents {cap}"),
                13.0,
                colors.muted,
            ))
            .on_hover_text(format!("Combined limit of {limit} bytes per second."));
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                for (label, rate) in [
                    ("250K", 250_000u64),
                    ("500K", 500_000),
                    ("1M", 1_000_000),
                    ("2M", 2_000_000),
                    ("5M", 5_000_000),
                ] {
                    if ui
                        .selectable_label(limit == rate, label)
                        .on_hover_text(format!(
                            "Limit downloads and torrents to {} KB/s.",
                            rate / 1_000
                        ))
                        .clicked()
                    {
                        actions.push(Action("set_slow_mode", json!({"limit": rate})));
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Protect calls and games");
                if toggle(
                    ui,
                    true,
                    protect,
                    "Protect calls and games",
                    "Move downloads to other networks during calls and games.",
                ) {
                    actions.push(Action("set_protect_realtime", json!({"on": !protect})));
                }
            });
        });
    response.on_hover_text(format!(
        "Slow mode\n{status}{protection} Choose the speed limit and call protection."
    ));
}

fn text(value: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(value).size(size).color(color)
}

fn field<'a>(object: &'a Value, key: &str, fallback: &'a str) -> &'a str {
    object[key].as_str().unwrap_or(fallback)
}

fn yes(value: &Value) -> bool {
    value.as_bool().unwrap_or_default()
}
fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn number(object: &Value, key: &str) -> f64 {
    object[key].as_f64().unwrap_or_default().max(0.0)
}
fn sum(links: &[Value], key: &str) -> f64 {
    links.iter().map(|l| number(l, key)).sum()
}

const RATE_BASE: f64 = 1_024.0;
const RATE_UNITS: [&str; 7] = ["B/s", "KB/s", "MB/s", "GB/s", "TB/s", "PB/s", "EB/s"];
const RATE_TRANSITION_SECS: f64 = 0.55;

fn rate(value: f64) -> (String, &'static str) {
    formatted_rate(value, RATE_BASE)
}

fn formatted_rate(value: f64, base: f64) -> (String, &'static str) {
    format_rate_in_unit(value, base, rate_unit(value, base))
}

fn rate_unit(mut value: f64, base: f64) -> usize {
    let mut unit = 0;
    while value >= base && unit < RATE_UNITS.len() - 1 {
        value /= base;
        unit += 1;
    }
    unit
}

fn format_rate_in_unit(value: f64, base: f64, unit: usize) -> (String, &'static str) {
    let value = value / base.powi(unit as i32);
    let value = if unit >= 2 && value < 100.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    };
    (value, RATE_UNITS[unit])
}

#[derive(Clone, Copy)]
struct RateAnimation {
    from: f64,
    target: f64,
    started_at: f64,
    frame: u64,
    unit: usize,
}

impl RateAnimation {
    fn new(value: f64, now: f64, frame: u64) -> Self {
        Self {
            from: value,
            target: value,
            started_at: now,
            frame,
            unit: rate_unit(value, RATE_BASE),
        }
    }

    fn update(&mut self, measured: f64, now: f64, frame: u64) -> (f64, bool) {
        let progress = ((now - self.started_at) / RATE_TRANSITION_SECS).clamp(0.0, 1.0);
        let value = if progress == 1.0 {
            self.target
        } else {
            let eased = progress * progress * (3.0 - 2.0 * progress);
            self.from + (self.target - self.from) * eased
        };
        if measured != self.target {
            self.from = value;
            self.target = measured;
            self.started_at = now;
        }
        self.frame = frame;

        // Keep the unit steady near each prefix boundary as measurements fluctuate.
        const UNIT_MARGIN: f64 = 1.05;
        let preferred = rate_unit(value, RATE_BASE);
        if preferred > self.unit && value < RATE_BASE.powi(preferred as i32) * UNIT_MARGIN {
            self.unit = preferred - 1;
        } else if preferred >= self.unit || value < RATE_BASE.powi(self.unit as i32) / UNIT_MARGIN {
            self.unit = preferred;
        }
        let moving = self.from != self.target && now - self.started_at < RATE_TRANSITION_SECS;
        (value, moving)
    }
}

fn live_rate(ui: &Ui, id: egui::Id, rect: Rect, measured: f64) -> (String, &'static str) {
    let ctx = ui.ctx();
    if !ui.is_rect_visible(rect) || motion_time(ui, 1.0) == 0.0 {
        ctx.data_mut(|data| data.remove::<RateAnimation>(id));
        return rate(measured);
    }
    let now = ui.input(|input| input.time);
    let frame = ctx.cumulative_frame_nr();
    let (value, unit, moving) = ctx.data_mut(|data| {
        let animation =
            data.get_temp_mut_or_insert_with(id, || RateAnimation::new(measured, now, frame));
        // Snap to the latest measurement when returning to the Overview.
        if frame.saturating_sub(animation.frame) > 1 {
            *animation = RateAnimation::new(measured, now, frame);
        }
        let (value, moving) = animation.update(measured, now, frame);
        (value, animation.unit, moving)
    });
    if moving {
        ctx.request_repaint();
    }
    format_rate_in_unit(value, RATE_BASE, unit)
}

fn sample_time(sample: &Value) -> i64 {
    sample["t"].as_i64().unwrap_or_default()
}

struct HistoryWindow {
    start: f64,
    end: f64,
}

impl HistoryWindow {
    fn new(now_ms: f64, animate: bool, latest: Option<i64>) -> Self {
        // Give the renderer time to receive the next measured sample. Clipping the
        // segment between measurements lets it enter the graph without extrapolating.
        let end = if animate {
            now_ms - HISTORY_BUFFER_MS
        } else {
            latest
                .map(|timestamp| timestamp as f64)
                .filter(|timestamp| (0.0..=2_000.0).contains(&(now_ms - timestamp)))
                .unwrap_or_else(|| (now_ms / 1_000.0).floor() * 1_000.0)
        };
        Self {
            start: end - HISTORY_MS,
            end,
        }
    }

    fn contains(&self, timestamp: i64) -> bool {
        (self.start..=self.end).contains(&(timestamp as f64))
    }

    fn samples(&self, history: &[Value]) -> std::ops::Range<usize> {
        let start = history.partition_point(|sample| (sample_time(sample) as f64) < self.start);
        let end = history.partition_point(|sample| (sample_time(sample) as f64) <= self.end);
        start..end
    }

    fn x(&self, graph: Rect, timestamp: i64) -> f32 {
        graph.left() + graph.width() * ((timestamp as f64 - self.start) / HISTORY_MS) as f32
    }

    fn nearest(&self, history: &[Value], graph: Rect, pos: Pos2) -> Option<usize> {
        if !graph.contains(pos) || graph.width() <= 0.0 {
            return None;
        }
        let hovered = self.start + f64::from((pos.x - graph.left()) / graph.width()) * HISTORY_MS;
        let next = history.partition_point(|s| (sample_time(s) as f64) < hovered);
        [next.checked_sub(1), Some(next)]
            .into_iter()
            .flatten()
            .filter_map(|i| {
                history
                    .get(i)
                    .map(|s| (i, (sample_time(s) as f64 - hovered).abs()))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, distance)| *distance <= MAX_SAMPLE_GAP_MS as f64 / 2.0)
            .map(|(i, _)| i)
    }
}

fn chart_scale(peak: f64) -> f64 {
    (peak * 1.15).max(64.0 * 1024.0)
}

pub(crate) fn series_color(link: &Value) -> Color32 {
    Color32::from_hex(field(link, "color", "#a1a1aa")).unwrap_or(Color32::from_gray(161))
}

fn network_change(before: &Value, after: &Value, id: &str) -> Option<bool> {
    let was_online = before["online"].as_array()?.iter().any(|link| link.as_str() == Some(id));
    let now_online = after["online"].as_array()?.iter().any(|link| link.as_str() == Some(id));
    (was_online != now_online).then_some(now_online)
}

fn chart_tooltip(
    painter: &Painter,
    outer: Rect,
    sample_x: f32,
    sample: &Value,
    before: Option<&Value>,
    links: &[Value],
    colors: Palette,
) {
    const ROW: f32 = 18.0;
    let width = 216.0_f32.min(outer.width() * 0.65);
    let count = links.len().min(7);
    let overflow = usize::from(links.len() > count);
    let height = (count + overflow) as f32 * ROW + 12.0;
    let x = if sample_x + width + 10.0 < outer.right() {
        sample_x + 10.0
    } else {
        sample_x - width - 10.0
    };
    let frame = Rect::from_min_size(
        pos2(x.max(outer.left()), outer.top() + 5.0),
        vec2(width, height),
    );
    painter.rect(
        frame,
        8,
        colors.raised,
        Stroke::new(1.0_f32, colors.line),
        StrokeKind::Inside,
    );
    for (i, link) in links.iter().take(count).enumerate() {
        let y = frame.top() + ROW / 2.0 + 6.0 + i as f32 * ROW;
        painter.rect_filled(
            Rect::from_center_size(pos2(frame.left() + 11.0, y), Vec2::splat(6.0)),
            1,
            series_color(link),
        );
        let clip = Rect::from_min_max(
            pos2(frame.left() + 22.0, y - 9.0),
            pos2(frame.right() - 76.0, y + 9.0),
        );
        let mut job = egui::text::LayoutJob::simple(
            field(link, "name", "Network").to_owned(),
            FontId::proportional(12.0),
            FG,
            clip.width(),
        );
        job.wrap.max_rows = 1;
        let galley = painter.layout_job(job);
        painter.with_clip_rect(clip).galley(
            clip.left_top() + vec2(0.0, (ROW - galley.size().y) / 2.0),
            galley,
            FG,
        );
        let id = field(link, "id", "");
        let status = match before.and_then(|previous| network_change(previous, sample, id)) {
            Some(true) => "Connected".to_owned(),
            Some(false) => "Disconnected".to_owned(),
            None => {
                let (value, units) = rate(number(&sample["down"], id));
                format!("{value} {units}")
            }
        };
        painter.text(
            pos2(frame.right() - 9.0, y),
            Align2::RIGHT_CENTER,
            status,
            FontId::proportional(11.0),
            colors.muted,
        );
    }
    if overflow > 0 {
        painter.text(
            pos2(frame.left() + 9.0, frame.bottom() - 14.0),
            Align2::LEFT_CENTER,
            format!("{} more networks", links.len() - count),
            FontId::proportional(12.0),
            colors.muted,
        );
    }
}

struct NavStatus {
    caption: String,
    badge: String,
    color: Color32,
}

fn nav_button(
    ui: &mut Ui,
    page: Page,
    label: &str,
    tip: &str,
    status: Option<&NavStatus>,
    current: bool,
    reduced: bool,
) -> bool {
    let colors = palette(ui);
    let old = classic(ui);
    let size = if old {
        vec2(ui.available_width(), 36.0)
    } else {
        Vec2::splat(RAIL_BUTTON_SIZE)
    };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let accessible_label = status
        .map(|status| format!("{label}. {}.", status.caption))
        .unwrap_or_else(|| label.to_owned());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            true,
            current,
            &accessible_label,
        )
    });
    let hovered = ui.ctx().animate_bool_with_time(
        response.id,
        response.hovered() && !current,
        if reduced { 0.0 } else { 0.15 },
    );
    paint_rail_button(ui, rect, &response, current, hovered);
    let ink = if current && !old {
        colors.bg
    } else if current || response.hovered() {
        FG
    } else {
        colors.muted
    };
    let center = if old {
        rect.left_center() + vec2(18.0, 0.0)
    } else {
        rect.center()
    };
    paint_icon(ui.painter(), page, center, ink);
    if old {
        ui.painter().text(
            rect.left_center() + vec2(36.0, 0.0),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.5),
            ink,
        );
        if let Some(status) = status.filter(|status| !status.badge.is_empty()) {
            paint_run(
                ui.painter(),
                rect.right_center() - vec2(10.0, 0.0),
                Align2::RIGHT_CENTER,
                tracked_run(
                    &status.badge,
                    numeric_font(11.0, false),
                    colors.muted,
                    -0.22,
                ),
                colors.muted,
            );
        }
    } else if let Some(status) = status {
        rail_indicator(ui, rect, status.color, current);
    }
    response
        .on_hover_text(format!("{accessible_label}\n{tip}"))
        .clicked()
}

fn paint_rail_button(ui: &Ui, rect: Rect, response: &egui::Response, selected: bool, hovered: f32) {
    let colors = palette(ui);
    let old = classic(ui);
    let background = if selected {
        if old {
            Color32::from_rgb(29, 29, 31)
        } else {
            FG
        }
    } else {
        colors.raised.gamma_multiply(hovered)
    };
    ui.painter().rect_filled(rect, 7, background);
    if response.has_focus() {
        let focus = if old {
            colors.muted
        } else if selected {
            colors.bg
        } else {
            FG
        };
        ui.painter().rect_stroke(
            rect.shrink(2.0),
            6,
            Stroke::new(1.0_f32, focus),
            StrokeKind::Inside,
        );
    }
}

fn rail_indicator(ui: &Ui, rect: Rect, color: Color32, selected: bool) {
    let position = rect.right_top() + vec2(-9.0, 9.0);
    ui.painter()
        .circle_filled(position, 4.0, if selected { FG } else { palette(ui).rail });
    ui.painter().circle_filled(position, 2.8, color);
}

fn paint_logo(p: &Painter, rect: Rect) {
    // The two paths from app/brand/logo-mark.svg, divided into convex pieces for egui.
    let point =
        |x: f32, y: f32| rect.center() + vec2(x - 627.0, y - 627.0) * (rect.width() * 1.1 / 722.0);
    let sections: &[&[(f32, f32)]] = &[
        &[
            (303., 454.),
            (384., 372.),
            (785., 372.),
            (785., 471.),
            (303., 471.),
        ],
        &[(686., 470.), (785., 470.), (785., 513.), (686., 513.)],
        &[(303., 470.), (410., 470.), (410., 772.), (303., 772.)],
        &[
            (462., 612.),
            (539., 534.),
            (887., 534.),
            (951., 598.),
            (951., 635.),
            (462., 635.),
        ],
        &[(462., 634.), (567., 634.), (567., 882.), (462., 882.)],
        &[(842., 634.), (951., 634.), (951., 882.), (842., 882.)],
    ];
    for section in sections {
        p.add(Shape::convex_polygon(
            section.iter().map(|&(x, y)| point(x, y)).collect(),
            FG,
            Stroke::NONE,
        ));
    }
}

pub(crate) fn paint_icon(p: &Painter, page: Page, center: Pos2, ink: Color32) {
    let at = |x: f32, y: f32| center + vec2(x, y);
    let s = Stroke::new(1.25_f32, ink);
    let line = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            s,
        ));
    };
    let square = |x, y, w, h| {
        p.rect_stroke(
            Rect::from_min_size(at(x, y), vec2(w, h)),
            1,
            s,
            StrokeKind::Middle,
        );
    };
    match page {
        Page::Overview => {
            line(&[
                (-6.5, 4.),
                (-7., 0.),
                (-5., -4.),
                (0., -6.),
                (5., -4.),
                (7., 0.),
                (6.5, 4.),
            ]);
            line(&[(-1., 2.5), (3.5, -2.)]);
        }
        Page::Networks => {
            square(-2.2, -7.0, 4.4, 4.4);
            square(-7.0, 3.2, 4.4, 4.4);
            square(2.6, 3.2, 4.4, 4.4);
            line(&[(0., -2.6), (0., 0.5)]);
            line(&[(-4.8, 3.2), (-4.8, 0.5), (4.8, 0.5), (4.8, 3.2)]);
        }
        // @personal-begin
        Page::Search => {
            p.circle_stroke(at(-1.5, -1.5), 4.8, s);
            line(&[(2., 2.), (6.5, 6.5)]);
        }
        // @personal-end
        Page::Downloads => {
            line(&[(0., -6.5), (0., 3.5)]);
            line(&[(-3.5, 0.), (0., 3.5), (3.5, 0.)]);
            line(&[(-6., 6.5), (6., 6.5)]);
        }
        Page::WholePc => {
            square(-7., -6., 14., 9.);
            line(&[(0., 3.), (0., 6.7)]);
            line(&[(-4., 6.7), (4., 6.7)]);
        }
        Page::OtherApps => {
            line(&[(-4.5, -3.), (-4.5, 0.), (-3., 2.), (-1., 2.), (-1., 6.5)]);
            line(&[(-4.5, -3.), (4.5, -3.), (4.5, 0.), (3., 2.), (-1., 2.)]);
            line(&[(-2.5, -3.), (-2.5, -6.5)]);
            line(&[(2.5, -3.), (2.5, -6.5)]);
        }
        Page::Settings => {
            let gear = (0..=32)
                .map(|i| {
                    let angle = i as f32 * std::f32::consts::TAU / 32.0;
                    let r = if i % 4 == 1 || i % 4 == 2 { 7.0 } else { 5.5 };
                    at(r * angle.cos(), r * angle.sin())
                })
                .collect::<Vec<_>>();
            p.add(Shape::line(gear, s));
            p.circle_stroke(center, 2.3, s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Demo;

    fn view(
        ctx: &egui::Context,
        desktop: &mut Desktop,
        state: &Value,
        size: [f32; 2],
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size.into())),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            assert!(desktop.show(ctx, state).is_empty());
        })
    }

    fn label(output: &egui::FullOutput, name: &str, in_rail: bool) -> Rect {
        fn find(shape: &Shape, name: &str, in_rail: bool) -> Option<Rect> {
            match shape {
                Shape::Text(text)
                    if text.galley.text() == name && (text.pos.x < SIDEBAR) == in_rail =>
                {
                    Some(text.visual_bounding_rect())
                }
                Shape::Vec(group) => group.iter().find_map(|s| find(s, name, in_rail)),
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .find_map(|s| find(&s.shape, name, in_rail))
            .unwrap_or_else(|| panic!("missing label {name:?}"))
    }

    fn click(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn key(value: egui::Key) -> egui::Event {
        egui::Event::Key {
            key: value,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn rail_navigation_and_slow_mode_popover_fit_at_both_window_sizes() {
        for size in [[980.0, 640.0], [1240.0, 820.0]] {
            let ctx = egui::Context::default();
            let mut desktop = Desktop::default();
            let mut demo = Demo::default();
            demo.state["system"]["on"] = json!(true);
            demo.state["settings"]["slowMode"] = json!(true);
            demo.state["settings"]["slowLimit"] = json!(u64::MAX);
            view(&ctx, &mut desktop, &demo.state, size, vec![]);
            view(&ctx, &mut desktop, &demo.state, size, vec![]);
            let slow = pos2(SIDEBAR / 2.0, size[1] - 10.0 - RAIL_BUTTON_SIZE / 2.0);
            view(
                &ctx,
                &mut desktop,
                &demo.state,
                size,
                vec![egui::Event::PointerMoved(slow), click(slow, true)],
            );
            view(
                &ctx,
                &mut desktop,
                &demo.state,
                size,
                vec![click(slow, false)],
            );
            let out = view(&ctx, &mut desktop, &demo.state, size, vec![]);
            let cap = label(&out, "Downloads and torrents ≤ 18.4 EB/s", false);
            assert!(cap.min.x >= SIDEBAR && cap.max.x < size[0]);
            assert!(cap.min.y > size[1] - 235.0 && cap.max.y < size[1]);
            // @personal-begin
            let pos = pos2(SIDEBAR / 2.0, 80.0 + 6.0 * 48.0);
            // @personal-end
            // @public: let pos = pos2(SIDEBAR / 2.0, 80.0 + 5.0 * 48.0);
            view(
                &ctx,
                &mut desktop,
                &demo.state,
                size,
                vec![egui::Event::PointerMoved(pos), click(pos, true)],
            );
            view(
                &ctx,
                &mut desktop,
                &demo.state,
                size,
                vec![click(pos, false)],
            );
            assert_eq!(desktop.page, Page::Settings);
        }
    }

    #[test]
    fn settings_switches_themes_without_leaving_the_page() {
        let size = [980.0, 640.0];
        let ctx = egui::Context::default();
        let mut desktop = Desktop::default();
        let mut demo = Demo::default();
        desktop.page = Page::Settings;
        demo.state["settings"]["slowMode"] = json!(true);
        demo.state["settings"]["slowLimit"] = json!(u64::MAX);
        demo.state["system"]["on"] = json!(true);

        view(&ctx, &mut desktop, &demo.state, size, vec![]);
        let mut out = view(&ctx, &mut desktop, &demo.state, size, vec![]);
        assert_eq!(ctx.style().visuals.panel_fill, Color32::BLACK);
        for (choice, theme, background, sidebar_width) in [
            (
                "Classic",
                DesktopTheme::Classic,
                Color32::from_rgb(9, 9, 11),
                CLASSIC_SIDEBAR,
            ),
            ("Midnight", DesktopTheme::Midnight, Color32::BLACK, SIDEBAR),
        ] {
            let pos = label(&out, choice, false).center();
            view(
                &ctx,
                &mut desktop,
                &demo.state,
                size,
                vec![egui::Event::PointerMoved(pos), click(pos, true)],
            );
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size.into())),
                    events: vec![click(pos, false)],
                    ..Default::default()
                },
                |ctx| {
                    let mut actions = desktop.show(ctx, &demo.state);
                    assert_eq!(actions.len(), 1);
                    let action = actions.pop().unwrap();
                    assert_eq!(action.0, "set_desktop_theme");
                    assert_eq!(action.1["theme"], theme.key());
                    demo.apply(action);
                },
            );
            out = view(&ctx, &mut desktop, &demo.state, size, vec![]);
            assert_eq!(desktop.page, Page::Settings);
            assert_eq!(DesktopTheme::from_state(&demo.state), theme);
            assert_eq!(ctx.style().visuals.panel_fill, background);
            assert!(out.shapes.iter().any(|shape| matches!(
                &shape.shape,
                Shape::Rect(rail) if rail.fill == Palette::for_theme(theme).rail
                    && rail.rect.left() == 0.0
                    && (rail.rect.width() - sidebar_width).abs() < 1.0
            )));
            if theme == DesktopTheme::Classic {
                let cap = label(&out, "≤ 18.4 EB/s", true);
                assert!(cap.max.x < CLASSIC_SIDEBAR - 47.0);
                let status = label(&out, "Whole PC routed", true);
                assert!(cap.max.y < status.min.y);
            }
        }
    }

    #[test]
    fn live_rate_eases_between_measurements_and_rests() {
        let mut animation = RateAnimation::new(0.0, 0.0, 0);
        let half = 1.0 + RATE_TRANSITION_SECS / 2.0;
        assert_eq!(animation.update(800.0, 1.0, 1), (0.0, true));
        let (midpoint, moving) = animation.update(800.0, half, 2);
        assert!((midpoint - 400.0).abs() < 0.001 && moving);
        assert_eq!(animation.update(200.0, half, 2), (midpoint, true));
        assert_eq!(animation.update(200.0, 2.0, 3), (200.0, false));
        assert_eq!(animation.update(200.0, 3.0, 4), (200.0, false));
    }

    #[test]
    fn live_rate_units_hold_near_the_prefix_boundary() {
        let mut animation = RateAnimation::new(1_000.0 * RATE_BASE, 0.0, 0);
        for (frame, (kib, unit)) in [(1_040.0, 1), (1_200.0, 2), (1_000.0, 2), (900.0, 1)]
            .into_iter()
            .enumerate()
        {
            let now = frame as f64 * 2.0 + 1.0;
            let measured = kib * RATE_BASE;
            animation.update(measured, now, frame as u64);
            assert_eq!(
                animation.update(measured, now + 1.0, frame as u64),
                (measured, false)
            );
            assert_eq!(animation.unit, unit);
        }
    }

    #[test]
    fn history_marks_connectivity_changes_without_guessing_on_old_samples() {
        let old = json!({"t": 0, "down": {"wired": 0}});
        let down = json!({"t": 1, "online": []});
        let up = json!({"t": 2, "online": ["wired"]});
        assert_eq!(network_change(&old, &up, "wired"), None);
        assert_eq!(network_change(&down, &up, "wired"), Some(true));
        assert_eq!(network_change(&up, &down, "wired"), Some(false));
        assert_eq!(network_change(&up, &up, "wired"), None);
        assert_eq!(network_change(&down, &up, "wifi"), None);
    }

    #[test]
    fn history_uses_measured_times_and_moves_by_elapsed_time() {
        let graph = Rect::from_min_size(Pos2::ZERO, vec2(1_200.0, 160.0));
        let initial = HistoryWindow::new(140_000.0, true, None);
        let frame = HistoryWindow::new(140_025.0, true, None);
        let samples = [17_000, 20_300, 138_210, 139_200].map(|t| json!({"t": t}));
        assert_eq!(initial.end - initial.start, 120_000.0);
        assert_eq!(initial.samples(&samples), 1..3);
        assert!((initial.x(graph, 138_210) - frame.x(graph, 138_210) - 0.25).abs() < 0.001);
        let reduced = HistoryWindow::new(140_000.0, false, Some(139_200));
        let reduced_frame = HistoryWindow::new(140_025.0, false, Some(139_200));
        assert_eq!(reduced.x(graph, 139_200), reduced_frame.x(graph, 139_200));
        assert_eq!(
            initial.nearest(&samples[1..3], graph, pos2(1.0, 80.0)),
            Some(0)
        );
        assert_eq!(initial.nearest(&samples[1..3], graph, graph.center()), None);
    }

    #[test]
    fn chart_accepts_mouse_and_keyboard_and_handles_empty_history() {
        let size = [980.0, 640.0];
        let ctx = egui::Context::default();
        let mut desktop = Desktop::default();
        let mut demo = Demo::default();
        view(&ctx, &mut desktop, &demo.state, size, vec![]);
        let out = view(&ctx, &mut desktop, &demo.state, size, vec![]);
        let heading = label(&out, "Download history", false);
        let pos = heading.center() + vec2(140.0, 74.0);
        view(
            &ctx,
            &mut desktop,
            &demo.state,
            size,
            vec![egui::Event::PointerMoved(pos), click(pos, true)],
        );
        view(
            &ctx,
            &mut desktop,
            &demo.state,
            size,
            vec![click(pos, false)],
        );
        assert!(desktop.chart_sample.is_some());
        view(
            &ctx,
            &mut desktop,
            &demo.state,
            size,
            vec![key(egui::Key::Home)],
        );
        assert_eq!(
            desktop.chart_sample,
            Some(sample_time(&demo.state["history"][0]))
        );
        view(
            &ctx,
            &mut desktop,
            &demo.state,
            size,
            vec![key(egui::Key::ArrowRight)],
        );
        assert_eq!(
            desktop.chart_sample,
            Some(sample_time(&demo.state["history"][1]))
        );
        view(
            &ctx,
            &mut desktop,
            &demo.state,
            size,
            vec![key(egui::Key::Escape)],
        );
        assert_eq!(desktop.chart_sample, None);
        demo.state["history"] = json!([]);
        demo.state["links"] = json!([]);
        let out = view(&ctx, &mut desktop, &demo.state, size, vec![]);
        assert!(!ctx.tessellate(out.shapes, out.pixels_per_point).is_empty());
        assert_eq!(desktop.chart_sample, None);
        let max = chart_scale(19_000_000.0);
        assert!((19_000_000.0..26_000_000.0).contains(&max));
    }
}
