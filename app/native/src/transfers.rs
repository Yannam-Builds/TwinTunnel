use crate::{
    model::{can_set_download_networks, Action, DEFAULT_FOLDER},
    ui::{medium, numeric, numeric_font, palette, tight_semibold, Palette},
};
// @personal-begin
use crate::ui::medium_font;
// @personal-end
use eframe::egui::emath::GuiRounding;
use eframe::egui::{
    self, pos2, vec2, Align, Button, Color32, ComboBox, FontId, Frame, Id, Label, Layout, Margin,
    Modal, Painter, Pos2, Rect, Response, RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind,
    TextEdit, TextFormat, Ui, UiBuilder, WidgetInfo, WidgetType,
};
use serde_json::{json, Value};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

#[path = "globe.rs"]
pub(crate) mod globe;
#[path = "metalink.rs"]
mod metalink;

const TRACK: Color32 = Color32::from_gray(38);
const AMBER: Color32 = Color32::from_rgb(252, 205, 107);
const GREEN: Color32 = Color32::from_rgb(42, 218, 105);
const BLUE: Color32 = Color32::from_rgb(79, 153, 255);
const RED: Color32 = Color32::from_rgb(248, 113, 113);
const METADATA_HEIGHT: f32 = 20.0;
const DOWNLOAD_HEADER_HEIGHT: f32 = 53.0;
const DOWNLOAD_ROW_HEIGHT: f32 = DOWNLOAD_HEADER_HEIGHT + 62.0;
const DOWNLOAD_LEGEND_HEIGHT: f32 = 27.0;
const DOWNLOAD_ERROR_HEIGHT: f32 = 20.0;

// @personal-begin
const CATEGORIES: &[(&str, &str)] = &[
    ("all", "Everything"),
    ("movies", "Movies"),
    ("series", "TV"),
    ("anime", "Anime"),
    ("music", "Music"),
    ("apps", "Apps"),
    ("games", "Games"),
    ("books", "Books"),
    ("other", "Other"),
    ("porn", "Adult"),
];
const SEARCH_ORDERS: &[(&str, &str)] = &[
    ("seeders", "Most seeded"),
    ("newest", "Newest"),
    ("largest", "Largest"),
    ("smallest", "Smallest"),
    ("name", "Name"),
];
// @personal-end
const DOWNLOAD_FILTERS: &[(&str, &str)] = &[
    ("all", "All downloads"),
    ("running", "Active"),
    ("done", "Completed"),
    ("queued", "Queued"),
    ("paused", "Paused"),
    ("failed", "Failed"),
    ("torrent", "Torrents"),
];
const DOWNLOAD_ORDERS: &[(&str, &str)] = &[
    ("date", "Newest"),
    ("name", "Name"),
    ("size", "Size"),
    ("speed", "Speed"),
    ("progress", "Progress"),
    ("eta", "Time remaining"),
    ("queue", "Queue position"),
];
const PRIORITIES: &[(&str, &str)] = &[
    ("0", "Skip"),
    ("1", "Normal"),
    ("2", "High"),
    ("3", "Maximum"),
];
const DETAIL_TABS: &[(&str, &str, &str)] = &[
    (
        "overview",
        "Overview",
        "See torrent progress, speed, and connections",
    ),
    (
        "files",
        "Files",
        "Choose which files to download and which come first",
    ),
    (
        "peers",
        "Peers",
        "See connections and which networks serve them",
    ),
    (
        "trackers",
        "Trackers",
        "See the servers that find swarm peers",
    ),
    (
        "options",
        "Limits",
        "Set download, upload and sharing limits",
    ),
];

pub(crate) fn string<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

pub(crate) fn array<'a>(row: &'a Value, key: &str) -> &'a [Value] {
    row[key].as_array().map_or(&[], Vec::as_slice)
}

fn number(row: &Value, key: &str) -> u64 {
    row[key].as_u64().unwrap_or_default()
}

fn fire(out: &mut Vec<Action>, command: &'static str, args: Value) {
    out.push(Action(command, args));
}

fn nav(out: &mut Vec<Action>, page: &str) {
    fire(out, "navigate", json!({"page":page}));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Icon {
    Download,
    Upload,
    Link,
    FileUp,
    Find,
    Settings,
    Magnet,
    Pause,
    Play,
    Stop,
    Refresh,
    Zap,
    Film,
    Details,
    Folder,
    Trash,
    Users,
    // @personal-begin
    Copy,
    Bookmark,
    BookmarkFilled,
    Site,
    // @personal-end
    Close,
    Check,
    Up,
    Down,
    History,
    File,
    ChevronRight,
    ChevronDown,
}

fn paint_transfer_icon(painter: &Painter, center: Pos2, icon: Icon, ink: Color32) {
    let origin = center - vec2(7.0, 7.0);
    let p = |x: f32, y: f32| origin + vec2(x, y);
    let stroke = Stroke::new(1.25_f32, ink);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(
            points.iter().map(|&(x, y)| p(x, y)).collect(),
            stroke,
        ));
    };
    let rect = |x, y, w, h, rounding: u8| {
        painter.rect_stroke(
            Rect::from_min_size(p(x, y), vec2(w, h)),
            rounding,
            stroke,
            StrokeKind::Middle,
        );
    };
    let circle = |x, y, radius| {
        painter.circle_stroke(p(x, y), radius, stroke);
    };
    match icon {
        Icon::Download | Icon::Upload => {
            let up = icon == Icon::Upload;
            if up {
                line(&[(7.0, 10.4), (7.0, 1.8)]);
                line(&[(4.0, 5.0), (7.0, 1.8), (10.0, 5.0)]);
            } else {
                line(&[(7.0, 1.8), (7.0, 10.4)]);
                line(&[(4.0, 7.4), (7.0, 10.4), (10.0, 7.4)]);
            }
            line(&[(2.4, 12.6), (11.6, 12.6)]);
        }
        Icon::Link => {
            line(&[
                (5.4, 10.7),
                (3.4, 10.7),
                (1.5, 9.6),
                (1.0, 7.8),
                (1.5, 5.9),
                (3.4, 4.8),
                (5.4, 4.8),
            ]);
            line(&[
                (8.6, 4.8),
                (10.6, 4.8),
                (12.5, 5.9),
                (13.0, 7.8),
                (12.5, 9.6),
                (10.6, 10.7),
                (8.6, 10.7),
            ]);
            line(&[(4.7, 7.8), (9.3, 7.8)]);
        }
        Icon::FileUp => {
            line(&[
                (8.3, 1.1),
                (3.0, 1.1),
                (2.3, 2.0),
                (2.3, 12.2),
                (3.0, 13.0),
                (11.0, 13.0),
                (11.7, 12.2),
                (11.7, 4.7),
                (8.3, 1.1),
                (8.3, 4.7),
                (11.7, 4.7),
            ]);
            line(&[(4.8, 8.4), (7.0, 6.2), (9.2, 8.4)]);
            line(&[(7.0, 6.2), (7.0, 11.0)]);
        }
        Icon::Find => {
            circle(6.0, 6.0, 4.0);
            line(&[(9.2, 9.3), (12.7, 12.7)]);
        }
        Icon::Settings => {
            line(&[(1.5, 3.1), (12.5, 3.1)]);
            line(&[(1.5, 7.0), (12.5, 7.0)]);
            line(&[(1.5, 10.9), (12.5, 10.9)]);
            line(&[(5.0, 1.5), (5.0, 4.7)]);
            line(&[(9.1, 5.4), (9.1, 8.6)]);
            line(&[(4.0, 9.3), (4.0, 12.5)]);
        }
        Icon::Magnet => {
            line(&[
                (3.0, 11.7),
                (1.2, 9.9),
                (6.8, 4.3),
                (8.1, 4.0),
                (9.3, 4.5),
                (9.9, 5.6),
                (9.6, 6.9),
                (4.0, 12.5),
                (2.6, 12.4),
            ]);
            line(&[
                (1.1, 6.8),
                (5.2, 2.7),
                (7.2, 1.5),
                (9.4, 1.5),
                (11.3, 2.7),
                (12.5, 4.6),
                (12.5, 6.8),
                (11.3, 8.8),
                (7.7, 12.4),
            ]);
            line(&[(2.7, 5.2), (4.6, 7.1)]);
            line(&[(8.9, 8.9), (10.8, 10.8)]);
        }
        Icon::Pause => {
            rect(2.8, 1.5, 2.7, 11.0, 1);
            rect(8.5, 1.5, 2.7, 11.0, 1);
        }
        Icon::Play => line(&[(3.3, 1.7), (12.1, 7.0), (3.3, 12.3), (3.3, 1.7)]),
        Icon::Stop => rect(2.1, 2.1, 9.8, 9.8, 2),
        Icon::Refresh => {
            line(&[
                (1.7, 5.4),
                (2.6, 3.2),
                (4.5, 1.8),
                (7.0, 1.4),
                (9.4, 2.1),
                (11.5, 4.2),
            ]);
            line(&[(11.8, 1.9), (11.8, 4.8), (8.9, 4.8)]);
            line(&[
                (12.2, 8.6),
                (11.4, 10.7),
                (9.5, 12.2),
                (7.0, 12.7),
                (4.6, 12.0),
                (2.5, 9.8),
            ]);
            line(&[(2.2, 12.1), (2.2, 9.2), (5.1, 9.2)]);
        }
        Icon::Zap => line(&[
            (7.8, 0.9),
            (2.1, 7.8),
            (6.8, 7.8),
            (6.1, 13.1),
            (11.9, 6.2),
            (7.2, 6.2),
            (7.8, 0.9),
        ]),
        Icon::Film => {
            rect(1.1, 1.7, 11.8, 10.6, 1);
            line(&[(4.0, 1.9), (4.0, 12.1)]);
            line(&[(10.0, 1.9), (10.0, 12.1)]);
            for y in [4.5, 9.5] {
                line(&[(1.2, y), (4.0, y)]);
                line(&[(10.0, y), (12.8, y)]);
            }
        }
        Icon::Details => {
            line(&[(2.0, 2.4), (2.0, 11.6)]);
            line(&[(2.0, 3.0), (4.4, 3.0)]);
            line(&[(2.0, 7.0), (4.4, 7.0)]);
            line(&[(2.0, 11.0), (4.4, 11.0)]);
            line(&[(7.0, 3.0), (12.4, 3.0)]);
            line(&[(7.0, 7.0), (12.4, 7.0)]);
            line(&[(7.0, 11.0), (12.4, 11.0)]);
        }
        Icon::Folder => {
            line(&[
                (1.3, 11.7),
                (1.3, 3.3),
                (2.0, 2.6),
                (5.9, 2.6),
                (7.0, 4.0),
                (11.1, 4.0),
                (12.0, 4.8),
                (12.0, 6.0),
            ]);
            line(&[
                (1.3, 11.7),
                (3.1, 6.2),
                (12.7, 6.2),
                (13.1, 7.0),
                (11.8, 11.7),
                (1.3, 11.7),
            ]);
        }
        Icon::Trash => {
            line(&[(1.5, 3.5), (12.5, 3.5)]);
            line(&[(5.0, 3.4), (5.0, 1.7), (9.0, 1.7), (9.0, 3.4)]);
            line(&[(3.2, 3.6), (3.7, 12.4), (10.3, 12.4), (10.8, 3.6)]);
            line(&[(5.9, 5.6), (5.9, 10.4)]);
            line(&[(8.1, 5.6), (8.1, 10.4)]);
        }
        Icon::Users => {
            circle(5.2, 4.7, 2.1);
            line(&[
                (1.1, 12.1),
                (1.5, 10.4),
                (2.8, 9.5),
                (7.6, 9.5),
                (8.9, 10.4),
                (9.3, 12.1),
            ]);
            line(&[(9.3, 2.8), (10.6, 3.8), (10.8, 5.0), (9.6, 6.5)]);
            line(&[(10.2, 9.4), (11.9, 10.1), (12.9, 12.1)]);
        }
        // @personal-begin
        Icon::Copy => {
            rect(4.0, 4.0, 8.7, 8.7, 2);
            line(&[(9.8, 1.6), (2.5, 1.6), (1.3, 2.9), (1.3, 9.9)]);
        }
        Icon::Bookmark | Icon::BookmarkFilled => {
            let points: Vec<_> = [
                (3.1, 12.6),
                (3.1, 2.0),
                (3.7, 1.4),
                (10.3, 1.4),
                (10.9, 2.0),
                (10.9, 12.6),
                (7.0, 9.6),
                (3.1, 12.6),
            ]
            .into_iter()
            .map(|(x, y)| p(x, y))
            .collect();
            if icon == Icon::BookmarkFilled {
                painter.add(Shape::convex_polygon(
                    vec![p(3.1, 1.4), p(10.9, 1.4), p(10.9, 9.6), p(3.1, 9.6)],
                    ink,
                    Stroke::NONE,
                ));
            }
            painter.add(Shape::line(points, stroke));
        }
        Icon::Site => {
            line(&[(3.1, 10.9), (10.8, 3.2)]);
            line(&[(4.2, 3.2), (10.8, 3.2), (10.8, 9.8)]);
        }
        // @personal-end
        Icon::Close => {
            line(&[(3.1, 3.1), (10.9, 10.9)]);
            line(&[(10.9, 3.1), (3.1, 10.9)]);
        }
        Icon::Check => line(&[(3.0, 7.3), (5.5, 9.8), (11.0, 4.2)]),
        Icon::Up | Icon::Down => {
            let y = if icon == Icon::Up { 2.9 } else { 11.1 };
            let other = 14.0 - y;
            line(&[(7.0, y), (7.0, other)]);
            let arm = (y + 7.0) / 2.0;
            line(&[(3.6, arm), (7.0, y), (10.4, arm)]);
        }
        Icon::History => {
            line(&[(1.3, 2.8), (1.3, 6.5), (5.0, 6.5)]);
            line(&[
                (1.5, 6.2),
                (2.9, 3.6),
                (5.8, 1.8),
                (8.7, 1.9),
                (11.1, 3.6),
                (12.4, 6.4),
                (12.1, 9.4),
                (10.2, 11.7),
                (7.2, 12.6),
                (4.6, 11.9),
            ]);
            line(&[(7.0, 4.0), (7.0, 7.4), (9.0, 8.5)]);
        }
        Icon::File => {
            line(&[
                (8.3, 1.2),
                (3.0, 1.2),
                (2.3, 2.0),
                (2.3, 12.2),
                (3.0, 13.0),
                (11.0, 13.0),
                (11.7, 12.2),
                (11.7, 4.7),
                (8.3, 1.2),
                (8.3, 4.7),
                (11.7, 4.7),
            ]);
        }
        Icon::ChevronRight => line(&[(5.1, 3.7), (8.6, 7.0), (5.1, 10.3)]),
        Icon::ChevronDown => line(&[(3.7, 5.1), (7.0, 8.6), (10.3, 5.1)]),
    }
}

fn button(ui: &mut Ui, label: &str, tip: &str) -> Response {
    button_enabled(ui, label, true, tip)
}

fn button_enabled(ui: &mut Ui, label: &str, enabled: bool, tip: &str) -> Response {
    styled_button(ui, label, None, enabled, false, 32.0, tip)
}

fn styled_button(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    enabled: bool,
    primary: bool,
    height: f32,
    tip: &str,
) -> Response {
    let colors = palette(ui);
    let (size, line_height) = if height > 32.0 {
        (14.0, 20.0)
    } else {
        (13.0, 19.5)
    };
    let galley = (!label.is_empty()).then(|| {
        egui::WidgetText::from(
            medium(label, size)
                .color(colors.fg)
                .line_height(Some(line_height)),
        )
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Button,
        )
    });
    painted_button(
        ui,
        ButtonLabel {
            text: label,
            galley,
            min_width: 0.0,
        },
        icon,
        enabled,
        primary,
        height,
        tip,
    )
}

struct ButtonLabel<'a> {
    text: &'a str,
    galley: Option<Arc<egui::Galley>>,
    min_width: f32,
}

fn painted_button(
    ui: &mut Ui,
    label: ButtonLabel<'_>,
    icon: Option<Icon>,
    enabled: bool,
    primary: bool,
    height: f32,
    tip: &str,
) -> Response {
    let colors = palette(ui);
    let padding = if height > 32.0 { 16.0 } else { 12.0 };
    let label_galley = label.galley;
    let natural_width = label_galley.as_ref().map_or(32.0, |galley| {
        galley.size().x + 2.0 * padding + if icon.is_some() { 24.0 } else { 0.0 }
    });
    let width = natural_width.max(label.min_width);
    let label = label.text;
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, height),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            enabled,
            if label.is_empty() { tip } else { label },
        )
    });
    let strength = if enabled { 1.0 } else { 0.40 };
    let base = if primary {
        if response.hovered() {
            Color32::from_gray(223)
        } else {
            colors.fg
        }
    } else if response.hovered() && enabled {
        Color32::from_gray(32)
    } else {
        colors.raised
    };
    if primary || !label.is_empty() || response.hovered() && enabled {
        ui.painter()
            .rect_filled(rect, 6, base.gamma_multiply(strength));
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            6,
            Stroke::new(1.5_f32, colors.muted),
            StrokeKind::Inside,
        );
    }
    let ink = if primary {
        Color32::from_rgb(9, 9, 11)
    } else if label.is_empty() && !response.hovered() {
        colors.muted
    } else {
        colors.fg
    };
    let ink = if primary {
        ink
    } else {
        ink.gamma_multiply(strength)
    };
    let left = rect.left() + padding + (width - natural_width) / 2.0;
    let center_y = rect.center().y;
    if let Some(icon) = icon {
        let x = if label.is_empty() {
            rect.center().x
        } else {
            left + 8.0
        };
        paint_transfer_icon(ui.painter(), pos2(x, center_y), icon, ink);
    }
    if let Some(galley) = label_galley {
        let origin = pos2(
            left + if icon.is_some() { 24.0 } else { 0.0 },
            center_y - galley.size().y / 2.0,
        );
        if ink == colors.fg {
            ui.painter().galley(origin, galley, ink);
        } else {
            ui.painter()
                .galley_with_override_text_color(origin, galley, ink);
        }
    }
    response.on_hover_text(tip)
}

fn icon_button(ui: &mut Ui, icon: Icon, enabled: bool, tip: &str) -> Response {
    styled_button(ui, "", Some(icon), enabled, false, 32.0, tip)
}

fn field_style<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let colors = palette(ui);
    ui.scope(|ui| {
        let visuals = ui.visuals_mut();
        visuals.extreme_bg_color = colors.raised;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, colors.line);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_gray(50));
        visuals.widgets.active.bg_stroke = Stroke::new(1.5_f32, Color32::from_gray(83));
        visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(6);
        add(ui)
    })
    .inner
}

fn num(ui: &mut Ui, value: impl Into<String>, ink: Color32, size: f32) -> Response {
    let leading = if size < 12.0 {
        size * 1.5
    } else if size == 12.0 {
        16.0
    } else {
        20.0
    };
    ui.label(
        numeric(value, size, false)
            .color(ink)
            .line_height(Some(leading)),
    )
}

fn faint(ui: &mut Ui, value: impl Into<String>) -> Response {
    let colors = palette(ui);
    ui.label(regular_text(value, colors.faint, 12.0, 16.0))
}

fn muted(ui: &mut Ui, text: impl Into<String>) {
    let colors = palette(ui);
    ui.label(regular_text(text, colors.muted, 12.0, 16.0));
}

fn warning(ui: &mut Ui, text: impl Into<String>) {
    ui.label(regular_text(text, AMBER, 12.0, 16.0));
}

fn regular_text(value: impl Into<String>, ink: Color32, size: f32, leading: f32) -> RichText {
    RichText::new(value.into())
        .font(FontId::proportional(size))
        .color(ink)
        .line_height(Some(leading))
}

fn type_format(font_id: FontId, color: Color32, leading: f32, tracking: f32) -> TextFormat {
    TextFormat {
        font_id,
        color,
        line_height: Some(leading),
        extra_letter_spacing: tracking,
        ..Default::default()
    }
}

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let colors = palette(ui);
    Frame::new()
        .fill(colors.surface)
        .corner_radius(6)
        .inner_margin(Margin::same(15))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn combo(
    ui: &mut Ui,
    id: impl std::hash::Hash,
    value: &mut String,
    choices: &[(&str, &str)],
    tip: &str,
) {
    combo_sized(ui, id, value, choices, 124.0, tip);
}

fn combo_sized(
    ui: &mut Ui,
    id: impl std::hash::Hash,
    value: &mut String,
    choices: &[(&str, &str)],
    width: f32,
    tip: &str,
) {
    let colors = palette(ui);
    let label = choices
        .iter()
        .find(|(id, _)| *id == value)
        .map(|(_, label)| *label)
        .unwrap_or("Choose");
    field_style(ui, |ui| {
        ui.spacing_mut().interact_size.y = 36.0;
        ui.spacing_mut().button_padding = vec2(12.0, 8.0);
        ComboBox::from_id_salt(id)
            .selected_text(regular_text(label, colors.fg, 14.0, 20.0))
            .icon(move |ui, rect, _, _| {
                paint_transfer_icon(ui.painter(), rect.center(), Icon::ChevronDown, colors.faint)
            })
            .width(width)
            .show_ui(ui, |ui| {
                for &(id, label) in choices {
                    if ui
                        .selectable_label(value == id, label)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        *value = id.to_owned();
                    }
                }
            })
            .response
            .on_hover_text(tip);
    });
}

fn text(ui: &mut Ui, label: &str, value: &mut String, hint: &str, secret: bool) -> Response {
    let colors = palette(ui);
    let caption = ui.label(medium(label, 13.0).line_height(Some(19.5)));
    let width = ui.available_width();
    field_style(ui, |ui| {
        ui.add_sized(
            [width, 36.0],
            TextEdit::singleline(value)
                .hint_text(regular_text(hint, colors.faint, 14.0, 20.0))
                .font(FontId::proportional(14.0))
                .vertical_align(Align::Center)
                .password(secret)
                .margin(Margin::symmetric(12, 8))
                .desired_width((width - 26.0).max(40.0)),
        )
    })
    .labelled_by(caption.id)
    .on_hover_text(hint)
}

fn modal<R>(
    ui: &Ui,
    key: &'static str,
    title: &str,
    width: f32,
    add: impl FnOnce(&mut Ui) -> R,
) -> (R, bool) {
    modal_window(ui, key, title, width, true, add)
}

fn modal_window<R>(
    ui: &Ui,
    key: &'static str,
    title: &str,
    width: f32,
    dismissible: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> (R, bool) {
    let colors = palette(ui);
    let screen = ui.ctx().content_rect();
    let width = width.min((screen.width() - 72.0).max(240.0));
    let frame = Frame::new()
        .fill(colors.surface)
        .stroke(Stroke::new(1.0_f32, Color32::from_gray(47)))
        .corner_radius(6)
        .inner_margin(Margin::same(24));
    let response = Modal::new(Id::new(key))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(166))
        .show(ui.ctx(), |ui| {
            ui.set_width(width);
            let closed = ui
                .horizontal(|ui| {
                    ui.add(
                        Label::new(tight_semibold(title, 16.0).line_height(Some(24.0))).truncate(),
                    );
                    if dismissible {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            icon_button(ui, Icon::Close, true, "Close").clicked()
                        })
                        .inner
                    } else {
                        false
                    }
                })
                .inner;
            ui.add_space(10.0);
            let content = ScrollArea::vertical()
                .id_salt("contents")
                .auto_shrink([false, true])
                .max_height((screen.height() * 0.88 - 100.0).max(160.0))
                .show(ui, add)
                .inner;
            (content, closed)
        });
    let closed = response.inner.1 || dismissible && response.should_close();
    (response.inner.0, closed)
}

fn fmt_size(bytes: u64) -> String {
    for (unit, divisor, decimals) in [("GB", 1 << 30, 2), ("MB", 1 << 20, 1), ("KB", 1 << 10, 0)] {
        if bytes >= divisor {
            return format!("{:.*} {unit}", decimals, bytes as f64 / divisor as f64);
        }
    }
    format!("{bytes} B")
}

fn fmt_transfer_rate(bytes: u64) -> String {
    if bytes >= 100 * (1 << 20) {
        format!("{:.0} MB/s", bytes as f64 / (1 << 20) as f64)
    } else {
        format!("{}/s", fmt_size(bytes))
    }
}

fn row_edges(heights: impl Iterator<Item = f32>) -> Vec<f32> {
    let mut edges = vec![0.0];
    for height in heights {
        if let Some(top) = edges.last().copied() {
            edges.push(top + height);
        }
    }
    edges
}

fn fmt_duration(seconds: u64) -> String {
    if seconds >= 3600 {
        format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60)
    } else if seconds >= 60 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s")
    }
}

fn default_dir(state: &Value) -> &str {
    state["settings"]["downloadDir"]
        .as_str()
        .filter(|dir| !dir.is_empty())
        .unwrap_or(DEFAULT_FOLDER)
}

pub(crate) fn http_url(value: &str) -> bool {
    let Some((scheme, rest)) = value.split_once("://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && !host.is_empty()
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub(crate) fn torrent_source(value: &str) -> bool {
    value.starts_with("magnet:")
        || !http_url(value) && value.to_ascii_lowercase().ends_with(".torrent")
}

fn source_list(value: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    value
        .split_whitespace()
        .filter(|word| seen.insert(*word))
        .map(str::to_owned)
        .collect()
}

fn route_picker(ui: &mut Ui, key: &'static str, routes: &mut Vec<String>, links: &[Value]) {
    let colors = palette(ui);
    let summary = network_summary(routes, links);
    let label = network_label(ui, routes.len(), &summary);
    let combo = ComboBox::from_id_salt(key)
        .selected_text(regular_text(label, colors.fg, 14.0, 20.0))
        .icon(move |ui, rect, _, _| {
            paint_transfer_icon(ui.painter(), rect.center(), Icon::ChevronDown, colors.faint)
        })
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(126.0)
        .height(264.0);
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 36.0;
        ui.spacing_mut().button_padding = vec2(12.0, 8.0);
        combo
            .show_ui(ui, |ui| {
                ui.set_width(228.0);
                network_choices(ui, routes, links, true);
            })
            .response
            .on_hover_text(format!(
                "{summary}\nChoose which networks the downloads may use."
            ));
    });
}

fn network_choices(ui: &mut Ui, routes: &mut Vec<String>, links: &[Value], picked: bool) -> bool {
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
    let mut all = picked && routes.is_empty();
    let mut changed = ui
        .checkbox(&mut all, "All networks")
        .on_hover_text("Let TwinTunnel choose any available network")
        .clicked();
    if changed {
        routes.clear();
    }
    for link in links {
        let id = string(link, "id");
        let name = string(link, "name");
        let selected = routes.iter().any(|picked| picked == id);
        let last = selected && routes.len() == 1;
        let tip = if last {
            format!("{name} is the only selected network. Choose All networks to use any available network.")
        } else if selected {
            format!("Remove {name} from the selection")
        } else {
            format!("Allow the downloads to use {name}")
        };
        let mut checked = selected;
        if ui
            .add_enabled(!last, egui::Checkbox::new(&mut checked, name))
            .on_hover_text(&tip)
            .on_disabled_hover_text(&tip)
            .clicked()
        {
            changed = true;
            if checked {
                routes.retain(|picked| links.iter().any(|link| link["id"] == picked.as_str()));
                routes.push(id.to_owned());
            } else {
                routes.retain(|picked| picked != id);
            }
        }
    }
    if links.is_empty() {
        muted(ui, "No networks are configured.");
    }
    changed
}

fn selected_routes(value: &Value) -> Vec<String> {
    array(value, "networks")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn network_label(ui: &Ui, count: usize, summary: &str) -> String {
    if count > 1 {
        return format!("{count} networks");
    }
    let galley = ui.painter().layout_no_wrap(
        summary.to_owned(),
        FontId::proportional(14.0),
        palette(ui).fg,
    );
    if count == 1 && galley.size().x > 112.0 {
        return "1 network".to_owned();
    }
    summary.to_owned()
}

fn network_summary(routes: &[String], links: &[Value]) -> String {
    if routes.is_empty() {
        return "All networks".to_owned();
    }
    routes
        .iter()
        .map(|id| {
            links
                .iter()
                .find(|link| link["id"] == id.as_str())
                .map_or("Removed network", |link| string(link, "name"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn common_networks(items: &[&Value]) -> Option<Vec<String>> {
    let mut routes = selected_routes(items.first()?);
    routes.sort_unstable();
    items
        .iter()
        .skip(1)
        .all(|item| {
            let mut current = selected_routes(item);
            current.sort_unstable();
            current == routes
        })
        .then_some(routes)
}

const CHANGE_NETWORKS_TIP: &str =
    "Pause running, queued, or seeding downloads before changing their networks.";

fn removed_route(routes: &[String], links: &[Value]) -> bool {
    routes
        .iter()
        .any(|id| !links.iter().any(|link| link["id"] == id.as_str()))
}

fn usable(state: &Value) -> bool {
    array(state, "links")
        .iter()
        .any(|link| link["usable"] == true)
}

// @personal-begin
fn category_label(category: &str) -> &str {
    CATEGORIES
        .iter()
        .find(|(id, _)| *id == category)
        .map(|(_, name)| *name)
        .unwrap_or(category)
}

pub(crate) fn hit_key(hit: &Value) -> &str {
    ["infoHash", "magnetPage", "name"]
        .into_iter()
        .map(|key| string(hit, key))
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

pub(crate) fn safe_hit(hit: &Value, config: &Value) -> bool {
    hit["category"] != "porn"
        && !array(config, "providers")
            .iter()
            .any(|provider| provider["id"] == hit["providerId"] && provider["nsfw"] == true)
}

fn sort_hits(a: &Value, b: &Value, sort: &str) -> Ordering {
    match sort {
        "newest" => number(b, "uploaded").cmp(&number(a, "uploaded")),
        "largest" => number(b, "size").cmp(&number(a, "size")),
        "smallest" => optional_number(a, "size").cmp(&optional_number(b, "size")),
        "name" => natural_compare(string(a, "name"), string(b, "name")),
        _ => b["seeders"].as_u64().cmp(&a["seeders"].as_u64()),
    }
}
// @personal-end

fn optional_number(row: &Value, key: &str) -> u64 {
    row[key].as_u64().unwrap_or(u64::MAX)
}

fn natural_compare(a: &str, b: &str) -> Ordering {
    let a = a.to_lowercase();
    let b = b.to_lowercase();
    let mut left = a.as_bytes();
    let mut right = b.as_bytes();
    while let (Some(&a), Some(&b)) = (left.first(), right.first()) {
        if a.is_ascii_digit() && b.is_ascii_digit() {
            let l = left.iter().take_while(|c| c.is_ascii_digit()).count();
            let r = right.iter().take_while(|c| c.is_ascii_digit()).count();
            let ld = left[..l].iter().position(|c| *c != b'0').unwrap_or(l);
            let rd = right[..r].iter().position(|c| *c != b'0').unwrap_or(r);
            let order = (l - ld)
                .cmp(&(r - rd))
                .then_with(|| left[ld..l].cmp(&right[rd..r]));
            if !order.is_eq() {
                return order;
            }
            left = &left[l..];
            right = &right[r..];
        } else {
            let order = a.cmp(&b);
            if !order.is_eq() {
                return order;
            }
            left = &left[1..];
            right = &right[1..];
        }
    }
    left.len().cmp(&right.len())
}

struct Review {
    sources: Vec<String>,
    dir: String,
    folder_chosen: bool,
    name: String,
    requested: Value,
    edited_at: Instant,
}

struct MetalinkReview {
    manifest: metalink::Manifest,
    mirror: usize,
    dir: String,
    requested_dir: String,
    edited_at: Instant,
}

// @personal-begin
struct IndexerEdit {
    id: Option<String>,
    name: String,
    url: String,
    key: String,
    pending: bool,
}
// @personal-end

enum DownloadDialog {
    Networks {
        ids: Vec<String>,
        routes: Vec<String>,
        picked: bool,
    },
    AddTorrent {
        path: PathBuf,
        routes: Vec<String>,
    },
    Review(Review),
    Metalink(MetalinkReview),
    Usenet { address: String, key: String },
    Remove {
        ids: Vec<String>,
        delete: bool,
    },
    Options {
        id: String,
        routes: Vec<String>,
        speed: String,
    },
    Replace {
        id: String,
        url: String,
        sha: String,
        show_sha: bool,
        mismatch_sent: bool,
    },
    Torrent(Box<TorrentDialog>),
}

struct TorrentDialog {
    id: String,
    choosing: bool,
    tab: &'static str,
    requested: Option<Instant>,
    priorities: Vec<u8>,
    down: String,
    up: String,
    ratio_mode: String,
    ratio: String,
    filter: String,
    files: Option<TorrentFileTree>,
}

impl TorrentDialog {
    fn new(item: &Value, choosing: bool) -> Box<Self> {
        let limit = |key| {
            let n = number(item, key);
            if n == 0 {
                String::new()
            } else {
                (n as f64 / 1024.0).to_string()
            }
        };
        let ratio = item["ratio_limit"].as_f64();
        Box::new(Self {
            id: string(item, "id").to_owned(),
            choosing,
            tab: if choosing { "files" } else { "overview" },
            requested: None,
            priorities: Vec::new(),
            down: limit("down_limit"),
            up: limit("up_limit"),
            ratio_mode: match ratio {
                None => "global",
                Some(v) if v < 0.0 => "never",
                Some(_) => "at",
            }
            .to_owned(),
            ratio: ratio.filter(|v| *v >= 0.0).unwrap_or(1.0).to_string(),
            filter: String::new(),
            files: None,
        })
    }
}

pub struct TransferPages {
    // @personal-begin
    query: String,
    category: String,
    search_sort: String,
    saved: bool,
    history_open: bool,
    search_settings: bool,
    search_download: Option<(Value, Vec<String>)>,
    settings_requested: bool,
    indexer: Option<IndexerEdit>,
    // @personal-end
    source: String,
    submitted: Vec<String>,
    await_file: Option<(String, Instant)>,
    reveal_fallback: Option<String>,
    routes: Vec<String>,
    finder: String,
    queue_filter: String,
    queue_order: String,
    selected: HashSet<String>,
    download_dialog: Option<DownloadDialog>,
    recent_folders: Vec<String>,
}

impl Default for TransferPages {
    fn default() -> Self {
        Self {
            // @personal-begin
            query: String::new(),
            category: "all".to_owned(),
            search_sort: "seeders".to_owned(),
            saved: false,
            history_open: false,
            search_settings: false,
            search_download: None,
            settings_requested: false,
            indexer: None,
            // @personal-end
            source: String::new(),
            submitted: Vec::new(),
            await_file: None,
            reveal_fallback: None,
            routes: Vec::new(),
            finder: String::new(),
            queue_filter: "all".to_owned(),
            queue_order: "date".to_owned(),
            selected: HashSet::new(),
            download_dialog: None,
            recent_folders: Vec::new(),
        }
    }
}

impl TransferPages {
    // @personal-begin
    pub fn search(&mut self, ui: &mut Ui, state: &Value, out: &mut Vec<Action>) {
        let colors = palette(ui);
        let search = &state["search"];
        let cfg = &search["settings"];
        if cfg.is_null() && !self.settings_requested {
            self.settings_requested = true;
            fire(out, "search_settings", json!({}));
        }
        if state["transfer"]["openDownloads"] == true {
            self.search_download = None;
            fire(out, "transfer_ack", json!({"navigation":true}));
            nav(out, "downloads");
        }
        let safe = cfg["safe"] != false;
        if safe && self.category == "porn" {
            self.category = "all".to_owned();
        }
        let categories: Vec<_> = CATEGORIES
            .iter()
            .copied()
            .filter(|(id, _)| !safe || *id != "porn")
            .collect();
        let sites = array(cfg, "providers")
            .iter()
            .filter(|p| p["on"] == true && (!safe || p["nsfw"] != true))
            .count()
            + array(cfg, "indexers")
                .iter()
                .filter(|i| i["on"] == true)
                .count();
        let results = array(search, "hits");
        let bookmarks = array(cfg, "bookmarks");
        let allowed = |hit: &Value| !safe || safe_hit(hit, cfg);
        let mut shown: Vec<_> = if self.saved { bookmarks } else { results }
            .iter()
            .filter(|h| allowed(h))
            .collect();
        shown.sort_by(|a, b| sort_hits(a, b, &self.search_sort));
        let count = bookmarks.iter().filter(|h| allowed(h)).count();
        let busy = search["busy"] == true;
        let mut requested = None;
        card(ui, |ui| {
            let input = ui
                .horizontal_wrapped(|ui| {
                    let noun = if sites == 1 { "source" } else { "sources" };
                    let sites_label = format!("{sites} {noun}");
                    let mut sites_text = egui::text::LayoutJob::default();
                    sites_text.append(
                        &sites.to_string(),
                        0.0,
                        type_format(numeric_font(14.0, true), colors.fg, 20.0, -0.28),
                    );
                    sites_text.append(
                        noun,
                        8.0,
                        type_format(medium_font(14.0), colors.fg, 20.0, 0.0),
                    );
                    let sites_galley = ui.fonts_mut(|fonts| fonts.layout_job(sites_text));
                    let sites_width = (sites_galley.size().x + 56.0).max(104.0);
                    let search_label = if busy { "Searching…" } else { "Search" };
                    let search_width = ui
                        .painter()
                        .layout_no_wrap(search_label.to_owned(), medium_font(14.0), colors.fg)
                        .size()
                        .x
                        + 56.0;
                    let input_width = (ui.available_width()
                        - (144.0 + sites_width + search_width + 24.0))
                        .max(150.0);
                    let input = field_style(ui, |ui| {
                        ui.add_sized(
                            [input_width, 36.0],
                            TextEdit::singleline(&mut self.query)
                                .desired_width((input_width - 48.0).max(80.0))
                                .margin(Margin {
                                    left: 35,
                                    right: 12,
                                    top: 8,
                                    bottom: 8,
                                })
                                .font(FontId::proportional(14.0))
                                .vertical_align(Align::Center)
                                .hint_text(regular_text(
                                    "Search torrents",
                                    colors.faint,
                                    14.0,
                                    20.0,
                                )),
                        )
                    })
                    .on_hover_text("Enter words to find torrents.");
                    paint_transfer_icon(
                        ui.painter(),
                        input.rect.left_center() + vec2(19.0, 0.0),
                        Icon::Find,
                        colors.faint,
                    );
                    if input.gained_focus() || input.clicked() {
                        self.history_open = true;
                    }
                    combo_sized(
                        ui,
                        "torrent-category",
                        &mut self.category,
                        &categories,
                        144.0,
                        "Only ask the sites that have this kind of torrent.",
                    );
                    if painted_button(
                        ui,
                        ButtonLabel {
                            text: &sites_label,
                            galley: Some(sites_galley),
                            min_width: 104.0,
                        },
                        Some(Icon::Settings),
                        true,
                        false,
                        36.0,
                        "Sites, your own indexers, Safe mode and DNS.",
                    )
                    .clicked()
                    {
                        self.search_settings = true;
                        self.history_open = false;
                    }
                    let ready = !self.query.trim().is_empty() && sites > 0 && !busy;
                    let search_tip = if sites == 0 {
                        "Switch on at least one site first."
                    } else if !usable(state) {
                        "No network is up, so the search may not get out."
                    } else {
                        "Ask every site you switched on, all at once."
                    };
                    if styled_button(
                        ui,
                        search_label,
                        Some(Icon::Find),
                        ready,
                        true,
                        36.0,
                        search_tip,
                    )
                    .clicked()
                        || ready
                            && input.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        requested = Some(self.query.clone());
                    }
                    input
                })
                .inner;
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.history_open = false;
            }
            if self.history_open && requested.is_none() {
                let query = self.query.to_lowercase();
                let history: Vec<_> = array(cfg, "history")
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|entry| query.is_empty() || entry.to_lowercase().contains(&query))
                    .take(8)
                    .collect();
                if !history.is_empty() {
                    egui::Popup::from_response(&input)
                        .id(input.id.with("search-history"))
                        .open_bool(&mut self.history_open)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .gap(6.0)
                        .width(input.rect.width())
                        .frame(Frame::popup(ui.style()))
                        .show(|ui| {
                            for entry in history {
                                ui.horizontal(|ui| {
                                    if styled_button(
                                        ui,
                                        entry,
                                        Some(Icon::History),
                                        sites > 0 && !busy,
                                        false,
                                        32.0,
                                        "Search for these words again.",
                                    )
                                    .clicked()
                                    {
                                        requested = Some(entry.to_owned());
                                    }
                                    if icon_button(
                                        ui,
                                        Icon::Close,
                                        true,
                                        "Remove this search from history.",
                                    )
                                    .clicked()
                                    {
                                        fire(out, "forget_search", json!({"query":entry}));
                                    }
                                });
                            }
                        });
                }
            }
            if !usable(state) {
                ui.horizontal_wrapped(|ui| {
                    warning(ui, "No network is up. A search may not get out.");
                    if button(ui, "Open Networks", "Switch on or add a network").clicked() {
                        nav(out, "networks");
                    }
                });
            }
            if let Some(err) = search["settingsError"].as_str() {
                warning(ui, err);
                if button(
                    ui,
                    "Retry settings",
                    "Try loading the search settings again",
                )
                .clicked()
                {
                    fire(out, "search_settings", json!({}));
                }
            }
            if !self.saved && search["searched"] == true {
                let asked = array(search, "asked").len();
                let errors = array(search, "errors");
                muted(
                    ui,
                    format!(
                        "{} results · {} of {asked} sites answered",
                        shown.len(),
                        asked.saturating_sub(errors.len())
                    ),
                );
                for error in errors {
                    warning(ui, format!("{} didn’t answer", string(error, "provider")));
                    muted(ui, string(error, "message"));
                }
            }
        });
        if let Some(query) = requested {
            self.query = query;
            self.saved = false;
            self.history_open = false;
            fire(
                out,
                "search",
                json!({"query":self.query.trim(),"category":self.category}),
            );
        }
        ui.add_space(18.0);
        let toolbar = ui.available_width();
        ui.horizontal(|ui| {
            Frame::new()
                .fill(colors.raised)
                .corner_radius(6)
                .inner_margin(Margin::same(2))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.spacing_mut().button_padding.x = 12.0;
                    for (saved, label, tip) in [
                        (false, "Results", "Show search results."),
                        (true, "Saved ", "Show saved bookmarks."),
                    ] {
                        let active = self.saved == saved;
                        let mut text = egui::text::LayoutJob::default();
                        text.append(
                            label,
                            0.0,
                            type_format(
                                FontId::proportional(13.0),
                                if active { Color32::BLACK } else { colors.muted },
                                19.5,
                                0.0,
                            ),
                        );
                        if saved {
                            text.append(
                                &count.to_string(),
                                0.0,
                                type_format(
                                    numeric_font(13.0, false),
                                    if active {
                                        Color32::from_gray(45)
                                    } else {
                                        colors.faint
                                    },
                                    19.5,
                                    -0.26,
                                ),
                            );
                        }
                        if ui
                            .add(
                                Button::new(text)
                                    .min_size(vec2(0.0, 28.0))
                                    .corner_radius(6)
                                    .fill(if active {
                                        colors.fg
                                    } else {
                                        Color32::TRANSPARENT
                                    })
                                    .stroke(Stroke::NONE),
                            )
                            .on_hover_text(tip)
                            .clicked()
                        {
                            self.saved = saved;
                        }
                    }
                });
            if self.saved {
                if styled_button(
                    ui,
                    "Export",
                    Some(Icon::Download),
                    true,
                    false,
                    32.0,
                    "Save your bookmarks to a file.",
                )
                .clicked()
                {
                    if let Some(path) = pick_path(Picker::ExportBookmarks, None) {
                        fire(out, "export_bookmarks", json!({"path":path}));
                    }
                }
                if styled_button(
                    ui,
                    "Import",
                    Some(Icon::Upload),
                    true,
                    false,
                    32.0,
                    "Add bookmarks from an exported file.",
                )
                .clicked()
                {
                    if let Some(path) = pick_path(Picker::Bookmarks, None) {
                        match read_text_limited(&path, 8 * 1024 * 1024) {
                            Ok(data) => fire(out, "import_bookmarks", json!({"data":data})),
                            Err(_) => fire(
                                out,
                                "transfer_notice",
                                json!({"message":"Couldn’t read that bookmarks file."}),
                            ),
                        }
                    }
                }
            }
            if toolbar > 460.0 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    combo_sized(
                        ui,
                        "torrent-sort",
                        &mut self.search_sort,
                        SEARCH_ORDERS,
                        160.0,
                        "Order the list.",
                    );
                });
            }
        });
        if toolbar <= 460.0 {
            combo_sized(
                ui,
                "torrent-sort",
                &mut self.search_sort,
                SEARCH_ORDERS,
                160.0,
                "Order the list.",
            );
        }
        ui.add_space(6.0);
        if shown.is_empty() {
            let searched = search["searched"] == true;
            if self.saved || searched && !busy {
                card(ui, |ui| {
                    ui.add_space(27.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(if self.saved {
                                "Nothing saved yet. Use the bookmark on a result to keep it here."
                            } else {
                                "Nothing found. Try fewer words, another category, or more sites."
                            })
                            .color(colors.muted),
                        )
                    });
                    ui.add_space(27.0);
                });
            } else if !busy {
                ui.add_space(64.0);
                ui.vertical_centered(|ui| {
                    ui.label(regular_text(
                        "Results show up here, most seeded first.",
                        colors.faint,
                        14.0,
                        20.0,
                    ));
                });
            }
        } else {
            let narrow = ui.available_width() < 475.0;
            let row_height = if narrow { 104.0 } else { 68.0 };
            let saved: HashSet<_> = bookmarks.iter().map(hit_key).collect();
            let mut download = None;
            ui.spacing_mut().item_spacing.y = 8.0;
            ScrollArea::vertical()
                .id_salt("torrent-search-results")
                .auto_shrink([false, false])
                .show_rows(ui, row_height, shown.len(), |ui, range| {
                    for hit in &shown[range] {
                        ui.push_id(hit_key(hit), |ui| {
                            Frame::new()
                                .fill(colors.surface.gamma_multiply(0.84))
                                .stroke(Stroke::new(1.0_f32, colors.line))
                                .corner_radius(6)
                                .inner_margin(Margin::symmetric(15, 10))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    let (body, _) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), row_height - 22.0),
                                        Sense::hover(),
                                    );
                                    let mut controls_box = body;
                                    if narrow {
                                        controls_box.min.y += 48.0;
                                    }
                                    let mut controls = ui.new_child(
                                        UiBuilder::new()
                                            .id_salt("actions")
                                            .max_rect(controls_box)
                                            .layout(Layout::right_to_left(Align::Center)),
                                    );
                                    controls.spacing_mut().item_spacing.x = 5.0;
                                    let magnet = string(hit, "magnet");
                                    let busy = state["transfer"]["busyDownload"] == true;
                                    let downloading =
                                        hit_key(hit) == string(&state["transfer"], "addingKey");
                                    if styled_button(
                                        &mut controls,
                                        if busy && downloading {
                                            "Adding…"
                                        } else {
                                            "Download"
                                        },
                                        Some(Icon::Download),
                                        !busy,
                                        false,
                                        32.0,
                                        if magnet.is_empty() {
                                            "Choose networks, then fetch the torrent from its site."
                                        } else {
                                            "Choose networks before fetching the torrent’s file list."
                                        },
                                    )
                                    .clicked()
                                    {
                                        download = Some(*hit);
                                    }
                                    let details = string(hit, "details");
                                    if state["live"] == true && http_url(details) {
                                        if icon_button(
                                            &mut controls,
                                            Icon::Site,
                                            true,
                                            "Open the torrent’s page on the site.",
                                        )
                                        .clicked()
                                        {
                                            fire(out, "open_web", json!({"url":details}));
                                        }
                                    } else {
                                        controls.add_space(32.0);
                                    }
                                    if magnet.starts_with("magnet:") {
                                        if icon_button(
                                            &mut controls,
                                            Icon::Copy,
                                            true,
                                            "Copy the magnet link.",
                                        )
                                        .clicked()
                                        {
                                            controls.ctx().copy_text(magnet.to_owned());
                                            fire(
                                                out,
                                                "transfer_notice",
                                                json!({"message":"Magnet copied."}),
                                            );
                                        }
                                    } else {
                                        controls.add_space(32.0);
                                    }
                                    let saved = saved.contains(hit_key(hit));
                                    if icon_button(
                                        &mut controls,
                                        if saved {
                                            Icon::BookmarkFilled
                                        } else {
                                            Icon::Bookmark
                                        },
                                        true,
                                        if saved {
                                            "Remove from Saved."
                                        } else {
                                            "Save it for later."
                                        },
                                    )
                                    .clicked()
                                    {
                                        fire(out, "bookmark", json!({"hit":hit,"on":!saved}));
                                    }
                                    let text_box = Rect::from_min_max(
                                        body.min,
                                        pos2(
                                            if narrow {
                                                body.right()
                                            } else {
                                                (controls.min_rect().left() - 8.0)
                                                    .max(body.left() + 80.0)
                                            },
                                            if narrow {
                                                body.top() + 44.0
                                            } else {
                                                body.bottom()
                                            },
                                        ),
                                    );
                                    let mut info = ui.new_child(
                                        UiBuilder::new()
                                            .id_salt("metadata")
                                            .max_rect(text_box)
                                            .layout(Layout::top_down(Align::Min)),
                                    );
                                    info.spacing_mut().item_spacing.y = 3.0;
                                    let title = string(hit, "name");
                                    info.add(
                                        Label::new(regular_text(title, colors.fg, 14.0, 20.0))
                                            .truncate(),
                                    )
                                    .on_hover_text(title);
                                    search_metadata_row(&mut info, hit);
                                });
                        });
                    }
                });
            if let Some(hit) = download {
                self.search_download = Some((hit.clone(), Vec::new()));
            }
        }
        if let Some((hit, routes)) = &mut self.search_download {
            let links = array(state, "links");
            let (close, dismissed) = modal(
                ui,
                "search-download-networks",
                "New torrent",
                420.0,
                |ui| {
                    ui.label(string(hit, "name"));
                    route_picker(ui, "search-hit-route", routes, links);
                    let blocked = removed_route(routes, links);
                    if blocked {
                        warning(ui, "A selected network was removed. Choose another network or All networks.");
                    }
                    ui.horizontal_wrapped(|ui| {
                    let cancel = button(ui, "Cancel", "Return to the search results").clicked();
                    if button_enabled(ui, "Download", !blocked, "Fetch the file list using the selected networks.").clicked() {
                        let dir = if state["settings"]["askDownloadFolder"] == true {
                            let Some(dir) = pick_path(Picker::Folder, Some(Path::new(default_dir(state)))) else {
                                return false;
                            };
                            Some(dir)
                        } else {
                            None
                        };
                        let warning = string(hit, "warning");
                        if !warning.is_empty() {
                            fire(out, "transfer_notice", json!({"message":warning}));
                        }
                        fire(
                            out,
                            "download_hit",
                            json!({
                                "magnet":hit["magnet"],"page":hit["magnetPage"],"providerId":hit["providerId"],
                                "pageKey":hit["magnetPageKey"],"name":hit["name"],"dir":dir,"networks":routes,
                                "chooseFiles":true,"hitKey":hit_key(hit)
                            }),
                        );
                        return true;
                    }
                    cancel
                }).inner
                },
            );
            if close || dismissed {
                self.search_download = None;
            }
        }
        if self.search_settings {
            self.search_config(ui, cfg, &state["transfer"], state["live"] == true, out);
        }
    }
    fn search_config(&mut self, ui: &Ui, cfg: &Value, transfer: &Value, live: bool, out: &mut Vec<Action>) {
        if self.indexer.as_ref().is_some_and(|draft| draft.pending)
            && transfer["indexerSave"] == true
        {
            self.indexer = None;
            fire(out, "transfer_ack", json!({"indexerSave":true}));
        }
        if let Some(indexer) = &mut self.indexer {
            if indexer.pending && transfer["indexerSave"] == false {
                indexer.pending = false;
                fire(out, "transfer_ack", json!({"indexerSave":true}));
            }
            let edit = indexer.id.is_some();
            let (close, dismissed) = modal_window(
                ui,
                "search-indexer-editor",
                if edit {
                    "Edit Torznab indexer"
                } else {
                    "Add a Torznab indexer"
                },
                470.0,
                !indexer.pending,
                |ui| {
                    muted(
                        ui,
                        "Copy the Torznab feed address and API key from Jackett or Prowlarr.",
                    );
                    ui.add_enabled_ui(!indexer.pending, |ui| {
                        text(
                            ui,
                            "Name",
                            &mut indexer.name,
                            "Name shown in search settings",
                            false,
                        );
                        text(
                            ui,
                            "Torznab address",
                            &mut indexer.url,
                            "HTTP or HTTPS Torznab feed address",
                            false,
                        );
                        text(
                            ui,
                            "API key",
                            &mut indexer.key,
                            if edit {
                                "Leave blank to keep the key for this site"
                            } else {
                                "API key from your indexer"
                            },
                            true,
                        );
                    });
                    ui.horizontal(|ui| {
                    let cancel = button_enabled(ui, "Cancel", !indexer.pending, "Close without changing this indexer").clicked();
                    let ready = !indexer.pending && !indexer.name.trim().is_empty() && http_url(indexer.url.trim()) && (edit || !indexer.key.trim().is_empty());
                    if button_enabled(ui, if indexer.pending { "Checking…" } else { "Check and save" }, ready,
                        "Check the Torznab endpoint and save this indexer").clicked() {
                        fire(out, "transfer_ack", json!({"indexerSave":true}));
                        fire(out, "save_indexer", json!({"id":indexer.id,"name":indexer.name.trim(),"url":indexer.url.trim(),"apiKey":indexer.key.trim()}));
                        indexer.pending = true;
                    }
                    cancel
                }).inner
                },
            );
            if close || dismissed && !indexer.pending {
                self.indexer = None;
            }
            return;
        }
        let (close, dismissed) = modal(
            ui,
            "torrent-search-config",
            "Search settings",
            590.0,
            |ui| {
                muted(
                    ui,
                    "Choose the sites and indexers each torrent search asks.",
                );
                ScrollArea::vertical().id_salt("torrent-search-config-scroll").max_height(380.0).show(ui, |ui| {
                let safe = cfg["safe"] != false;
                ui.label(RichText::new("Your indexers").strong());
                muted(ui, "Jackett, Prowlarr or another Torznab indexer. Local network indexers are reached directly.");
                for indexer in array(cfg, "indexers") {
                    ui.push_id(string(indexer, "id"), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let name = string(indexer, "name");
                            let mut enabled = indexer["on"] == true;
                            if ui.checkbox(&mut enabled, name).on_hover_text(format!("Include {name} in searches")).changed() {
                                fire(out, "set_indexer_on", json!({"id":indexer["id"],"on":enabled}));
                            }
                            if button(ui, "Edit", "Change this Torznab indexer’s address or key").clicked() {
                                self.indexer = Some(IndexerEdit {
                                    id: Some(string(indexer, "id").to_owned()), name: name.to_owned(),
                                    url: string(indexer, "url").to_owned(), key: String::new(), pending: false,
                                });
                            }
                            if button(ui, "Remove", "Remove this indexer from torrent searches").clicked() {
                                fire(out, "remove_indexer", json!({"id":indexer["id"]}));
                            }
                        });
                        muted(ui, format!("{}{}", string(indexer, "url"), if indexer["local"] == true { " · local network" } else { "" }));
                    });
                }
                if button(ui, "Add a Torznab indexer", "Configure a private Jackett, Prowlarr or Torznab endpoint").clicked() {
                    self.indexer = Some(IndexerEdit { id: None, name: String::new(), url: String::new(), key: String::new(), pending: false });
                }
                ui.horizontal_wrapped(|ui| {
                    if button_enabled(ui, "Import ZIP or JSON", live, "Import provider definitions. Review each site before enabling it.").clicked() {
                        if let Some(path) = pick_path(Picker::ImportProviders, None) {
                            fire(out, "import_indexers_file", json!({"path": path}));
                        }
                    }
                    let can_export = live && (!array(cfg, "indexers").is_empty() || !array(cfg, "providers").is_empty());
                    for (label, picker) in [("Export ZIP", Picker::ExportProviders), ("Export JSON", Picker::ExportProvidersJson)] {
                        if button_enabled(ui, label, can_export, "Share definitions without API keys, history or enabled settings.").clicked() {
                            if let Some(path) = pick_path(picker, None) {
                                fire(out, "export_indexers_file", json!({"path": path}));
                            }
                        }
                    }
                });
                ui.separator();
                let mut safe = safe;
                if ui.checkbox(&mut safe, "Safe mode").on_hover_text("Hide adult sites and torrent results").changed() {
                    fire(out, "set_search_options", json!({"safe":safe}));
                }
                let mut history = cfg["keepHistory"] != false;
                if ui.checkbox(&mut history, "Remember searches").on_hover_text("Keep recent searches. Turning this off clears them.").changed() {
                    fire(out, "set_search_options", json!({"keepHistory":history}));
                }
                if !array(cfg, "history").is_empty() && button(ui, "Clear search history", "Forget all recent searches").clicked() {
                    fire(out, "forget_search", json!({}));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label("DNS for searches");
                    let mut options = vec![("off", "Through the tunnel")];
                    options.extend(array(cfg, "dohServers").iter().map(|row| (string(row, "id"), string(row, "name"))));
                    let before = cfg["doh"].as_str().unwrap_or("off");
                    let mut value = before.to_owned();
                    combo(ui, "torrent-search-dns", &mut value, &options, "Choose which DNS server looks up search sites");
                    if value != before { fire(out, "set_search_options", json!({"doh":value})); }
                });
                for group in ["General", "Anime", "Adult"] {
                    if group == "Adult" && safe { continue; }
                    let group_rows = array(cfg, "providers").iter().filter(|p| {
                        let special = p["nsfw"] == true;
                        let anime = array(p, "categories") == [json!("anime")]
                            || matches!(string(p, "id"), "nyaa" | "anirena" | "dmhy");
                        group == if special { "Adult" } else if anime { "Anime" } else { "General" }
                    }).collect::<Vec<_>>();
                    if group_rows.is_empty() { continue; }
                    ui.label(RichText::new(group).strong());
                    for provider in group_rows {
                        let name = string(provider, "name");
                        let mut enabled = provider["on"] == true;
                        let response = ui.checkbox(&mut enabled, name).on_hover_text(format!("Include {name} in torrent searches"));
                        let note = string(provider, "note");
                        if !note.is_empty() { muted(ui, note); }
                        if response.changed() {
                            fire(out, "set_search_provider", json!({"id":provider["id"],"on":enabled}));
                        }
                    }
                    ui.add_space(7.0);
                }
            });
                button(ui, "Done", "Close search settings").clicked()
            },
        );
        if close || dismissed {
            self.search_settings = false;
        }
    }
    // @personal-end

    pub(crate) fn torrent_detail_open(&self) -> bool {
        matches!(self.download_dialog, Some(DownloadDialog::Torrent(_)))
    }

    pub(crate) fn torrent_backdrop<'a>(&self, state: &'a Value) -> Option<(&'a Value, &'a Value)> {
        static NO_PEER_DATA: Value = Value::Null;

        let transfer = &state["transfer"];
        let (id, show_peers) = match &self.download_dialog {
            Some(DownloadDialog::Torrent(draft)) => (
                draft.id.as_str(),
                !draft.choosing && matches!(draft.tab, "overview" | "peers"),
            ),
            None => (array(transfer, "autoFiles").first()?.as_str()?, false),
            _ => return None,
        };
        let item = array(state, "downloads")
            .iter()
            .find(|item| item["id"] == id)?;
        let details = &transfer["detail"];
        let data = if show_peers
            && details["id"] == id
            && matches!(string(details, "section"), "overview" | "peers")
        {
            &details["data"]
        } else {
            &NO_PEER_DATA
        };
        Some((item, data))
    }

    pub fn downloads(&mut self, ui: &mut Ui, state: &Value, out: &mut Vec<Action>) {
        let colors = palette(ui);
        let items = array(state, "downloads");
        let links = array(state, "links");
        let transfer = &state["transfer"];
        // @personal-begin
        let busy = transfer["busyDownload"] == true || !self.submitted.is_empty();
        // @personal-end
        // @public: let busy = !self.submitted.is_empty();

        if transfer["openDownloads"] == true {
            fire(out, "transfer_ack", json!({"navigation":true}));
        }
        if self.download_dialog.is_none() {
            if let Some(id) = array(transfer, "autoFiles").first().and_then(Value::as_str) {
                if let Some(item) = items.iter().find(|d| d["id"] == id) {
                    self.download_dialog =
                        Some(DownloadDialog::Torrent(TorrentDialog::new(item, true)));
                    self.await_file = None;
                    fire(out, "transfer_ack", json!({"files":id}));
                } else {
                    let since = self
                        .await_file
                        .get_or_insert_with(|| (id.to_owned(), Instant::now()));
                    if since.0 != id {
                        *since = (id.to_owned(), Instant::now());
                    }
                    if since.1.elapsed() >= Duration::from_secs(6) {
                        fire(out, "transfer_ack", json!({"files":id}));
                        self.await_file = None;
                    }
                }
            }
        }
        if let Some(id) = transfer["reveal"]["fallbackId"].as_str() {
            if self.reveal_fallback.as_deref() != Some(id) {
                self.reveal_fallback = Some(id.to_owned());
                fire(out, "download_path", json!({"id":id}));
            }
        } else {
            self.reveal_fallback = None;
        }
        if let Some(path) = transfer["reveal"]["path"].as_str() {
            let (close, dismissed) = modal(ui, "download-location", "File location", 510.0, |ui| {
                if let Some(reason) = transfer["reveal"]["note"].as_str() {
                    muted(ui, reason);
                }
                ui.label(path);
                ui.horizontal(|ui| {
                    if button(
                        ui,
                        "Copy path",
                        "Copy the resolved file path to the clipboard",
                    )
                    .clicked()
                    {
                        ui.ctx().copy_text(path.to_owned());
                    }
                    button(ui, "Done", "Close the file location").clicked()
                })
                .inner
            });
            if close || dismissed {
                fire(out, "transfer_ack", json!({"reveal":true}));
            }
        }

        if let Some(results) = transfer["sourceResults"]
            .as_object()
            .filter(|_| !self.submitted.is_empty())
        {
            if self
                .submitted
                .iter()
                .all(|source| results.contains_key(source))
            {
                self.source = self
                    .submitted
                    .iter()
                    .filter(|source| results[*source] == false)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n");
                self.submitted.clear();
                fire(out, "transfer_ack", json!({"results":true}));
            }
        }

        if self.torrent_detail_open() {
            self.show_download_dialog(ui, state, out);
            return;
        }

        let sources = source_list(&self.source);
        let blocked = removed_route(&self.routes, links);
        let usable = usable(state);
        let ask = state["settings"]["askDownloadFolder"] == true;
        let source_id = ui.make_persistent_id("download-sources-input");
        let find_id = ui.make_persistent_id("download-find-input");
        let shortcut = |ui: &Ui, key| {
            ui.input_mut(|input| {
                input.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, key))
            })
        };
        if self.download_dialog.is_none() && transfer["reveal"].is_null() {
            if shortcut(ui, egui::Key::F) {
                ui.memory_mut(|m| m.request_focus(find_id));
            }
            if shortcut(ui, egui::Key::L) {
                ui.memory_mut(|m| m.request_focus(source_id));
            }
        }
        card(ui, |ui| {
            let wide = ui.available_width() >= 590.0;
            let mut open_file = false;
            let mut review = false;
            let mut add = false;
            let ready = !busy && !sources.is_empty() && !blocked && usable;
            let row = |ui: &mut Ui, this: &mut Self| {
                let width = if wide {
                    (ui.available_width() - if ask { 390.0 } else { 485.0 }).max(145.0)
                } else {
                    ui.available_width()
                };
                let hint = if width < 220.0 {
                    "Link or magnet"
                } else if width < 340.0 {
                    "Paste a link or magnet"
                } else {
                    "Paste a download link or a magnet link"
                };
                let response = field_style(ui, |ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        ui.add_sized(
                            [width, 36.0],
                            TextEdit::multiline(&mut this.source)
                                .id(source_id)
                                .desired_rows(1)
                                .desired_width((width - 48.0).max(80.0))
                                .font(FontId::proportional(14.0))
                                .vertical_align(Align::Center)
                                .hint_text(regular_text(hint, colors.faint, 14.0, 20.0))
                                .margin(Margin {
                                    left: 35,
                                    right: 12,
                                    top: 9,
                                    bottom: 7,
                                })
                                .return_key(Some(egui::KeyboardShortcut::new(
                                    egui::Modifiers::SHIFT,
                                    egui::Key::Enter,
                                ))),
                        )
                    })
                    .inner
                })
                .on_hover_text("Paste one or more download links (Ctrl+L)");
                paint_transfer_icon(
                    ui.painter(),
                    response.rect.left_center() + vec2(19.0, 0.0),
                    Icon::Link,
                    colors.faint,
                );
                response.has_focus()
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
            };
            let mut actions = |ui: &mut Ui, this: &mut Self| {
                route_picker(ui, "new-download-networks", &mut this.routes, links);
                open_file = styled_button(
                    ui,
                    "Open file",
                    Some(Icon::FileUp),
                    !busy,
                    false,
                    36.0,
                    "Open a .torrent or review a .meta4 Metalink file.",
                )
                .clicked();
                review = !ask
                    && styled_button(
                        ui,
                        "Review",
                        None,
                        ready,
                        false,
                        36.0,
                        "Review name, folder and network usage before starting",
                    )
                    .clicked();
                add = styled_button(ui, if busy { "Adding…" } else { "Download" }, Some(Icon::Download),
                    ready, true, 36.0, if usable {
                        "Add it. A magnet first fetches the torrent’s file list so you can choose files."
                    } else { "No network is up yet. Add one on the Networks page." }).clicked();
            };
            let enter = if wide {
                ui.horizontal(|ui| {
                    let enter = row(ui, self);
                    actions(ui, self);
                    enter
                })
                .inner
            } else {
                let enter = row(ui, self);
                ui.horizontal_wrapped(|ui| actions(ui, self));
                enter
            };
            if open_file {
                match choose_download_file() {
                    Ok(Some(path)) => self.open_download_file(state, out, &path),
                    Ok(None) => {}
                    Err(message) => fire(out, "transfer_notice", json!({"message":message})),
                }
            }
            if review || (add || enter && ready) && (ask || sources.len() > 1) {
                self.review(sources.clone(), state);
            } else if add || enter && ready {
                self.submit(out, &sources, None, None, &self.routes.clone());
            }
            if !open_file && !busy && self.download_dialog.is_none() {
                if let Some(path) = ui.input(|i| {
                    i.raw
                        .dropped_files
                        .iter()
                        .filter_map(|file| file.path.as_ref())
                        .find(|path| {
                            path.extension().is_some_and(|ext| {
                                ext.eq_ignore_ascii_case("torrent")
                                    || ext.eq_ignore_ascii_case("meta4")
                            })
                        })
                        .cloned()
                }) {
                    self.open_download_file(state, out, &path);
                }
            }
            if blocked {
                warning(
                    ui,
                    "A selected network was removed. Choose another network or All networks.",
                );
            }
            if !usable {
                ui.horizontal_wrapped(|ui| {
                    warning(ui, "No network is up.");
                    if ui
                        .link("Add or switch on a network")
                        .on_hover_text("Open Networks")
                        .clicked()
                    {
                        nav(out, "networks");
                    }
                });
            }
            ui.add_space(12.0);
            let mut destination = egui::text::LayoutJob::default();
            let faint_text = || type_format(FontId::proportional(12.0), colors.faint, 16.0, 0.0);
            let data_text = |ink| type_format(numeric_font(12.0, false), ink, 16.0, -0.24);
            destination.append("Saving to ", 0.0, faint_text());
            destination.append(default_dir(state), 0.0, data_text(colors.muted));
            if let Some(free) = state["settings"]["downloadFree"].as_u64() {
                destination.append(" · ", 0.0, faint_text());
                let free_ink = if free < 2 * 1024_u64.pow(3) {
                    AMBER
                } else {
                    colors.muted
                };
                destination.append(
                    &format!("{} free", fmt_size(free)),
                    0.0,
                    data_text(free_ink),
                );
            }
            destination.append(". Change it in Settings.", 0.0, faint_text());
            if state["live"] == true && ui.link("Send NZB to SABnzbd")
                .on_hover_text("Send an NZB file to a SABnzbd service on this computer.")
                .clicked()
            {
                self.download_dialog = Some(DownloadDialog::Usenet {
                    address: "http://127.0.0.1:8080/api".to_owned(),
                    key: String::new(),
                });
            }
            if ui
                .add(Label::new(destination).sense(Sense::click()))
                .on_hover_text("Change the default download folder")
                .clicked()
            {
                nav(out, "settings");
            }
        });
        if !self.selected.is_empty() {
            let live_ids: HashSet<_> = items.iter().map(|item| string(item, "id")).collect();
            self.selected.retain(|id| live_ids.contains(id.as_str()));
        }
        ui.add_space(10.0);
        let filtered = self.finder.trim().to_lowercase();
        let queued: Vec<_> = if self.queue_order == "queue" {
            sorted_downloads(items, "", "queued", "queue")
                .into_iter()
                .filter(|d| number(d, "queue_pos") > 0)
                .map(|d| string(d, "id"))
                .collect()
        } else {
            Vec::new()
        };
        let mut select_all = false;
        let compact_filters = ui.available_width() < 900.0;
        ui.horizontal_wrapped(|ui| {
            if compact_filters {
                ui.spacing_mut().item_spacing.x = 6.0;
            }
            let input_width = if compact_filters { 155.0 } else { 208.0 };
            let filter = field_style(ui, |ui| {
                ui.add_sized(
                    [input_width, 36.0],
                    TextEdit::singleline(&mut self.finder)
                        .id(find_id)
                        .desired_width(input_width - 26.0)
                        .font(FontId::proportional(14.0))
                        .vertical_align(Align::Center)
                        .margin(Margin {
                            left: 12,
                            right: 12,
                            top: 9,
                            bottom: 7,
                        })
                        .hint_text(regular_text("Find downloads", colors.faint, 14.0, 20.0)),
                )
            })
            .on_hover_text("Filter downloads by filename (Ctrl+F)");
            combo_sized(
                ui,
                "download-filter",
                &mut self.queue_filter,
                DOWNLOAD_FILTERS,
                if compact_filters { 116.0 } else { 126.0 },
                "Filter by download status or type",
            );
            combo_sized(
                ui,
                "download-sort",
                &mut self.queue_order,
                DOWNLOAD_ORDERS,
                if compact_filters { 105.0 } else { 134.0 },
                "Choose the queue sort order",
            );
            for (op, name, tip) in [
                (
                    "pause",
                    "Pause all",
                    "Pause active downloads and stop sharing",
                ),
                (
                    "resume",
                    "Resume all",
                    "Continue paused downloads and sharing",
                ),
                (
                    "clear",
                    "Clear completed",
                    "Remove finished entries while keeping downloaded files and active seeds",
                ),
            ] {
                if button(ui, name, tip).clicked() {
                    fire(out, "all_downloads", json!({"action":op}));
                }
            }
            select_all = button_enabled(
                ui,
                "Select visible",
                !items.is_empty(),
                "Select every download in this view (Ctrl+A)",
            )
            .clicked()
                || (self.download_dialog.is_none()
                    && !filter.has_focus()
                    && !ui.memory(|m| m.has_focus(source_id))
                    && shortcut(ui, egui::Key::A));
        });
        let visible = sorted_downloads(items, &filtered, &self.queue_filter, &self.queue_order);
        if select_all {
            self.selected = visible.iter().map(|d| string(d, "id").to_owned()).collect();
        }
        if !self.selected.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{} selected", self.selected.len())).strong());
                let selected: Vec<_> = items
                    .iter()
                    .filter(|item| self.selected.contains(string(item, "id")))
                    .collect();
                let ids: Vec<_> = selected
                    .iter()
                    .map(|item| string(item, "id").to_owned())
                    .collect();
                for (op, label, tip) in [
                    ("pause", "Pause", "Pause selected items and stop sharing"),
                    (
                        "resume",
                        "Resume",
                        "Continue selected downloads in the queue",
                    ),
                ] {
                    let stopping = op == "resume" && selected.iter().any(|d| d["status"] == "stopping");
                    let tip = if stopping { "Wait for the selected torrents to stop before resuming." } else { tip };
                    if button_enabled(ui, label, !stopping, tip).clicked() {
                        fire(out, "bulk_downloads", json!({"ids":ids,"action":op}));
                    }
                }
                let editable = selected.iter().all(|item| can_set_download_networks(item));
                if button_enabled(
                    ui,
                    "Networks…",
                    editable,
                    if editable {
                        "Choose which networks these downloads may use."
                    } else {
                        CHANGE_NETWORKS_TIP
                    },
                )
                .clicked()
                {
                    let current = common_networks(&selected);
                    self.download_dialog = Some(DownloadDialog::Networks {
                        ids: ids.clone(),
                        picked: current.is_some(),
                        routes: current.unwrap_or_default(),
                    });
                }
                if button(
                    ui,
                    "Remove",
                    "Remove the selected entries and optionally delete their files",
                )
                .clicked()
                {
                    self.download_dialog = Some(DownloadDialog::Remove { ids, delete: false });
                }
                if button(ui, "Clear selection", "Unselect the selected downloads").clicked() {
                    self.selected.clear();
                }
            });
        }
        ui.add_space(if self.selected.is_empty() { 18.0 } else { 8.0 });
        if visible.is_empty() {
            card(ui, |ui| {
                muted(
                    ui,
                    if items.is_empty() {
                        "No downloads yet. Add a link or open a .torrent file above."
                    } else {
                        "No downloads match this filter."
                    },
                )
            });
        } else {
            let heights = row_edges(visible.iter().map(|item| {
                let legend = item["per_link"]
                    .as_object()
                    .is_some_and(|set| set.values().any(|n| n.as_u64().is_some_and(|n| n > 0)));
                let error = item["error"].as_str().is_some_and(|text| !text.is_empty());
                DOWNLOAD_ROW_HEIGHT
                    + if legend { DOWNLOAD_LEGEND_HEIGHT } else { 0.0 }
                    + if error { DOWNLOAD_ERROR_HEIGHT } else { 0.0 }
            }));
            ScrollArea::vertical()
                .id_salt("download-queue-rows")
                .auto_shrink([false, false])
                .show_viewport(ui, |ui, viewport| {
                    ui.set_height(heights.last().copied().unwrap_or_default());
                    let start = heights
                        .partition_point(|edge| *edge <= viewport.min.y)
                        .saturating_sub(1);
                    let end = heights
                        .partition_point(|edge| *edge < viewport.max.y)
                        .min(visible.len());
                    let content = ui.max_rect();
                    for i in start..end {
                        let item = visible[i];
                        let bounds = Rect::from_min_max(
                            pos2(content.min.x, content.min.y + heights[i]),
                            pos2(content.max.x, content.min.y + heights[i + 1] - 12.0),
                        );
                        let mut row = ui.new_child(
                            UiBuilder::new()
                                .id_salt(string(item, "id"))
                                .max_rect(bounds)
                                .layout(Layout::top_down(Align::Min)),
                        );
                        self.download_row(&mut row, state, item, &queued, out);
                    }
                });
        }
        if self.torrent_detail_open() {
            ui.ctx().request_repaint();
        } else if self.download_dialog.is_some() {
            self.show_download_dialog(ui, state, out);
        }
    }

    fn review(&mut self, sources: Vec<String>, state: &Value) {
        self.download_dialog = Some(DownloadDialog::Review(Review {
            sources,
            dir: default_dir(state).to_owned(),
            folder_chosen: false,
            name: String::new(),
            requested: Value::Null,
            edited_at: Instant::now(),
        }));
    }

    fn submit(
        &mut self,
        out: &mut Vec<Action>,
        sources: &[String],
        dir: Option<&str>,
        name: Option<&str>,
        routes: &[String],
    ) {
        self.submitted = sources.to_vec();
        for source in sources {
            let torrent = torrent_source(source);
            fire(
                out,
                "add_download",
                json!({"source":source,"dir":dir,"name":name,"networks":routes,"paused":torrent,"chooseFiles":torrent}),
            );
        }
    }

    fn open_download_file(&mut self, state: &Value, out: &mut Vec<Action>, path: &Path) {
        let extension = path.extension();
        if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("torrent")) {
            self.download_dialog = Some(DownloadDialog::AddTorrent {
                path: path.to_owned(),
                routes: self.routes.clone(),
            });
        } else if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("meta4")) {
            match metalink::read(path) {
                Ok(manifest) => {
                    self.download_dialog = Some(DownloadDialog::Metalink(MetalinkReview {
                        manifest,
                        mirror: 0,
                        dir: default_dir(state).to_owned(),
                        requested_dir: String::new(),
                        edited_at: Instant::now(),
                    }));
                }
                Err(message) => fire(out, "transfer_notice", json!({"message":message})),
            }
        } else {
            fire(
                out,
                "transfer_notice",
                json!({"message":"Choose a .torrent or .meta4 file."}),
            );
        }
    }

    fn download_row(
        &mut self,
        ui: &mut Ui,
        state: &Value,
        item: &Value,
        queued: &[&str],
        out: &mut Vec<Action>,
    ) {
        let colors = palette(ui);
        let id = string(item, "id");
        let name = string(item, "name");
        crate::ui::request_filename_font(ui.ctx(), name);
        let status = string(item, "status");
        let torrent = item["kind"] == "torrent";
        let held = string(item, "hold");
        let wait = string(item, "wait");
        let single_stream = !torrent && item["ranges"] != true;
        let can_reorder = item["queue_pos"].as_u64().is_some() && self.queue_order == "queue";
        let selected = self.selected.contains(id);
        let frame = Frame::new()
            .fill(colors.surface.gamma_multiply(0.84))
            .stroke(Stroke::new(
                1.0_f32,
                if selected {
                    Color32::from_gray(59)
                } else {
                    colors.line
                },
            ))
            .corner_radius(6)
            .inner_margin(Margin::same(15));
        let row = frame.show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), DOWNLOAD_HEADER_HEIGHT), Sense::hover());
            let mut controls = ui.new_child(UiBuilder::new().id_salt("controls").max_rect(header)
                .layout(Layout::right_to_left(Align::Min)));
            controls.spacing_mut().item_spacing.x = 2.0;
            if icon_button(&mut controls, Icon::Trash, true, "Remove from the list (you can also delete the file).").clicked() {
                self.download_dialog = Some(DownloadDialog::Remove { ids: vec![id.to_owned()], delete: false });
            }
            let location = download_location_command(state, item);
            let location_tip = if location == "reveal_download" { "Show this download in File Explorer." }
                else { "Show the download’s path so you can copy it." };
            if icon_button(&mut controls, Icon::Folder, true, location_tip).clicked() {
                fire(out, location, json!({"id":id}));
            }
            if torrent && icon_button(&mut controls, Icon::Details, true, "Choose files, see peers and trackers, and set speed limits.").clicked() {
                self.download_dialog = Some(DownloadDialog::Torrent(TorrentDialog::new(item, false)));
            }
            if matches!(status, "done" | "seeding") && state["settings"]["useMpv"] == true && (torrent || media(name))
                && icon_button(&mut controls, Icon::Film, true, "Play this completed media file in mpv.").clicked() {
                fire(out, "play_media", json!({"id":id,"torrent":torrent}));
            }
            if !torrent && held.is_empty() && icon_button(&mut controls, Icon::Settings, true, "Set file speed, change networks or move the file.").clicked() {
                self.download_dialog = Some(DownloadDialog::Options {
                    id: id.to_owned(), routes: selected_routes(item),
                    speed: (number(item,"down_limit") as f64 / 1000.0).to_string(),
                });
            }
            if held == "files" {
                if styled_button(&mut controls, "Choose files", None, true, false, 32.0, "Pick which files to download.").clicked() {
                    self.download_dialog = Some(DownloadDialog::Torrent(TorrentDialog::new(item, true)));
                }
            } else if held == "folder" {
                if styled_button(&mut controls, "Choose folder", None, true, false, 32.0, "Pick a folder and start this download.").clicked() {
                    if let Some(dir) = pick_path(Picker::Folder, Some(Path::new(string(item, "dir")))) {
                        fire(out,"start_held_download",json!({"id":id,"dir":dir}));
                    }
                }
            } else {
                let start_over = || {
                    let sha = string(item, "sha256").to_owned();
                    DownloadDialog::Replace { id: id.to_owned(), url: String::new(), show_sha: !sha.is_empty(), sha, mismatch_sent: false }
                };
                match status {
                    "running" | "queued" | "seeding" => {
                        let sharing = status == "seeding";
                        let tip = if sharing { "Stop sharing. The files stay and no more pieces are sent." }
                            else if single_stream { "Pause. This file starts over when you resume." }
                            else { "Pause. Already downloaded pieces are kept." };
                        if icon_button(&mut controls, if sharing { Icon::Stop } else { Icon::Pause }, true, tip).clicked() {
                            fire(out,"pause_download",json!({"id":id}));
                        }
                    }
                    "done" if torrent => {
                        let reached = item["ratio_reached"] == true;
                        let tip = if reached { "Share ratio reached. Change the limit under Limits to share again." }
                            else { "Share again: send pieces to other peers." };
                        if icon_button(&mut controls, Icon::Upload, !reached, tip).clicked() {
                            fire(out,"resume_download",json!({"id":id}));
                        }
                    }
                    "paused" | "failed" => {
                        let checksum = item["checksum_failed"] == true;
                        let tip = if checksum { "Review and start over from the beginning." }
                            else if single_stream { "Download the file again from the beginning." }
                            else if status == "failed" { "Try again from where it stopped." } else { "Continue downloading." };
                        if icon_button(&mut controls, Icon::Play, true, tip).clicked() {
                            if checksum { self.download_dialog = Some(start_over()); }
                            else { fire(out,"resume_download",json!({"id":id})); }
                        }
                    }
                    _ => {}
                }
                if !torrent && (item["needs_link"] == true || matches!(status, "failed" | "paused")) {
                    let tip = if item["needs_link"] == true { "Replace the expired link. Finished pieces are kept if the new link is provably the same file." }
                        else if item["checksum_failed"] == true { "Start over with this link or give the file a new link." }
                        else { "Give this download a new link." };
                    if icon_button(&mut controls, Icon::Link, true, tip).clicked() {
                        self.download_dialog = Some(start_over());
                    }
                }
                if status == "queued" && !matches!(wait, "network" | "quota") {
                    let (icon, command, tip) = match wait {
                        "schedule" => (Icon::Zap, "force_start", "Start now, outside the download window."),
                        "retry" => (Icon::Refresh, "resume_download", "Try again now."),
                        _ => (Icon::Zap, "force_start", "Start now, without waiting for its turn."),
                    };
                    if icon_button(&mut controls, icon, true, tip).clicked() { fire(out,command,json!({"id":id})); }
                }
            }
            if can_reorder {
                if let Some(i) = queued.iter().position(|&queued_id| queued_id == id) {
                    let entries = [
                        (queued.get(i + 1), Icon::Down, "Move this queued download down"),
                        (i.checked_sub(1).and_then(|i| queued.get(i)), Icon::Up, "Move this queued download up"),
                    ];
                    for (target, icon, tip) in entries {
                        if let Some(target) = target {
                            if icon_button(&mut controls, icon, true, tip).clicked() {
                                fire(out, "reorder_download", json!({"id":id,"target":target}));
                            }
                        }
                    }
                }
            }
            let left = Rect::from_min_max(header.min, pos2((controls.min_rect().left() - 8.0).max(header.left()+55.0), header.max.y));
            let mut info = ui.new_child(UiBuilder::new().id_salt("info").max_rect(left)
                .layout(Layout::left_to_right(Align::Min)));
            info.spacing_mut().item_spacing.x = 12.0;
            let (tile, select) = info.allocate_exact_size(vec2(36.0,36.0), if can_reorder { Sense::click_and_drag() } else { Sense::click() });
            select.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, selected, format!("Select {name}")));
            if can_reorder && select.drag_started() { select.dnd_set_drag_payload(id.to_owned()); }
            if select.clicked() {
                if selected { self.selected.remove(id); } else { self.selected.insert(id.to_owned()); }
            }
            let hovered = ui.rect_contains_pointer(header.expand2(vec2(15.0, 19.0)));
            let selecting = hovered || select.has_focus() || !self.selected.is_empty();
            info.painter().rect_filled(tile, 6, if selecting { colors.surface } else { Color32::from_gray(30) });
            if selecting {
                let check = Rect::from_center_size(tile.center(),vec2(16.0,16.0));
                info.painter().rect_stroke(check, 5, Stroke::new(1.0_f32, if select.has_focus() { colors.fg } else { Color32::from_gray(54) }), StrokeKind::Inside);
                if selected {
                    info.painter().rect_filled(check, 5, colors.fg);
                    paint_transfer_icon(info.painter(), check.center(), Icon::Check, colors.surface);
                }
            } else {
                paint_transfer_icon(info.painter(), tile.center(), if torrent { Icon::Magnet } else { Icon::Download }, colors.muted);
            }
            select.on_hover_text(if can_reorder { "Select for bulk actions or drag to reorder the queue." }
                else if selected { "Unselect this download." }
                else { "Select, to pause, resume or remove several downloads at once." });
            info.vertical(|ui| {
                ui.set_max_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 3.0;
                let name_response = ui.add(Label::new(medium(name,16.0).line_height(Some(24.0))).truncate()
                    .sense(if torrent { Sense::click() } else { Sense::hover() }));
                if torrent && name_response.clicked() {
                    self.download_dialog = Some(DownloadDialog::Torrent(TorrentDialog::new(item,false)));
                }
                name_response.on_hover_text(if torrent { "Show its files, peers, trackers and limits." } else { name });
            });
            let metadata_rect = Rect::from_min_max(
                pos2(tile.right() + 12.0, header.bottom() - METADATA_HEIGHT),
                header.max,
            );
            let mut details = ui.new_child(
                UiBuilder::new().id_salt("metadata").max_rect(metadata_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            details.spacing_mut().item_spacing.x = 12.0;
            let baseline = metadata_rect.center().y + 4.0;
            let (label, ink, tip) = download_status(item, colors);
            metadata_text(&mut details, regular_text(label, ink, 12.0, 16.0), baseline, None, tip);
            let routes = selected_routes(item);
            if !routes.is_empty() {
                let links = array(state, "links");
                let summary = network_summary(&routes, links);
                let label = network_label(&details, routes.len(), &summary);
                metadata_text(&mut details, regular_text(label, colors.muted, 12.0, 16.0), baseline, None,
                    &format!("Allowed networks: {summary}"));
            }
            let done = fmt_size(number(item, "done"));
            let amount = item["total"].as_u64().map_or(done.clone(), |n| format!("{done} of {}", fmt_size(n)));
            metadata_text(&mut details, numeric(amount, 12.0, false).color(colors.faint), baseline, None, "");
            let active_torrent = torrent && matches!(status, "running" | "seeding");
            if let Some(peers) = item["peers"].as_u64().filter(|_| active_torrent) {
                let count = format!("{peers} {}", if peers == 1 { "peer" } else { "peers" });
                metadata_text(&mut details, numeric(count, 12.0, false).color(colors.muted), baseline,
                    Some((Icon::Users, colors.muted)), "Peers connected right now.");
            }
            if status == "running" {
                let rate = format!("↓ {}", fmt_transfer_rate(number(item, "rate")));
                metadata_text(&mut details, numeric(rate, 12.0, false).color(GREEN), baseline, None, "Current download speed.");
                if let Some(eta) = item["eta_sec"].as_u64() {
                    let eta = format!("{} left", fmt_duration(eta));
                    metadata_text(&mut details, numeric(eta, 12.0, false).color(colors.faint), baseline, None,
                        "Time left at the current speed.");
                }
            }
            if active_torrent && number(item, "up_rate") > 0 {
                let rate = format!("↑ {}", fmt_transfer_rate(number(item, "up_rate")));
                metadata_text(&mut details, numeric(rate, 12.0, false).color(BLUE), baseline, None, "Sending to other peers.");
            }
            if torrent && number(item, "uploaded") > 0 {
                let ratio = format!("ratio {:.2}", item["ratio"].as_f64().unwrap_or_default());
                let tip = format!("Shared {} in total.", fmt_size(number(item, "uploaded")));
                metadata_text(&mut details, numeric(ratio, 12.0, false).color(colors.faint), baseline, None, &tip);
            }
            if number(item, "down_limit") > 0 || number(item, "up_limit") > 0 {
                metadata_text(&mut details, regular_text("limited", colors.faint, 12.0, 16.0), baseline, None,
                    "A speed limit is active.");
            }
            ui.add_space(12.0);
            transfer_progress(ui, item, array(state, "links"), 6.0);
            if let Some(error) = item["error"].as_str().filter(|s| !s.is_empty()) {
                ui.add_space(4.0);
                ui.add(Label::new(regular_text(error, if status == "queued" { colors.faint } else { RED }, 12.0, 16.0)).truncate()).on_hover_text(error);
            }
        });
        if can_reorder {
            if let Some(from) = row
                .response
                .dnd_release_payload::<String>()
                .filter(|from| from.as_str() != id)
            {
                fire(
                    out,
                    "reorder_download",
                    json!({"id":from.as_str(),"target":id}),
                );
            }
        }
    }

    fn show_download_dialog(&mut self, ui: &mut Ui, state: &Value, out: &mut Vec<Action>) {
        let Some(mut dialog) = self.download_dialog.take() else {
            return;
        };
        let transfer = &state["transfer"];
        let links = array(state, "links");
        let items = array(state, "downloads");
        let item = |id: &str| items.iter().find(|d| d["id"] == id);
        let (close, dismissed) = match &mut dialog {
            DownloadDialog::Review(review) => {
                let one_http = review.sources.len() == 1 && http_url(&review.sources[0]);
                let dir = review.folder_chosen.then(|| review.dir.trim());
                let args = json!({
                    "source": review.sources.first(), "dir": dir,
                    "name": review.name.trim(), "networks": self.routes,
                });
                if args != review.requested && !review.dir.trim().is_empty() {
                    if review.edited_at.elapsed() >= Duration::from_millis(250) {
                        if one_http {
                            fire(out, "download_preview", args.clone());
                        }
                        fire(out, "folder_space", json!({"dir":review.dir.trim()}));
                        review.requested = args.clone();
                    } else {
                        ui.ctx().request_repaint_after(Duration::from_millis(250));
                    }
                }
                let preview = &transfer["preview"];
                let metadata = if one_http && preview["args"] == args {
                    &preview["data"]
                } else {
                    &Value::Null
                };
                let space = &transfer["space"];
                let free = if space["dir"] == review.dir.trim() {
                    space["free"].as_u64()
                } else {
                    None
                };
                let size = metadata["size"].as_u64();
                let fits = !size.zip(free).is_some_and(|(size, free)| size > free);
                let title = if review.sources.len() == 1 {
                    "New download".to_owned()
                } else {
                    format!("{} new downloads", review.sources.len())
                };
                modal(ui, "new-download-review", &title, 530.0, |ui| {
                    if one_http {
                        let hint = metadata["name"]
                            .as_str()
                            .unwrap_or("Use the filename from the link");
                        if text(ui, "Filename", &mut review.name, hint, false).changed() {
                            review.edited_at = Instant::now();
                        }
                    }
                    if review_destination(ui, &mut review.dir, &self.recent_folders) {
                        review.folder_chosen = true;
                        review.edited_at = Instant::now();
                    }
                    if !review.folder_chosen && state["settings"]["organizeDownloads"] == true {
                        if let Some(dir) = metadata["dir"].as_str().filter(|dir| *dir != review.dir) {
                            muted(ui, format!("Files of this type go to {dir}."));
                        } else if review.sources.len() > 1 {
                            muted(ui, "Direct downloads use folders based on their file type.");
                        }
                    }
                    route_picker(ui, "review-route", &mut self.routes, links);
                    let blocked = removed_route(&self.routes, links);
                    if blocked {
                        warning(ui, "A selected network was removed. Choose another network or All networks.");
                    }
                    muted(
                        ui,
                        format!(
                            "{} · {}",
                            size.map_or_else(|| "Size unknown".to_owned(), fmt_size),
                            free.map_or_else(
                                || "Free space unknown".to_owned(),
                                |n| format!("{} free", fmt_size(n))
                            )
                        ),
                    );
                    let active_routes = array(metadata, "routes");
                    let mut exceeds_budget = false;
                    for route in active_routes {
                        if let Some(link) = links.iter().find(|d| d["id"] == *route) {
                            let estimate = size.map(|n| n / active_routes.len() as u64);
                            let note = estimate
                                .map(|n| format!(" · about {}", fmt_size(n)))
                                .unwrap_or_default();
                            muted(ui, format!("{}{note}", string(link, "name")));
                            if let Some((limit, estimated)) =
                                link["budget"]["limit"].as_u64().zip(estimate)
                            {
                                exceeds_budget |= estimated
                                    > limit.saturating_sub(number(&link["budget"], "used"));
                            }
                        }
                    }
                    if exceeds_budget {
                        warning(ui, "This download could hit a network’s data limit.");
                    }
                    if !fits {
                        warning(ui, "The file is larger than the available space.");
                    }
                    if metadata["duplicate"] == true {
                        warning(ui, "This download is already in your list.");
                    }
                    ui.horizontal_wrapped(|ui| {
                        let cancel =
                            button(ui, "Cancel", "Close the review without adding downloads")
                                .clicked();
                        let ready =
                            fits && !review.dir.trim().is_empty() && !blocked && usable(state);
                        if button_enabled(
                            ui,
                            if metadata["duplicate"] == true {
                                "Download anyway"
                            } else {
                                "Download"
                            },
                            ready,
                            "Add these downloads using the chosen folder and routes",
                        )
                        .clicked()
                        {
                            let folder = review.dir.trim().to_owned();
                            self.submit(
                                out,
                                &review.sources,
                                review.folder_chosen.then_some(folder.as_str()),
                                Some(review.name.trim()).filter(|s| !s.is_empty()),
                                &self.routes.clone(),
                            );
                            remember_folder(&mut self.recent_folders, folder);
                            return true;
                        }
                        cancel
                    })
                    .inner
                })
            }
            DownloadDialog::Metalink(review) => {
                let dir = review.dir.trim();
                if !dir.is_empty() && dir != review.requested_dir {
                    if review.edited_at.elapsed() >= Duration::from_millis(250) {
                        fire(out, "folder_space", json!({"dir":dir}));
                        review.requested_dir = dir.to_owned();
                    } else {
                        ui.ctx().request_repaint_after(Duration::from_millis(250));
                    }
                }
                modal(ui, "metalink-review", "Review Metalink", 530.0, |ui| {
                    muted(ui, "Filename");
                    ui.add(Label::new(medium(&review.manifest.name, 16.0)).truncate())
                        .on_hover_text(&review.manifest.name);
                    ui.add_space(6.0);
                    if review_destination(ui, &mut review.dir, &self.recent_folders) {
                        review.edited_at = Instant::now();
                    }
                    route_picker(ui, "metalink-route", &mut self.routes, links);
                    let mirrors = &review.manifest.mirrors;
                    ComboBox::from_id_salt("metalink-mirror")
                        .selected_text(mirror_label(review.mirror, &mirrors[review.mirror]))
                        .wrap_mode(egui::TextWrapMode::Truncate)
                        .width(275.0)
                        .show_ui(ui, |ui| {
                            for (index, mirror) in mirrors.iter().enumerate() {
                                if ui
                                    .selectable_label(
                                        index == review.mirror,
                                        mirror_label(index, mirror),
                                    )
                                    .on_hover_text("Use this HTTPS download mirror.")
                                    .clicked()
                                {
                                    review.mirror = index;
                                }
                            }
                        })
                        .response
                        .on_hover_text("Choose one HTTPS mirror for this file.");
                    ui.add_space(5.0);
                    muted(ui, "Expected SHA-256");
                    ui.add(
                        Label::new(numeric(&review.manifest.sha256, 11.0, false)).selectable(true),
                    )
                    .on_hover_text(
                        "TwinTunnel verifies this checksum before completing the download.",
                    );
                    if let Some(size) = review.manifest.size {
                        muted(ui, format!("Expected size {}", fmt_size(size)));
                    }
                    let current_free = (transfer["space"]["dir"] == review.dir.trim())
                        .then(|| transfer["space"]["free"].as_u64())
                        .flatten();
                    let fits = !review
                        .manifest
                        .size
                        .zip(current_free)
                        .is_some_and(|(size, free)| size > free);
                    if !fits {
                        warning(ui, "The file is larger than the available space.");
                    }
                    ui.horizontal(|ui| {
                        let cancel = button(ui, "Cancel", "Close the review without adding the file.").clicked();
                        let ready = fits && !review.dir.trim().is_empty() && usable(state)
                            // @personal-begin
                            && !removed_route(&self.routes, links) && transfer["busyDownload"] != true;
                            // @personal-end
                            // @public: && !removed_route(&self.routes, links);
                        if styled_button(ui, "Download", Some(Icon::Download), ready, true, 32.0,
                            "Queue the reviewed file from the selected mirror and verify its SHA-256.").clicked()
                        {
                            let folder = review.dir.trim().to_owned();
                            fire(out, "add_download", json!({
                                "source":mirrors[review.mirror],
                                "dir":folder, "name":review.manifest.name, "networks":self.routes,
                                "sha256":review.manifest.sha256
                            }));
                            remember_folder(&mut self.recent_folders, folder);
                            return true;
                        }
                        cancel
                    }).inner
                })
            }
            DownloadDialog::Networks {
                ids,
                routes,
                picked,
            } => {
                let selection: Vec<_> = ids.iter().filter_map(|id| item(id)).collect();
                let title = if ids.len() == 1 {
                    "Download networks".to_owned()
                } else {
                    format!("Networks for {} downloads", ids.len())
                };
                modal(ui, "download-networks", &title, 460.0, |ui| {
                    if let Some(current) = common_networks(&selection) {
                        muted(
                            ui,
                            format!("Current networks: {}", network_summary(&current, links)),
                        );
                    } else {
                        ScrollArea::vertical()
                            .id_salt("current-networks")
                            .max_height(105.0)
                            .show(ui, |ui| {
                                for item in &selection {
                                    let summary = network_summary(&selected_routes(item), links);
                                    let text = format!("{summary} · {}", string(item, "name"));
                                    ui.add(
                                        Label::new(regular_text(
                                            &text,
                                            palette(ui).muted,
                                            12.0,
                                            16.0,
                                        ))
                                        .truncate(),
                                    )
                                    .on_hover_text(text);
                                }
                            });
                    }
                    ui.add_space(8.0);
                    *picked |= ScrollArea::vertical()
                        .id_salt("allowed-networks")
                        .max_height(155.0)
                        .show(ui, |ui| network_choices(ui, routes, links, *picked))
                        .inner;
                    ui.add_space(8.0);
                    let editable = selection.len() == ids.len()
                        && selection.iter().all(|item| can_set_download_networks(item));
                    let blocked = removed_route(routes, links);
                    if selection.len() != ids.len() {
                        warning(ui, "A selected download is no longer available.");
                    } else if !editable {
                        warning(ui, CHANGE_NETWORKS_TIP);
                    } else if blocked {
                        warning(ui, "A selected network was removed. Choose another network or All networks.");
                    }
                    ui.horizontal_wrapped(|ui| {
                        let cancel = button(ui, "Cancel", "Keep the current networks").clicked();
                        let tip = if !editable {
                            CHANGE_NETWORKS_TIP
                        } else if !*picked {
                            "Choose at least one network or All networks."
                        } else if blocked {
                            "Choose a network that is still configured."
                        } else {
                            "Set the allowed networks for these downloads."
                        };
                        if button_enabled(ui, "Save networks", editable && *picked && !blocked, tip)
                            .clicked()
                        {
                            fire(
                                out,
                                "set_download_networks",
                                json!({"ids":ids,"networks":routes}),
                            );
                            return true;
                        }
                        cancel
                    })
                    .inner
                })
            }
            DownloadDialog::Usenet { address, key } => {
                modal(ui, "usenet-handoff", "Send NZB to SABnzbd", 460.0, |ui| {
                    muted(ui, "SABnzbd runs the download, repairs and unpacking. TwinTunnel’s network rules and queue do not apply.");
                    text(ui, "Local API address", address, "http://127.0.0.1:8080/api", false)
                        .on_hover_text("Use the HTTP address of SABnzbd on this computer.");
                    text(ui, "NZB key", key, "From SABnzbd’s General settings", true)
                        .on_hover_text("The key authorizes this upload only and is not saved.");
                    ui.horizontal_wrapped(|ui| {
                        let cancel = button(ui, "Cancel", "Close without sending an NZB.").clicked();
                        let ready = !address.trim().is_empty() && key.trim().len() == 32;
                        if button_enabled(ui, "Choose NZB and send", ready,
                            "Choose an NZB file to add to your local SABnzbd queue.").clicked()
                        {
                            fire(out, "handoff_nzb", json!({"address":address.trim(),"key":key.trim()}));
                            key.clear();
                            return true;
                        }
                        cancel
                    }).inner
                })
            }
            DownloadDialog::AddTorrent { path, routes } => {
                modal(ui, "new-torrent-file", "Open torrent", 420.0, |ui| {
                    if let Some(name) = path.file_name() {
                        ui.label(name.to_string_lossy());
                    }
                    route_picker(ui, "torrent-file-route", routes, links);
                    let blocked = removed_route(routes, links);
                    if blocked {
                        warning(ui, "A selected network was removed. Choose another network or All networks.");
                    }
                    ui.horizontal_wrapped(|ui| {
                        let cancel = button(ui, "Cancel", "Close without adding the torrent").clicked();
                        if button_enabled(ui, "Open torrent", !blocked,
                            "Read the torrent and choose files using the selected networks.").clicked()
                        {
                            let dir = if state["settings"]["askDownloadFolder"] == true {
                                let Some(dir) = pick_path(Picker::Folder, Some(Path::new(default_dir(state)))) else {
                                    return false;
                                };
                                Some(dir)
                            } else {
                                None
                            };
                            fire(out, "add_torrent_path", json!({
                                "path":path,"dir":dir,"networks":routes,"paused":true,"chooseFiles":true
                            }));
                            return true;
                        }
                        cancel
                    }).inner
                })
            }
            DownloadDialog::Remove { ids, delete } => {
                let title = if ids.len() == 1 {
                    format!(
                        "Remove {}?",
                        item(&ids[0])
                            .map(|d| string(d, "name"))
                            .unwrap_or("download")
                    )
                } else {
                    format!("Remove {} downloads?", ids.len())
                };
                modal(ui, "download-remove", &title, 440.0, |ui| {
                    muted(ui, "The selected entries will be removed from Downloads.");
                    ui.checkbox(delete, "Also delete downloaded files")
                        .on_hover_text("Delete the selected downloads’ files from disk");
                    ui.horizontal(|ui| {
                        let cancel = button(ui, "Cancel", "Keep the selected downloads").clicked();
                        if button(
                            ui,
                            if *delete {
                                "Remove and delete files"
                            } else {
                                "Remove"
                            },
                            "Confirm removal with the chosen file option",
                        )
                        .clicked()
                        {
                            if ids.len() == 1 {
                                fire(
                                    out,
                                    "remove_download",
                                    json!({"id":ids[0],"deleteFiles":delete}),
                                );
                            } else {
                                fire(
                                    out,
                                    "bulk_downloads",
                                    json!({"ids":ids,"action":"remove","deleteFiles":delete}),
                                );
                            }
                            self.selected.retain(|id| !ids.contains(id));
                            return true;
                        }
                        cancel
                    })
                    .inner
                })
            }
            DownloadDialog::Options { id, routes, speed } => {
                let Some(item) = item(id) else {
                    return;
                };
                modal(
                    ui,
                    "link-download-options",
                    "Download options",
                    480.0,
                    |ui| {
                        text(
                            ui,
                            "Speed limit (KB/s)",
                            speed,
                            "Leave blank or use zero for unlimited speed",
                            false,
                        );
                        route_picker(ui, "existing-link-route", routes, links);
                        muted(ui, "Changing networks on a running file requires the server to support resuming.");
                        ui.horizontal_wrapped(|ui| {
                        if matches!(string(item, "status"), "paused" | "done" | "failed") &&
                            button(ui, "Move to folder", "Move this file and saved progress to another folder").clicked() {
                            if let Some(dir) = pick_path(Picker::Folder, Some(Path::new(string(item, "dir")))) {
                                fire(out, "move_download", json!({"id":id,"dir":dir}));
                            }
                        }
                        let cancel = button(ui, "Cancel", "Close without saving speed or route changes").clicked();
                        let limit = decimal(speed, 1000.0);
                        if button_enabled(ui, "Save", limit.is_some() && !removed_route(routes, links), "Apply speed and route changes").clicked() {
                            let changed = *routes != selected_routes(item);
                            fire(out, "configure_http", json!({"id":id,"limit":limit,"networks":changed.then_some(routes)}));
                            return true;
                        }
                        cancel
                    }).inner
                    },
                )
            }
            DownloadDialog::Replace {
                id,
                url,
                sha,
                show_sha,
                mismatch_sent,
            } => {
                let Some(item) = item(id) else {
                    return;
                };
                let checksum_failed = item["checksum_failed"] == true;
                let result = &transfer["replace"];
                if *mismatch_sent && result["id"] == id.as_str() && result["data"]["match"] == true
                {
                    fire(out, "transfer_ack", json!({"replace":true}));
                    return;
                }
                modal(
                    ui,
                    "replace-download-link",
                    if checksum_failed {
                        "Start over"
                    } else {
                        "Replace the link"
                    },
                    510.0,
                    |ui| {
                        muted(
                            ui,
                            if checksum_failed {
                                "Verification failed. Starting over discards the saved progress."
                            } else {
                                "Progress is kept if size and the server validator match, or if a matching SHA-256 is provided."
                            },
                        );
                        if text(
                            ui,
                            "New link",
                            url,
                            if checksum_failed {
                                "Leave blank to use the current link"
                            } else {
                                "Enter an HTTP or HTTPS link"
                            },
                            false,
                        )
                        .changed()
                        {
                            *mismatch_sent = false;
                        }
                        if *show_sha {
                            if text(
                                ui,
                                "SHA-256",
                                sha,
                                "Optional 64-character SHA-256 checksum",
                                false,
                            )
                            .changed()
                            {
                                *mismatch_sent = false;
                            }
                        } else if button(ui, "Add a checksum", "Show the optional SHA-256 field")
                            .clicked()
                        {
                            *show_sha = true;
                        }
                        let sha = sha.trim();
                        let valid_sha = sha.is_empty()
                            || sha.len() == 64 && sha.bytes().all(|c| c.is_ascii_hexdigit());
                        if !valid_sha {
                            warning(ui, "Enter 64 hexadecimal characters for SHA-256.");
                        }
                        let mismatch = *mismatch_sent
                            && result["id"] == id.as_str()
                            && result["data"]["match"] == false;
                        if mismatch {
                            warning(
                                ui,
                                result["data"]["reason"]
                                    .as_str()
                                    .unwrap_or("The new link may point to a different file."),
                            );
                        }
                        let target = if checksum_failed && url.trim().is_empty() {
                            string(item, "source")
                        } else {
                            url.trim()
                        };
                        ui.horizontal(|ui| {
                        let cancel = button(ui, "Cancel", "Close without replacing the link").clicked();
                        let restart = checksum_failed || mismatch;
                        if button_enabled(ui, if restart { "Start over" } else { "Replace" }, valid_sha && http_url(target),
                            if restart { "Discard saved pieces and download from the beginning" } else { "Check the replacement URL and retain progress when possible" }).clicked() {
                            fire(out, "transfer_ack", json!({"replace":true}));
                            fire(out, "replace_link", json!({"id":id,"url":target,"sha256":Some(sha).filter(|s| !s.is_empty()),"restart":restart}));
                            *mismatch_sent = true;
                        }
                        cancel
                    }).inner
                    },
                )
            }
            DownloadDialog::Torrent(draft) => {
                let Some(item) = item(&draft.id) else {
                    ui.ctx().request_repaint();
                    return;
                };
                (torrent_detail_page(ui, state, item, draft, out), false)
            }
        };
        if !close && !dismissed {
            self.download_dialog = Some(dialog);
        }
    }
}
fn metadata_text(
    ui: &mut Ui,
    text: RichText,
    baseline: f32,
    icon: Option<(Icon, Color32)>,
    tip: &str,
) {
    let galley = egui::WidgetText::from(text.line_height(Some(16.0))).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let icon_width = if icon.is_some() { 18.0 } else { 0.0 };
    let width = galley.size().x + icon_width;
    if width > ui.available_width() {
        return;
    }
    let (rect, response) = ui.allocate_exact_size(vec2(width, METADATA_HEIGHT), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, galley.text()));
    if !tip.is_empty() {
        response.on_hover_text(tip);
    }
    if let Some((icon, ink)) = icon {
        paint_transfer_icon(
            ui.painter(),
            pos2(rect.left() + 7.0, baseline - 4.0),
            icon,
            ink,
        );
    }
    let glyph_baseline = galley
        .rows
        .first()
        .and_then(|row| row.glyphs.first().map(|glyph| row.pos.y + glyph.pos.y))
        .unwrap_or_default();
    ui.painter().galley(
        pos2(rect.left() + icon_width, baseline - glyph_baseline),
        galley,
        palette(ui).fg,
    );
}

fn review_destination(ui: &mut Ui, dir: &mut String, recent: &[String]) -> bool {
    let mut changed = text(
        ui,
        "Save to",
        dir,
        "Destination folder for the download",
        false,
    )
    .changed();
    ui.horizontal_wrapped(|ui| {
        if button(ui, "Browse", "Choose the download destination folder.").clicked() {
            if let Some(path) = pick_path(Picker::Folder, Some(Path::new(dir))) {
                *dir = path.to_string_lossy().into_owned();
                changed = true;
            }
        }
        if !recent.is_empty() {
            ComboBox::from_id_salt("recent-download-folders")
                .selected_text("Recent folders")
                .show_ui(ui, |ui| {
                    for path in recent {
                        if ui
                            .selectable_label(false, path)
                            .on_hover_text("Use this recent download destination.")
                            .clicked()
                        {
                            dir.clone_from(path);
                            changed = true;
                        }
                    }
                })
                .response
                .on_hover_text("Choose a recently used destination.");
        }
    });
    changed
}

fn remember_folder(recent: &mut Vec<String>, folder: String) {
    recent.retain(|path| path != &folder);
    recent.insert(0, folder);
    recent.truncate(5);
}

fn mirror_label(index: usize, source: &str) -> String {
    let number = index + 1;
    let host = url::Url::parse(source)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned));
    host.map_or_else(
        || format!("Mirror {number}"),
        |host| format!("Mirror {number} · {host}"),
    )
}

// @personal-begin
fn search_metadata_row(ui: &mut Ui, hit: &Value) {
    let colors = palette(ui);
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(width, METADATA_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 11.0;
            let seed = hit["seeders"].as_u64();
            let count = seed
                .map(|s| s.to_string())
                .unwrap_or_else(|| "–".to_owned());
            num(
                ui,
                format!("{count} seeding"),
                if seed.unwrap_or_default() > 0 {
                    GREEN
                } else {
                    colors.faint
                },
                12.0,
            );
            if let Some(peers) = hit["peers"].as_u64() {
                num(ui, format!("{peers} downloading"), colors.faint, 12.0);
            }
            if let Some(size) = hit["size"].as_u64() {
                num(ui, fmt_size(size), colors.muted, 12.0);
            }
            if let Some(uploaded) = hit["uploaded"].as_u64().filter(|stamp| *stamp > 0) {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let days = now.saturating_sub(uploaded) / 86400;
                let age = match days {
                    0 => "today".to_owned(),
                    1..=29 => format!("{days}d ago"),
                    30..=364 => format!("{}mo ago", days / 30),
                    _ => format!("{}y ago", days / 365),
                };
                num(ui, age, colors.faint, 12.0);
            }
            let category = string(hit, "category");
            if !matches!(category, "" | "other" | "all") {
                num(ui, category_label(category), colors.faint, 12.0);
            }
            let provider = string(hit, "provider");
            if !provider.is_empty() && ui.available_width() >= 12.0 {
                ui.add(Label::new(regular_text(provider, colors.faint, 12.0, 16.0)).truncate())
                    .on_hover_text(provider);
            }
        },
    );
}
// @personal-end

fn sorted_downloads<'a>(
    items: &'a [Value],
    query: &str,
    filter: &str,
    order: &str,
) -> Vec<&'a Value> {
    let mut visible: Vec<_> = items
        .iter()
        .filter(|item| {
            let status = string(item, "status");
            (filter == "all"
                || filter == status
                || filter == "torrent" && item["kind"] == "torrent"
                || filter == "done" && status == "seeding")
                && (query.is_empty() || string(item, "name").to_lowercase().contains(query))
        })
        .collect();
    visible.sort_by(|a, b| match order {
        "name" => natural_compare(string(a, "name"), string(b, "name")),
        "size" => number(b, "total").cmp(&number(a, "total")),
        "speed" => number(b, "rate").cmp(&number(a, "rate")),
        "progress" => progress(b).total_cmp(&progress(a)),
        "eta" => optional_number(a, "eta_sec").cmp(&optional_number(b, "eta_sec")),
        "queue" => optional_number(a, "queue_pos").cmp(&optional_number(b, "queue_pos")),
        _ => number(b, "added").cmp(&number(a, "added")),
    });
    visible
}

fn progress(item: &Value) -> f32 {
    let total = number(item, "total");
    if total == 0 {
        return 0.0;
    }
    (number(item, "done") as f64 / total as f64).clamp(0.0, 1.0) as f32
}

fn color(link: &Value) -> Color32 {
    let hex = string(link, "color").trim_start_matches('#');
    u32::from_str_radix(hex, 16)
        .ok()
        .filter(|_| hex.len() == 6)
        .map(|v| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
        .unwrap_or(Color32::from_gray(161))
}

fn transfer_progress(ui: &mut Ui, item: &Value, links: &[Value], height: f32) {
    let colors = palette(ui);
    let parts: Vec<_> = item["per_link"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, value)| {
            let n = value.as_u64().filter(|n| *n > 0)?;
            let link = links.iter().find(|link| link["id"] == id.as_str());
            Some((
                n,
                link.map_or("Removed network", |l| string(l, "name")),
                link.map_or(colors.faint, color),
            ))
        })
        .collect();
    let fraction = progress(item);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();
    let radius = (height / 2.0) as u8;
    painter.rect_filled(rect, radius, TRACK);
    let fill = Rect::from_min_size(rect.min, vec2(rect.width() * fraction, rect.height()));
    let total: f64 = parts.iter().map(|(n, _, _)| *n as f64).sum();
    if fill.width() > 0.0 {
        if parts.is_empty() {
            painter.rect_filled(fill, radius, Color32::from_gray(182));
        } else {
            let visible = painter.clip_rect();
            let mut start = visible.left();
            let mut received = 0.0;
            for (i, (n, _, ink)) in parts.iter().enumerate() {
                received += *n as f64;
                let end = if i + 1 == parts.len() {
                    visible.right()
                } else {
                    (fill.left() + fill.width() * (received / total) as f32)
                        .round_to_pixels(painter.pixels_per_point())
                };
                let clip =
                    Rect::from_min_max(pos2(start, visible.top()), pos2(end, visible.bottom()));
                // Every color paints the same pill. A screen-aligned clip supplies each straight join.
                painter.with_clip_rect(clip).rect_filled(fill, radius, *ink);
                start = end;
            }
        }
    }
    let description = parts
        .iter()
        .map(|(n, name, _)| format!("{name}: {}", fmt_size(*n)))
        .collect::<Vec<_>>()
        .join(" · ");
    response.on_hover_text(if description.is_empty() {
        format!("{}% downloaded", (fraction * 100.0).round())
    } else {
        format!("{}% downloaded · {description}", (fraction * 100.0).round())
    });
    if !parts.is_empty() {
        ui.add_space(7.0);
        let width = ui.available_width();
        ui.allocate_ui_with_layout(
            vec2(width, METADATA_HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let count = parts.len();
                let widths: Vec<_> = parts
                    .iter()
                    .map(|(n, name, _)| {
                        let text = format!(
                            "{name} {}% · {}",
                            (*n as f64 / total * 100.0).round(),
                            fmt_size(*n)
                        );
                        let label = regular_text(&text, colors.faint, 11.0, 16.0);
                        let galley = egui::WidgetText::from(label).into_galley(
                            ui,
                            Some(egui::TextWrapMode::Extend),
                            f32::INFINITY,
                            egui::TextStyle::Body,
                        );
                        (text, galley.size().x)
                    })
                    .collect();
                let needs = widths.iter().map(|(_, w)| w + 12.0).sum::<f32>()
                    + (count.saturating_sub(1) as f32 * 8.0);
                let share = ((width + 8.0) / count as f32 - 20.0).max(0.0);
                for ((n, name, ink), (label, natural)) in parts.into_iter().zip(widths) {
                    if ui.available_width() < 20.0 {
                        break;
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (dot, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.0, ink);
                        let width = if needs <= width { natural + 1.0 } else { share };
                        ui.add_sized(
                            [width, 16.0],
                            Label::new(regular_text(label, colors.faint, 11.0, 16.0)).truncate(),
                        );
                    })
                    .response
                    .on_hover_text(format!("{name}: {}", fmt_size(n)));
                }
            },
        );
    }
}

fn download_location_command(state: &Value, item: &Value) -> &'static str {
    let dir = string(item, "dir");
    let drive_path = dir.strip_prefix(r"\\?\").unwrap_or(dir);
    let has_drive_root = matches!(
        drive_path.as_bytes(),
        [drive, b':', separator, ..] if drive.is_ascii_alphabetic() && matches!(*separator, b'\\' | b'/')
    );
    if state["live"] == true
        && has_drive_root
        && matches!(string(item, "status"), "done" | "seeding")
    {
        "reveal_download"
    } else {
        "download_path"
    }
}

fn download_status(item: &Value, colors: Palette) -> (String, Color32, &'static str) {
    let label = |text: &str, color, tip| (text.to_owned(), color, tip);
    match string(item, "hold") {
        "files" => return label("Choose files", AMBER, "Waiting for you to select files"),
        "folder" => return label("Choose folder", AMBER, "Waiting for a destination folder"),
        _ => {}
    }
    if item["checksum_failed"] == true {
        return label(
            "Checksum failed",
            RED,
            "Start over to verify the downloaded file again",
        );
    }
    if item["needs_link"] == true {
        return label("Link expired", AMBER, "Replace the link with a fresh URL");
    }
    match string(item, "status") {
        "running" => label(
            "Downloading",
            GREEN,
            "Receiving pieces over available networks",
        ),
        "stopping" => label("Stopping", AMBER, "Closing peer connections and stopping tracker requests."),
        "paused" => label("Paused", colors.faint, "Resume when ready"),
        "done" => label("Done", GREEN, "The files are saved"),
        "seeding" => match string(item, "wait") {
            "network" => label(
                "Sharing waits for a network",
                AMBER,
                "Sharing resumes when an allowed network returns",
            ),
            "quota" => label(
                "Sharing waits: data limit",
                AMBER,
                "Sharing resumes when a limit resets or is raised",
            ),
            _ => label("Sharing", BLUE, "Sending pieces to other torrent peers"),
        },
        "failed" => label("Failed", RED, "See the error and retry when ready"),
        "queued" => match string(item, "wait") {
            "network" => label(
                "Waiting for a network",
                AMBER,
                "New work starts when an eligible network returns",
            ),
            "quota" => label(
                "Waiting: data limit",
                AMBER,
                "Continues when a limit resets or is raised",
            ),
            "schedule" => label(
                "Waiting for the download window",
                colors.muted,
                "Start now runs outside the window",
            ),
            "retry" => (
                item["retry_in"]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .map(|n| format!("Retrying in {}", fmt_duration(n)))
                    .unwrap_or_else(|| "Retrying".to_owned()),
                AMBER,
                "Retry now skips the delay",
            ),
            _ => (
                item["queue_pos"]
                    .as_u64()
                    .map(|n| format!("In line · #{n}"))
                    .unwrap_or_else(|| "In line".to_owned()),
                colors.muted,
                "Waiting for a transfer slot",
            ),
        },
        _ => label("Waiting", colors.muted, "Awaiting an update"),
    }
}

fn media(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "mkv"
                    | "mp4"
                    | "webm"
                    | "mov"
                    | "avi"
                    | "m4v"
                    | "mp3"
                    | "flac"
                    | "ogg"
                    | "wav"
                    | "m4a"
            )
        })
}

fn decimal(input: &str, scale: f64) -> Option<u64> {
    if input.trim().is_empty() {
        return Some(0);
    }
    let number = input.trim().replace(',', ".").parse::<f64>().ok()? * scale;
    (number.is_finite() && (0.0..=9_007_199_254_740_991.0).contains(&number))
        .then_some(number.round() as u64)
}

fn torrent_detail_page(
    ui: &mut Ui,
    state: &Value,
    item: &Value,
    draft: &mut TorrentDialog,
    out: &mut Vec<Action>,
) -> bool {
    let width = ui.available_width();
    let stacked = width < 510.0;
    let nav_width = (width * 0.17).clamp(115.0, 176.0);
    let gutter = 24.0;
    let (_, back) = egui::Sides::new().height(36.0).show(
        ui,
        |ui| {
            ui.label(tight_semibold("Torrent client", 24.0).line_height(Some(32.0)));
        },
        |ui| {
            styled_button(
                ui,
                "Back to downloads",
                None,
                true,
                false,
                32.0,
                if draft.choosing {
                    "Keep the torrent waiting and return to Downloads."
                } else {
                    "Close torrent details and return to Downloads."
                },
            )
            .clicked()
        },
    );
    let escape = ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    if back || escape {
        ui.ctx().request_repaint();
        return true;
    }
    muted(
        ui,
        "Track torrent progress, inspect peers, and manage files.",
    );
    ui.add_space(13.0);
    ui.separator();
    ui.add_space(17.0);

    let id = Id::new(("torrent-detail", draft.id.as_str()));
    ui.push_id(id, |ui| {
        if draft.choosing {
            return torrent_detail_content(ui, state, item, draft, out);
        }
        if stacked {
            ui.horizontal_wrapped(|ui| {
                for &(tab, label, tip) in DETAIL_TABS {
                    let active = draft.tab == tab;
                    if torrent_tab(ui, label, tip, active, 0.0).clicked() && !active {
                        draft.tab = tab;
                        draft.requested = None;
                        ui.ctx().request_repaint();
                    }
                }
            });
            ui.add_space(10.0);
            return torrent_detail_content(ui, state, item, draft, out);
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gutter;
            ui.allocate_ui_with_layout(vec2(nav_width, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for &(tab, label, tip) in DETAIL_TABS {
                    let active = draft.tab == tab;
                    let response = torrent_tab(ui, label, tip, active, nav_width);
                    if response.clicked() && !active {
                        draft.tab = tab;
                        draft.requested = None;
                        ui.ctx().request_repaint();
                    }
                }
            });
            ui.vertical(|ui| torrent_detail_content(ui, state, item, draft, out))
                .inner
        })
        .inner
    })
    .inner
}

fn torrent_tab(ui: &mut Ui, label: &str, tip: &str, active: bool, width: f32) -> Response {
    let colors = palette(ui);
    ui.add(
        Button::new(medium(label, 13.0).color(if active { Color32::BLACK } else { colors.muted }))
            .min_size(vec2(width, 34.0))
            .fill(if active {
                colors.fg
            } else {
                Color32::TRANSPARENT
            })
            .stroke(Stroke::NONE)
            .corner_radius(6),
    )
    .on_hover_text(tip)
}

fn torrent_detail_content(
    ui: &mut Ui,
    state: &Value,
    item: &Value,
    draft: &mut TorrentDialog,
    out: &mut Vec<Action>,
) -> bool {
    let colors = palette(ui);
    let details = &state["transfer"]["detail"];
    let section = if draft.choosing { "" } else { draft.tab };
    let matching = details["id"] == draft.id && details["section"] == section;
    let data = if matching {
        &details["data"]
    } else {
        &Value::Null
    };
    let error = matching.then(|| details["error"].as_str()).flatten();
    let update = !draft.choosing
        && section != "options"
        && matches!(string(item, "status"), "running" | "seeding")
        && error.is_none();
    if section != "options"
        && (draft.requested.is_none()
            || update
                && draft
                    .requested
                    .is_some_and(|t| t.elapsed() >= Duration::from_secs(1)))
    {
        fire(
            out,
            "torrent_detail",
            json!({"id":draft.id,"section":(!section.is_empty()).then_some(section)}),
        );
        draft.requested = Some(Instant::now());
    }
    if update {
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }

    torrent_title(ui, item, data);
    if draft.choosing {
        let path = data["savePath"].as_str().unwrap_or(string(item, "dir"));
        muted(ui, format!("Choose which files to download to {path}."));
        ui.add_space(6.0);
    }
    if let Some(error) = error {
        warning(ui, error);
        if button(ui, "Retry", "Load torrent details again").clicked() {
            draft.requested = None;
        }
    }
    if draft.choosing {
        if !data.is_null() {
            torrent_files(ui, array(data, "files"), draft, out);
        } else if error.is_none() {
            muted(ui, "Getting torrent files…");
        }
        let close = torrent_selection_actions(ui, data, draft, out);
        if close {
            ui.ctx().request_repaint();
        }
        return close;
    }

    match section {
        "overview" => {
            ScrollArea::vertical()
                .id_salt("overview")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    torrent_overview(ui, state, item, data);
                });
        }
        "options" => torrent_limits(ui, draft, out),
        _ if error.is_some() => {}
        _ if data.is_null() => muted(ui, "Getting torrent details…"),
        "files" => torrent_files(ui, array(data, "files"), draft, out),
        "peers" => {
            torrent_connections(ui, item, data);
            ui.add_space(14.0);
            torrent_peer_list(ui, state, data);
        }
        _ => {
            torrent_heading(ui, "Trackers");
            ui.add_space(6.0);
            detail_list(ui, data, "trackers", 26.0, |ui, tracker| {
                let status = string(tracker, "status");
                let url = string(tracker, "url");
                ui.columns(2, |columns| {
                    columns[0]
                        .add(Label::new(url).truncate())
                        .on_hover_text(url);
                    columns[1]
                        .add(Label::new(regular_text(status, colors.faint, 12.0, 16.0)).truncate())
                        .on_hover_text(status);
                });
            });
        }
    }
    false
}

fn torrent_title(ui: &mut Ui, item: &Value, data: &Value) {
    let colors = palette(ui);
    let name = string(item, "name");
    crate::ui::request_filename_font(ui.ctx(), name);
    ui.add(Label::new(tight_semibold(name, 24.0).line_height(Some(32.0))).truncate())
        .on_hover_text(name);
    let (status, ink, tip) = download_status(item, colors);
    ui.horizontal(|ui| {
        let active = string(item, "status") == "running";
        Frame::new()
            .corner_radius(9)
            .fill(if active {
                GREEN
            } else {
                ink.gamma_multiply(0.18)
            })
            .inner_margin(Margin::symmetric(8, 2))
            .show(ui, |ui| {
                ui.label(regular_text(
                    status,
                    if active { Color32::BLACK } else { ink },
                    12.0,
                    16.0,
                ));
            })
            .response
            .on_hover_text(tip);
        let hash = string(data, "infoHash");
        if !hash.is_empty() {
            ui.add(Label::new(regular_text(hash, colors.faint, 12.0, 16.0)).truncate())
                .on_hover_text(format!("Info hash {hash}"));
        }
    });
    ui.add_space(20.0);
}

fn torrent_overview(ui: &mut Ui, state: &Value, item: &Value, data: &Value) {
    let colors = palette(ui);
    egui::Sides::new().height(26.0).show(
        ui,
        |ui| torrent_heading_icon(ui, Icon::Download, "Progress"),
        |ui| {
            let value = if number(item, "total") > 0 {
                format!("{:.1}%", progress(item) * 100.0)
            } else {
                "—".to_owned()
            };
            num(ui, value, colors.fg, 19.0);
        },
    );
    ui.add_space(8.0);
    transfer_progress(ui, item, array(state, "links"), 10.0);
    ui.add_space(14.0);
    let sized = |key| item[key].as_u64().map_or("—".to_owned(), fmt_size);
    let pieces_summary =
        data["pieceCount"]
            .as_u64()
            .filter(|n| *n > 0)
            .map_or("—".to_owned(), |n| {
                data["pieceSize"]
                    .as_u64()
                    .map_or_else(|| n.to_string(), |size| format!("{n} × {}", fmt_size(size)))
            });
    ui.columns(4, |cols| {
        torrent_metric(
            &mut cols[0],
            "Downloaded",
            sized("done"),
            Some((Icon::Down, GREEN)),
        );
        torrent_metric(
            &mut cols[1],
            "Uploaded",
            sized("uploaded"),
            Some((Icon::Up, BLUE)),
        );
        torrent_metric(&mut cols[2], "Total size", sized("total"), None);
        torrent_metric(&mut cols[3], "Pieces", pieces_summary, None);
    });
    ui.add_space(30.0);
    if ui.available_width() >= 515.0 {
        ui.columns(3, |cols| {
            torrent_speed(&mut cols[0], item);
            torrent_time(&mut cols[1], item);
            torrent_connections(&mut cols[2], item, data);
        });
    } else {
        torrent_speed(ui, item);
        ui.add_space(15.0);
        torrent_time(ui, item);
        ui.add_space(15.0);
        torrent_connections(ui, item, data);
    }
    if !array(data, "pieces").is_empty() {
        ui.add_space(28.0);
        torrent_heading_icon(ui, Icon::Details, "Piece availability");
        ui.add_space(6.0);
        pieces(ui, data);
    }
}

fn torrent_speed(ui: &mut Ui, item: &Value) {
    torrent_heading_icon(ui, Icon::Zap, "Speed & transfer");
    ui.add_space(8.0);
    ui.columns(2, |cols| {
        let rate = |key| item[key].as_u64().map_or("—".to_owned(), fmt_transfer_rate);
        torrent_metric(
            &mut cols[0],
            "Download",
            rate("rate"),
            Some((Icon::Down, GREEN)),
        );
        torrent_metric(
            &mut cols[1],
            "Upload",
            rate("up_rate"),
            Some((Icon::Up, BLUE)),
        );
    });
}

fn torrent_time(ui: &mut Ui, item: &Value) {
    torrent_heading_icon(ui, Icon::History, "Time information");
    ui.add_space(8.0);
    let remaining = item["eta_sec"]
        .as_u64()
        .map_or("—".to_owned(), fmt_duration);
    let added = item["added"]
        .as_u64()
        .filter(|timestamp| *timestamp > 0)
        .map(|timestamp| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let ago = now.saturating_sub(timestamp / 1_000);
            format!("{} ago", fmt_duration(ago))
        });
    if let Some(added) = added {
        ui.columns(2, |cols| {
            torrent_metric(&mut cols[0], "Remaining", remaining, None);
            torrent_metric(&mut cols[1], "Added", added, None);
        });
    } else {
        torrent_metric(ui, "Remaining", remaining, None);
    }
}

fn torrent_connections(ui: &mut Ui, item: &Value, data: &Value) {
    torrent_heading_icon(ui, Icon::Users, "Peers & connections");
    ui.add_space(8.0);
    ui.columns(2, |cols| {
        let connected = item["peers"]
            .as_u64()
            .map_or("—".to_owned(), |n| n.to_string());
        let routed = data["peers"].as_array().map_or("—".to_owned(), |peers| {
            peers
                .iter()
                .filter(|peer| !string(peer, "via").is_empty())
                .count()
                .to_string()
        });
        torrent_metric(&mut cols[0], "Connected", connected, None);
        torrent_metric(&mut cols[1], "Routed", routed, None);
    });
    ui.add_space(4.0);
    globe::legend(ui, data);
}

fn torrent_heading(ui: &mut Ui, label: &str) {
    ui.label(tight_semibold(label, 18.0).line_height(Some(24.0)));
}

fn torrent_heading_icon(ui: &mut Ui, icon: Icon, label: &str) {
    let colors = palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(vec2(17.0, 17.0), Sense::hover());
        paint_transfer_icon(ui.painter(), rect.center(), icon, colors.fg);
        torrent_heading(ui, label);
    });
}

fn torrent_metric(ui: &mut Ui, label: &str, value: String, icon: Option<(Icon, Color32)>) {
    let colors = palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if let Some((icon, ink)) = icon {
            let (rect, _) = ui.allocate_exact_size(vec2(13.0, 13.0), Sense::hover());
            paint_transfer_icon(ui.painter(), rect.center(), icon, ink);
        }
        muted(ui, label);
    });
    ui.add(
        Label::new(
            numeric(&value, 16.0, true)
                .color(colors.fg)
                .line_height(Some(22.0)),
        )
        .truncate(),
    )
    .on_hover_text(value);
}

fn torrent_peer_list(ui: &mut Ui, state: &Value, data: &Value) {
    let colors = palette(ui);
    torrent_heading(ui, "Peer activity");
    ui.add_space(6.0);
    let compact = ui.available_width() < 510.0;
    if !compact && !array(data, "peers").is_empty() {
        ui.columns(4, |cols| {
            for (col, label) in
                cols.iter_mut()
                    .zip(["Peer address", "Network and client", "Download", "Upload"])
            {
                muted(col, label);
            }
        });
        ui.add_space(2.0);
    }
    detail_list(
        ui,
        data,
        "peers",
        if compact { 36.0 } else { 28.0 },
        |ui, peer| {
            let address = peer["addr"]
                .as_str()
                .or(peer["ip"].as_str())
                .unwrap_or("Peer");
            let via = string(peer, "via");
            let link = array(state, "links").iter().find(|l| l["id"] == via);
            let network = link.map_or(via, |link| string(link, "name"));
            let client = string(peer, "client");
            let down = peer["down"].as_u64().map(fmt_transfer_rate);
            let up = peer["up"].as_u64().map(fmt_transfer_rate);
            if compact {
                let summary = [address, network, client]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                ui.add(Label::new(regular_text(&summary, colors.muted, 12.0, 16.0)).truncate())
                    .on_hover_text(summary);
                ui.horizontal(|ui| {
                    peer_rate(ui, down.as_deref(), "↓", GREEN);
                    peer_rate(ui, up.as_deref(), "↑", BLUE);
                });
            } else {
                let route = [network, client]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                ui.columns(4, |cols| {
                    cols[0]
                        .add(Label::new(regular_text(address, colors.muted, 12.0, 16.0)).truncate())
                        .on_hover_text(address);
                    cols[1]
                        .add(Label::new(regular_text(&route, colors.faint, 12.0, 16.0)).truncate())
                        .on_hover_text(route);
                    peer_rate(&mut cols[2], down.as_deref(), "↓", GREEN);
                    peer_rate(&mut cols[3], up.as_deref(), "↑", BLUE);
                });
            }
        },
    );
}

fn peer_rate(ui: &mut Ui, rate: Option<&str>, arrow: &str, color: Color32) {
    if let Some(rate) = rate {
        num(ui, format!("{arrow} {rate}"), color, 11.0);
    }
}

fn torrent_limits(ui: &mut Ui, draft: &mut TorrentDialog, out: &mut Vec<Action>) {
    torrent_heading(ui, "Speed and sharing limits");
    ui.add_space(6.0);
    text(
        ui,
        "Download limit (KiB/s)",
        &mut draft.down,
        "Leave empty for no download limit",
        false,
    );
    text(
        ui,
        "Upload limit (KiB/s)",
        &mut draft.up,
        "Leave empty for no upload limit",
        false,
    );
    ui.horizontal_wrapped(|ui| {
        ui.label("Stop sharing");
        combo(
            ui,
            "torrent-ratio-mode",
            &mut draft.ratio_mode,
            &[
                ("global", "From settings"),
                ("at", "At a ratio"),
                ("never", "Never"),
            ],
            "Choose when this torrent stops sharing",
        );
    });
    if draft.ratio_mode == "at" {
        text(
            ui,
            "Ratio",
            &mut draft.ratio,
            "Use 1.0 to share the downloaded size",
            false,
        );
    }
    let at = draft
        .ratio
        .trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0.0);
    let ratio = if draft.ratio_mode == "never" {
        Some(-1.0)
    } else if draft.ratio_mode == "at" {
        at
    } else {
        None
    };
    if let Some((down, up)) = decimal(&draft.down, 1024.0)
        .zip(decimal(&draft.up, 1024.0))
        .filter(|_| draft.ratio_mode != "at" || at.is_some())
    {
        if button(
            ui,
            "Save limits",
            "Apply speed and sharing limits to this torrent",
        )
        .clicked()
        {
            fire(
                out,
                "set_torrent_limits",
                json!({"id":draft.id,"down":down,"up":up,"ratio":ratio}),
            );
        }
    } else {
        warning(ui, "Enter valid non-negative numbers for speed and ratio.");
    }
}

fn torrent_selection_actions(
    ui: &mut Ui,
    data: &Value,
    draft: &TorrentDialog,
    out: &mut Vec<Action>,
) -> bool {
    let files = array(data, "files");
    let need = files
        .iter()
        .zip(&draft.priorities)
        .filter(|(_, p)| **p > 0)
        .fold(0_u64, |n, (f, _)| {
            n.saturating_add(number(f, "size").saturating_sub(number(f, "done")))
        });
    let free = data["freeSpace"].as_u64();
    let fits = free.is_none_or(|free| need <= free);
    if let Some(free) = free {
        muted(
            ui,
            format!("Needs {} · {} free", fmt_size(need), fmt_size(free)),
        );
    }
    if !fits {
        warning(ui, "The selected files don’t fit on this drive.");
    }
    ui.horizontal_wrapped(|ui| {
        if button(
            ui,
            "Don’t add",
            "Remove this torrent and keep any existing files",
        )
        .clicked()
        {
            fire(
                out,
                "remove_download",
                json!({"id":draft.id,"deleteFiles":false}),
            );
            return true;
        }
        if button(
            ui,
            "Decide later",
            "Keep the torrent waiting in Downloads until you choose files",
        )
        .clicked()
        {
            return true;
        }
        let ready = !files.is_empty() && draft.priorities.iter().any(|p| *p > 0);
        for (start, label, tip) in [
            (
                false,
                "Add paused",
                "Keep the selected files and leave the torrent paused",
            ),
            (
                true,
                "Start download",
                "Start downloading the selected files",
            ),
        ] {
            if button_enabled(ui, label, ready && (!start || fits), tip).clicked() {
                fire(
                    out,
                    "confirm_torrent",
                    json!({"id":draft.id,"priorities":draft.priorities,"start":start}),
                );
                return true;
            }
        }
        false
    })
    .inner
}

#[derive(Default)]
struct TorrentFileNode {
    name: String,
    path: String,
    size: u64,
    children: Vec<usize>,
    members: Vec<usize>,
    file: Option<usize>,
}

struct TorrentFileTree {
    nodes: Vec<TorrentFileNode>,
    expanded: HashSet<usize>,
    leaves: Vec<usize>,
    rows: Vec<(usize, usize)>,
    filter: String,
    dirty: bool,
}

impl TorrentFileTree {
    fn new(files: &[Value]) -> Self {
        let mut tree = Self {
            nodes: vec![TorrentFileNode::default()],
            expanded: HashSet::new(),
            leaves: Vec::with_capacity(files.len()),
            rows: Vec::new(),
            filter: String::new(),
            dirty: true,
        };
        let mut folders = BTreeMap::<String, usize>::new();
        for (i, file) in files.iter().enumerate() {
            let path = transfer_file_path(file);
            let steps: Vec<_> = path.splitn(48, '/').collect();
            let mut parent = 0;
            let size = number(file, "size");
            let mut path = String::new();
            for step in &steps[..steps.len().saturating_sub(1)] {
                if !path.is_empty() {
                    path.push('/');
                }
                path.push_str(step);
                let node = if let Some(existing) = folders.get(&path) {
                    *existing
                } else {
                    let index = tree.nodes.len();
                    tree.nodes.push(TorrentFileNode {
                        name: (*step).to_owned(),
                        path: path.clone(),
                        ..Default::default()
                    });
                    tree.nodes[parent].children.push(index);
                    folders.insert(path.clone(), index);
                    index
                };
                tree.nodes[node].members.push(i);
                tree.nodes[node].size = tree.nodes[node].size.saturating_add(size);
                parent = node;
            }
            let index = tree.nodes.len();
            tree.nodes.push(TorrentFileNode {
                name: steps.last().copied().unwrap_or("File").to_owned(),
                path: transfer_file_path(file).to_owned(),
                size,
                members: vec![i],
                file: Some(i),
                ..Default::default()
            });
            tree.nodes[parent].children.push(index);
            tree.leaves.push(index);
        }
        for i in 0..tree.nodes.len() {
            if tree.nodes[i].children.len() <= 1 {
                continue;
            }
            let mut children = std::mem::take(&mut tree.nodes[i].children);
            children.sort_by(|&a, &b| {
                let a = &tree.nodes[a];
                let b = &tree.nodes[b];
                a.file
                    .is_some()
                    .cmp(&b.file.is_some())
                    .then_with(|| natural_compare(&a.name, &b.name))
            });
            tree.nodes[i].children = children;
        }
        let mut root = 0;
        while let [only] = tree.nodes[root].children.as_slice() {
            if tree.nodes[*only].file.is_some() {
                break;
            }
            tree.expanded.insert(*only);
            root = *only;
        }
        if root == 0 {
            tree.expanded.extend(
                tree.nodes[0]
                    .children
                    .iter()
                    .copied()
                    .filter(|i| tree.nodes[*i].file.is_none()),
            );
        }
        tree
    }

    fn refresh_rows(&mut self, filter: &str) {
        if !self.dirty && self.filter == filter {
            return;
        }
        self.rows.clear();
        if filter.is_empty() {
            append_torrent_rows(&self.nodes, &self.expanded, 0, 0, &mut self.rows);
        } else {
            self.rows.extend(
                self.leaves
                    .iter()
                    .copied()
                    .filter(|i| self.nodes[*i].path.to_lowercase().contains(filter))
                    .map(|i| (i, 0)),
            );
        }
        self.filter.clear();
        self.filter.push_str(filter);
        self.dirty = false;
    }
}

fn transfer_file_path(file: &Value) -> &str {
    file["path"]
        .as_str()
        .or(file["name"].as_str())
        .unwrap_or("File")
}

fn append_torrent_rows(
    nodes: &[TorrentFileNode],
    expanded: &HashSet<usize>,
    root: usize,
    depth: usize,
    rows: &mut Vec<(usize, usize)>,
) {
    for &child in &nodes[root].children {
        rows.push((child, depth));
        if expanded.contains(&child) {
            append_torrent_rows(nodes, expanded, child, depth + 1, rows);
        }
    }
}

fn transfer_file_priority(draft: &TorrentDialog, files: &[Value], index: usize) -> u8 {
    draft
        .priorities
        .get(index)
        .copied()
        .filter(|_| draft.choosing)
        .unwrap_or_else(|| {
            files.get(index).map_or(1, |file| {
                file["priority"].as_u64().unwrap_or(1).min(3) as u8
            })
        })
}

fn set_torrent_file_priorities(
    draft: &mut TorrentDialog,
    files: &[Value],
    members: &[usize],
    value: u8,
    select_only: bool,
    out: &mut Vec<Action>,
) {
    let applicable = members
        .iter()
        .copied()
        .filter(|&i| !select_only || transfer_file_priority(draft, files, i) == 0);
    if draft.choosing {
        let affected: Vec<_> = applicable.collect();
        for index in affected {
            if let Some(priority) = draft.priorities.get_mut(index) {
                *priority = value;
            }
        }
    } else {
        let indices: Vec<_> = applicable
            .filter_map(|i| files.get(i).map(|file| number(file, "index")))
            .collect();
        if !indices.is_empty() {
            fire(
                out,
                "set_file_priority",
                json!({"id":draft.id,"files":indices,"priority":value}),
            );
            draft.requested = None;
        }
    }
}

fn torrent_files(ui: &mut Ui, files: &[Value], draft: &mut TorrentDialog, out: &mut Vec<Action>) {
    let colors = palette(ui);
    if draft.choosing && draft.priorities.len() != files.len() {
        draft.priorities = files
            .iter()
            .map(|file| file["priority"].as_u64().unwrap_or(1).min(3) as u8)
            .collect();
    }
    let mut tree = draft
        .files
        .take()
        .filter(|tree| tree.leaves.len() == files.len())
        .unwrap_or_else(|| TorrentFileTree::new(files));
    let mut toggle_all = None;
    ui.horizontal_wrapped(|ui| {
        let width = (ui.available_width() - 230.0).max(160.0);
        let finder = field_style(ui, |ui| {
            ui.add_sized(
                [width, 32.0],
                TextEdit::singleline(&mut draft.filter)
                    .desired_width((width - 46.0).max(80.0))
                    .font(FontId::proportional(13.0))
                    .vertical_align(Align::Center)
                    .hint_text(regular_text(
                        "Find files (e.g. .mkv, 1080p, S01E03)",
                        colors.faint,
                        13.0,
                        19.5,
                    ))
                    .margin(Margin {
                        left: 31,
                        right: 7,
                        top: 5,
                        bottom: 5,
                    }),
            )
        })
        .on_hover_text("Filter files by name or extension.");
        paint_transfer_icon(
            ui.painter(),
            finder.rect.left_center() + vec2(17.0, 0.0),
            Icon::Find,
            colors.faint,
        );
        let filters = !draft.filter.trim().is_empty();
        if button(
            ui,
            if filters { "Tick matches" } else { "All" },
            "Tick every matching file.",
        )
        .clicked()
        {
            toggle_all = Some(true);
        }
        if (draft.choosing || filters)
            && button(
                ui,
                if filters { "Untick matches" } else { "None" },
                "Untick every matching file.",
            )
            .clicked()
        {
            toggle_all = Some(false);
        }
    });
    let filter = draft.filter.trim().to_lowercase();
    tree.refresh_rows(&filter);
    let filtered = !filter.is_empty();
    if let Some(ticked) = toggle_all {
        let target: Vec<_> = if filtered {
            tree.rows
                .iter()
                .filter_map(|(node, _)| tree.nodes[*node].file)
                .collect()
        } else {
            (0..files.len()).collect()
        };
        set_torrent_file_priorities(draft, files, &target, u8::from(ticked), ticked, out);
    }
    Frame::new()
        .fill(colors.surface)
        .corner_radius(6)
        .stroke(Stroke::new(1.0_f32, colors.line))
        .inner_margin(Margin::same(4))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if tree.rows.is_empty() {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    faint(
                        ui,
                        if files.is_empty() {
                            "No file list yet.".to_owned()
                        } else {
                            format!("No file matches “{filter}”.")
                        },
                    );
                });
                ui.add_space(12.0);
            } else {
                ui.spacing_mut().item_spacing.y = 0.0;
                let height = (ui.ctx().content_rect().height() * 0.46).max(125.0);
                ScrollArea::vertical()
                    .id_salt("torrent-file-tree")
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show_rows(ui, 36.0, tree.rows.len(), |ui, range| {
                        for i in range {
                            let (index, depth) = tree.rows[i];
                            ui.push_id(index, |ui| {
                                let change = torrent_file_row(
                                    ui, draft, &tree, files, index, depth, filtered,
                                );
                                match change {
                                    FileRowChange::Expand => {
                                        if !tree.expanded.remove(&index) {
                                            tree.expanded.insert(index);
                                        }
                                        tree.dirty = true;
                                    }
                                    FileRowChange::Checked(checked) => {
                                        set_torrent_file_priorities(
                                            draft,
                                            files,
                                            &tree.nodes[index].members,
                                            u8::from(checked),
                                            checked,
                                            out,
                                        );
                                    }
                                    FileRowChange::Priority(priority) => {
                                        set_torrent_file_priorities(
                                            draft,
                                            files,
                                            &tree.nodes[index].members,
                                            priority,
                                            false,
                                            out,
                                        );
                                    }
                                    FileRowChange::None => {}
                                }
                            });
                        }
                    });
            }
        });
    let (count, picked, all) =
        files
            .iter()
            .enumerate()
            .fold((0, 0u64, 0u64), |(count, picked, total), (i, f)| {
                let size = number(f, "size");
                let selected = transfer_file_priority(draft, files, i) > 0;
                (
                    count + usize::from(selected),
                    picked.saturating_add(if selected { size } else { 0 }),
                    total.saturating_add(size),
                )
            });
    if count == 0 && !files.is_empty() {
        warning(ui, "Nothing ticked. Tick at least one file.");
    } else if !files.is_empty() {
        num(
            ui,
            format!(
                "{count} of {} files · {} of {}",
                files.len(),
                fmt_size(picked),
                fmt_size(all)
            ),
            colors.faint,
            12.0,
        );
    }
    draft.files = Some(tree);
}

enum FileRowChange {
    None,
    Expand,
    Checked(bool),
    Priority(u8),
}

fn torrent_file_row(
    ui: &mut Ui,
    draft: &TorrentDialog,
    tree: &TorrentFileTree,
    files: &[Value],
    index: usize,
    depth: usize,
    filtered: bool,
) -> FileRowChange {
    let colors = palette(ui);
    let node = &tree.nodes[index];
    crate::ui::request_filename_font(ui.ctx(), &node.name);
    let folder = node.file.is_none();
    let expanded = tree.expanded.contains(&index);
    let priority = node
        .members
        .first()
        .map_or(0, |&member| transfer_file_priority(draft, files, member));
    let selected = node
        .members
        .iter()
        .filter(|&&member| transfer_file_priority(draft, files, member) > 0)
        .count();
    let checked = selected == node.members.len();
    let mixed = selected > 0 && !checked;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
    if ui.rect_contains_pointer(row) {
        ui.painter().rect_filled(row, 8, colors.raised);
    }
    let rect = Rect::from_min_max(
        row.min + vec2(8.0 + depth.min(12) as f32 * 18.0, 0.0),
        row.max - vec2(7.0, 0.0),
    );
    let mut right = ui.new_child(
        UiBuilder::new()
            .id_salt("file-priority")
            .max_rect(rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    right.spacing_mut().item_spacing.x = 8.0;
    let mut action = FileRowChange::None;
    if selected > 0 {
        let mut next = if mixed {
            "mixed".to_owned()
        } else {
            priority.to_string()
        };
        let starting = next.clone();
        combo_sized(
            &mut right,
            "priority",
            &mut next,
            PRIORITIES,
            86.0,
            "Choose which files download first.",
        );
        if next != starting {
            if let Ok(n) = next.parse::<u8>() {
                action = FileRowChange::Priority(n);
            }
        }
    } else {
        right.add_space(86.0);
    }
    num(&mut right, fmt_size(node.size), colors.faint, 12.0);
    if !draft.choosing {
        if let Some(file) = node
            .file
            .and_then(|i| files.get(i))
            .filter(|_| selected > 0)
        {
            let done = number(file, "done");
            let ratio = if node.size > 0 {
                (done as f64 / node.size as f64).min(1.0)
            } else {
                1.0
            };
            let (bar, tip) = right.allocate_exact_size(vec2(74.0, 4.0), Sense::hover());
            right.painter().rect_filled(bar, 2, TRACK);
            right.painter().rect_filled(
                Rect::from_min_size(bar.min, vec2(bar.width() * ratio as f32, bar.height())),
                2,
                Color32::from_gray(182),
            );
            tip.on_hover_text(format!(
                "{} of {} downloaded",
                fmt_size(done),
                fmt_size(node.size)
            ));
        }
    }
    let left_box = Rect::from_min_max(
        rect.min,
        pos2(
            (right.min_rect().left() - 8.0).max(rect.left() + 55.0),
            rect.bottom(),
        ),
    );
    let mut left = ui.new_child(
        UiBuilder::new()
            .id_salt("file-name")
            .max_rect(left_box)
            .layout(Layout::left_to_right(Align::Center)),
    );
    left.spacing_mut().item_spacing.x = 9.0;
    if folder {
        let tip = if expanded {
            "Hide what’s in this folder."
        } else {
            "Show what’s in this folder."
        };
        let (arrow, response) = left.allocate_exact_size(vec2(16.0, 24.0), Sense::click());
        response.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Button,
                true,
                format!(
                    "{} {}",
                    if expanded { "Collapse" } else { "Expand" },
                    node.name
                ),
            )
        });
        paint_transfer_icon(
            left.painter(),
            arrow.center(),
            if expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            if response.hovered() || response.has_focus() {
                colors.fg
            } else {
                colors.faint
            },
        );
        if response.on_hover_text(tip).clicked() {
            action = FileRowChange::Expand;
        }
    } else {
        left.add_space(16.0);
    }
    let (check, response) = left.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::Checkbox,
            true,
            checked,
            format!("Download {}", node.name),
        )
    });
    left.painter().rect_stroke(
        check,
        5,
        Stroke::new(
            1.0_f32,
            if response.has_focus() {
                colors.fg
            } else {
                Color32::from_gray(54)
            },
        ),
        StrokeKind::Inside,
    );
    if checked || mixed {
        left.painter().rect_filled(check, 5, colors.fg);
        if mixed {
            left.painter().line_segment(
                [
                    check.center() - vec2(4.0, 0.0),
                    check.center() + vec2(4.0, 0.0),
                ],
                Stroke::new(1.4_f32, colors.surface),
            );
        } else {
            paint_transfer_icon(left.painter(), check.center(), Icon::Check, colors.surface);
        }
    }
    let tip = if checked {
        "Untick to skip this selection."
    } else {
        "Tick to download this selection."
    };
    if response.on_hover_text(tip).clicked() {
        action = FileRowChange::Checked(!checked);
    }
    let (icon, _) = left.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    paint_transfer_icon(
        left.painter(),
        icon.center(),
        if folder { Icon::Folder } else { Icon::File },
        if selected > 0 {
            colors.muted
        } else {
            colors.faint
        },
    );
    let name = if filtered { &node.path } else { &node.name };
    let label = left.add(
        Label::new(RichText::new(name).size(13.0).color(if selected > 0 {
            colors.fg
        } else {
            colors.faint
        }))
        .truncate()
        .sense(if folder {
            Sense::click()
        } else {
            Sense::hover()
        }),
    );
    if folder {
        if label
            .on_hover_text(if expanded {
                "Collapse this folder."
            } else {
                "Expand this folder."
            })
            .clicked()
        {
            action = FileRowChange::Expand;
        }
        num(
            &mut left,
            format!("{} files", node.members.len()),
            colors.faint,
            11.0,
        );
    } else {
        label.on_hover_text(&node.path);
    }
    action
}

fn detail_list(
    ui: &mut Ui,
    data: &Value,
    key: &str,
    row_height: f32,
    mut row: impl FnMut(&mut Ui, &Value),
) {
    let entries = array(data, key);
    if entries.is_empty() {
        muted(ui, format!("No {key} to show."));
        return;
    }
    let height = (ui.available_height() - 12.0).max(row_height);
    ScrollArea::vertical()
        .id_salt(key)
        .auto_shrink([false, false])
        .max_height(height)
        .show_rows(ui, row_height, entries.len(), |ui, range| {
            for entry in &entries[range] {
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), row_height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        row(ui, entry);
                    },
                );
            }
        });
}

fn pieces(ui: &mut Ui, data: &Value) {
    let colors = palette(ui);
    let entries = array(data, "pieces");
    if entries.is_empty() {
        muted(ui, "Start the torrent to see which pieces are on disk.");
        return;
    }
    let columns = 40;
    let rows = entries.len().div_ceil(columns);
    let spacing = ((ui.available_width() - 8.0) / columns as f32).min(17.0);
    let (rect, _) = ui.allocate_exact_size(
        vec2(spacing * columns as f32, spacing * rows as f32),
        egui::Sense::hover(),
    );
    for (index, piece) in entries.iter().enumerate() {
        let pos = rect.min
            + vec2(
                (index % columns) as f32 * spacing,
                (index / columns) as f32 * spacing,
            );
        let fraction = piece.as_f64().unwrap_or_default().clamp(0.0, 1.0) as f32;
        ui.painter().rect_filled(
            egui::Rect::from_min_size(pos, vec2(spacing - 2.0, spacing - 2.0)),
            2,
            colors.line.lerp_to_gamma(BLUE, fraction),
        );
    }
    muted(ui, format!("{} pieces", number(data, "pieceCount")));
}

#[derive(Clone, Copy)]
pub enum Picker {
    Folder,
    Executable,
    DownloadFile,
    // @personal-begin
    Bookmarks,
    ExportBookmarks,
    ImportProviders,
    ExportProviders,
    ExportProvidersJson,
    // @personal-end
    WireGuard,
    ExportWireGuard,
    Backup,
    ExportBackup,
}

#[cfg(windows)]
pub fn pick_path(kind: Picker, initial: Option<&Path>) -> Option<PathBuf> {
    use std::{
        ffi::{c_void, OsString},
        mem,
        os::windows::ffi::{OsStrExt, OsStringExt},
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED},
        UI::{
            Controls::Dialogs::{
                GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
                OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
            },
            Input::KeyboardAndMouse::GetActiveWindow,
            Shell::{
                SHBrowseForFolderW, SHGetPathFromIDListW, BFFM_INITIALIZED, BFFM_SETSELECTIONW,
                BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW,
            },
            WindowsAndMessaging::SendMessageW,
        },
    };
    let mut buffer = vec![0u16; 32_768];
    let initial: Vec<u16> = initial
        .filter(|p| p.is_dir())
        .map(|p| p.as_os_str().encode_wide().chain([0]).collect())
        .unwrap_or_default();
    let wide = |value: &str| value.encode_utf16().chain([0]).collect::<Vec<_>>();
    let owner = unsafe { GetActiveWindow() };
    if matches!(kind, Picker::Folder) {
        unsafe extern "system" fn initial_folder(
            window: HWND,
            message: u32,
            _: LPARAM,
            data: LPARAM,
        ) -> i32 {
            if message == BFFM_INITIALIZED && data != 0 {
                // The dialog uses the initial path only while SHBrowseForFolderW is running.
                unsafe {
                    SendMessageW(window, BFFM_SETSELECTIONW, 1 as WPARAM, data);
                }
            }
            0
        }
        let title = wide("Choose a folder");
        let mut display = [0u16; 260];
        // Initialize the thread for the new-style folder dialog and balance successful calls.
        let init = unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        let info = BROWSEINFOW {
            hwndOwner: owner,
            pszDisplayName: display.as_mut_ptr(),
            lpszTitle: title.as_ptr(),
            ulFlags: BIF_RETURNONLYFSDIRS | if init >= 0 { BIF_NEWDIALOGSTYLE } else { 0 },
            lpfn: Some(initial_folder),
            lParam: if initial.is_empty() {
                0
            } else {
                initial.as_ptr() as LPARAM
            },
            ..Default::default()
        };
        let picked = unsafe {
            let item = SHBrowseForFolderW(&info);
            let ok = !item.is_null() && SHGetPathFromIDListW(item, buffer.as_mut_ptr()) != 0;
            if !item.is_null() {
                CoTaskMemFree(item.cast::<c_void>());
            }
            if init >= 0 {
                CoUninitialize();
            }
            ok
        };
        return picked.then(|| {
            PathBuf::from(OsString::from_wide(
                &buffer[..buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len())],
            ))
        });
    }
    let (title, filter, ext, filename) = match kind {
        Picker::Executable => (
            "Choose a program",
            "Applications (*.exe)\0*.exe\0",
            "exe",
            None,
        ),
        Picker::DownloadFile => (
            "Open a download file",
            "Download files (*.torrent; *.meta4)\0*.torrent;*.meta4\0Torrent files (*.torrent)\0*.torrent\0Metalink files (*.meta4)\0*.meta4\0",
            "",
            None,
        ),
        // @personal-begin
        Picker::Bookmarks => (
            "Import bookmarks",
            "Bookmarks (*.json)\0*.json\0",
            "json",
            None,
        ),
        Picker::ImportProviders => (
            "Import providers", "Providers (*.zip, *.json)\0*.zip;*.json\0", "zip", None,
        ),
        Picker::ExportProvidersJson => (
            "Export providers", "Provider JSON (*.json)\0*.json\0", "json", Some("twintunnel-providers.json"),
        ),
        Picker::ExportProviders => (
            "Export providers", "Provider ZIP (*.zip)\0*.zip\0", "zip", Some("twintunnel-providers.zip"),
        ),
        Picker::ExportBookmarks => (
            "Export bookmarks",
            "Bookmarks (*.json)\0*.json\0",
            "json",
            Some("twintunnel-bookmarks.json"),
        ),
        // @personal-end
        Picker::WireGuard => (
            "Import a WireGuard profile",
            "WireGuard profiles (*.conf)\0*.conf\0",
            "conf",
            None,
        ),
        Picker::ExportWireGuard => (
            "Export a WireGuard profile",
            "WireGuard profiles (*.conf)\0*.conf\0",
            "conf",
            Some("twintunnel.conf"),
        ),
        Picker::Backup => (
            "Choose a backup file",
            "TwinTunnel backups (*.ttbackup)\0*.ttbackup\0",
            "ttbackup",
            None,
        ),
        Picker::ExportBackup => (
            "Export a backup",
            "TwinTunnel backups (*.ttbackup)\0*.ttbackup\0",
            "ttbackup",
            Some("twintunnel-backup.ttbackup"),
        ),
        Picker::Folder => unreachable!(),
    };
    if let Some(name) = filename {
        for (target, value) in buffer.iter_mut().zip(name.encode_utf16()) {
            *target = value;
        }
    }
    let title = wide(title);
    let filter = wide(filter);
    let ext = wide(ext);
    let mut info = OPENFILENAMEW {
        lStructSize: mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrInitialDir: if initial.is_empty() {
            ptr::null()
        } else {
            initial.as_ptr()
        },
        lpstrTitle: title.as_ptr(),
        lpstrDefExt: if ext.len() == 1 {
            ptr::null()
        } else {
            ext.as_ptr()
        },
        Flags: OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | if filename.is_some() {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            },
        ..Default::default()
    };
    // The common dialog writes into the owned UTF-16 buffer and does not retain the pointers.
    let picked = unsafe {
        if filename.is_some() {
            GetSaveFileNameW(&mut info)
        } else {
            GetOpenFileNameW(&mut info)
        }
    };
    (picked != 0).then(|| {
        PathBuf::from(OsString::from_wide(
            &buffer[..buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len())],
        ))
    })
}

#[cfg(not(windows))]
pub fn pick_path(_kind: Picker, _initial: Option<&Path>) -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn choose_download_file() -> Result<Option<PathBuf>, &'static str> {
    use windows_sys::Win32::UI::Controls::Dialogs::CommDlgExtendedError;

    let path = pick_path(Picker::DownloadFile, None);
    // Windows returns zero for a user dismissal and an error code for a failed file dialog.
    if path.is_none() && unsafe { CommDlgExtendedError() } != 0 {
        return Err("Windows couldn’t open the download file picker.");
    }
    Ok(path)
}

#[cfg(not(windows))]
fn choose_download_file() -> Result<Option<PathBuf>, &'static str> {
    Err("The file picker is available in the Windows app.")
}

// @personal-begin
fn read_text_limited(path: &Path, limit: u64) -> std::io::Result<String> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("Choose a regular file"));
    }
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text)?;
    if text.len() as u64 > limit {
        return Err(std::io::Error::other("File is too large"));
    }
    Ok(text)
}
// @personal-end

#[cfg(test)]
mod tests {
    use super::*;

    fn transfer_frame(width: f32, scale: f32, mut show: impl FnMut(&mut Ui)) -> egui::FullOutput {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 760.0))),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(scale);
        let mut desktop = crate::ui::Desktop::default();
        let _ = ctx.run(input.clone(), |ctx| {
            desktop.show(ctx, &Value::Null);
        });
        ctx.run(input, |ctx| {
            egui::SidePanel::left("test-rail")
                .exact_width(200.0)
                .show(ctx, |_| {});
            egui::CentralPanel::default()
                .frame(Frame::new().inner_margin(Margin::symmetric(28, 20)))
                .show(ctx, |ui| show(ui));
        })
    }

    fn transfer_label(output: &egui::FullOutput, label: &str) -> (Rect, f32) {
        fn find<'a>(shape: &'a Shape, label: &str) -> Option<&'a egui::epaint::TextShape> {
            match shape {
                Shape::Text(text) if text.galley.text() == label => Some(text),
                Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
                _ => None,
            }
        }
        let (text, clip) = output
            .shapes
            .iter()
            .find_map(|shape| find(&shape.shape, label).map(|text| (text, shape.clip_rect)))
            .unwrap_or_else(|| panic!("Missing transfer label {label:?}"));
        let bounds = text.visual_bounding_rect();
        let row = &text.galley.rows[0];
        let baseline = text.pos.y + row.pos.y + row.glyphs[0].pos.y;
        assert!(
            clip.expand(0.25).contains_rect(bounds),
            "{label:?} is clipped: {bounds:?} outside {clip:?}"
        );
        (bounds, baseline)
    }

    #[test]
    fn torrent_backdrop_keeps_its_position_without_peers_on_other_tabs() {
        let mut state = json!({
            "downloads": [{"id": "torrent", "kind": "torrent"}],
            "transfer": {"detail": {
                "id": "torrent", "section": "overview", "data": {"peers": []}
            }}
        });
        let mut pages = TransferPages::default();
        assert!(pages.torrent_backdrop(&state).is_none());

        state["transfer"]["autoFiles"] = json!(["torrent"]);
        let (_, detail) = pages
            .torrent_backdrop(&state)
            .expect("automatic Files page");
        assert!(detail.is_null());

        for tab in ["overview", "peers", "files", "trackers", "options"] {
            let mut draft = TorrentDialog::new(&state["downloads"][0], false);
            draft.tab = tab;
            pages.download_dialog = Some(DownloadDialog::Torrent(draft));
            let (item, detail) = pages.torrent_backdrop(&state).expect("torrent globe");
            assert_eq!(item["id"], "torrent");
            if matches!(tab, "overview" | "peers") {
                assert_eq!(detail, &state["transfer"]["detail"]["data"]);
            } else {
                assert!(detail.is_null());
            }
        }

        state["transfer"]["detail"]["id"] = json!("stale-torrent");
        pages.download_dialog = Some(DownloadDialog::Torrent(TorrentDialog::new(
            &state["downloads"][0],
            false,
        )));
        let (_, detail) = pages.torrent_backdrop(&state).expect("torrent globe");
        assert!(detail.is_null());
    }

    #[test]
    fn mixed_selection_networks_dialog_submits_only_ids_and_networks() {
        let ctx = egui::Context::default();
        let mut desktop = crate::ui::Desktop::default();
        let mut state = crate::model::Demo::default().state;
        state["downloads"][0]["status"] = json!("paused");
        state["downloads"][0]["hold"] = json!("files");
        state["downloads"][0]["networks"] = json!(["wifi"]);
        state["links"].as_array_mut().unwrap().push(json!({
            "id": "test-annex", "name": "Annex", "usable": true
        }));
        let input = |events| egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1240.0, 820.0))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input(Vec::new()), |ctx| {
            desktop.show(ctx, &state);
        });

        let mut pages = TransferPages {
            selected: HashSet::from(["active".to_owned(), "paused".to_owned()]),
            ..Default::default()
        };
        let run = |pages: &mut TransferPages, events| {
            let mut out = Vec::new();
            let frame = ctx.run(input(events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| pages.downloads(ui, &state, &mut out));
            });
            (frame, out)
        };
        let click = |pages: &mut TransferPages, pos| {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: egui::Modifiers::NONE,
            };
            assert!(
                run(pages, vec![egui::Event::PointerMoved(pos), button(true)])
                    .1
                    .is_empty()
            );
            run(pages, vec![button(false)])
        };

        let (frame, actions) = run(&mut pages, Vec::new());
        assert!(actions.is_empty());
        click(&mut pages, transfer_label(&frame, "Networks…").0.center());
        assert!(matches!(
            pages.download_dialog,
            Some(DownloadDialog::Networks { picked: false, .. })
        ));
        let (frame, _) = run(&mut pages, Vec::new());
        click(&mut pages, transfer_label(&frame, "Ethernet").0.center());
        let (frame, _) = run(&mut pages, Vec::new());
        click(&mut pages, transfer_label(&frame, "Annex").0.center());

        let (frame, _) = run(&mut pages, Vec::new());
        let (_, actions) = click(
            &mut pages,
            transfer_label(&frame, "Save networks").0.center(),
        );
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].0, "set_download_networks");
        assert_eq!(
            actions[0].1,
            json!({"ids":["active","paused"],"networks":["ethernet","test-annex"]})
        );
    }

    #[test]
    fn long_network_name_does_not_expand_the_picker() {
        let options = [json!({"id":"long", "name":"Long network name ".repeat(20)})];
        let mut routes = vec!["long".to_owned()];
        let frame = transfer_frame(980.0, 1.25, |ui| {
            ui.horizontal(|ui| {
                route_picker(ui, "long-route-name", &mut routes, &options);
                ui.label("Next control");
            });
        });
        let (selected, _) = transfer_label(&frame, "1 network");
        let (next, _) = transfer_label(&frame, "Next control");
        assert!((next.left() - selected.left()) < 155.0);
    }

    #[test]
    fn mixed_sources_submit_the_same_network_choice_for_http_and_torrents() {
        let mut pages = TransferPages::default();
        let mut out = Vec::new();
        let sources = [
            "https://downloads.example.invalid/example.zip".to_owned(),
            "magnet:?xt=urn:btih:1cc231c2ecac7361b76a4ce57ab917c8e665bf50".to_owned(),
        ];
        pages.submit(&mut out, &sources, None, None, &["wifi".to_owned()]);
        assert_eq!(out.len(), 2);
        for action in &out {
            assert_eq!(action.0, "add_download");
            assert_eq!(action.1["networks"], json!(["wifi"]));
        }
        assert_eq!(out[0].1["chooseFiles"], false);
        assert_eq!(out[1].1["chooseFiles"], true);
    }

    #[test]
    fn metalink_mirror_label_keeps_url_path_and_query_private() {
        assert_eq!(
            mirror_label(
                1,
                "https://mirror.example.invalid/private/file?token=example"
            ),
            "Mirror 2 · mirror.example.invalid"
        );
    }

    #[test]
    fn stopping_torrent_has_a_distinct_status() {
        let item = json!({"id":"fixture", "name":"Test", "kind":"torrent", "status":"stopping"});
        let mut pages = TransferPages::default();
        let output = transfer_frame(980.0, 1.0, |ui| {
            pages.download_row(ui, &json!({"links":[]}), &item, &[], &mut Vec::new());
        });
        transfer_label(&output, "Stopping");
        assert!(!can_set_download_networks(&item));
    }

    #[test]
    fn download_metadata_and_route_joins_fit_at_supported_scales() {
        let mib = 1024_u64.pow(2);
        let item = json!({
            "id":"preview-fedora", "name":"Fedora Workstation Live 43 — ".repeat(25),
            "kind":"torrent", "status":"running", "done":1608*mib, "total":2730*mib,
            "peers":12, "up_rate":2*mib, "rate":8*mib, "eta_sec":125, "ratio":0.23,
            "uploaded":369*mib, "down_limit":64*mib, "per_link":{"a":1100*mib,"b":508*mib}
        });
        let state = json!({"links":[
            {"id":"a","name":"Ethernet","color":"#60a5fa"},
            {"id":"b","name":"Wi-Fi","color":"#f472b6"}
        ]});
        for width in [980.0, 1240.0] {
            for scale in [1.0, 1.25, 1.5] {
                let mut pages = TransferPages::default();
                let output = transfer_frame(width, scale, |ui| {
                    pages.download_row(ui, &state, &item, &[], &mut Vec::new());
                });
                assert_eq!(output.pixels_per_point, scale);
                let (_, status) = transfer_label(&output, "Downloading");
                let (_, peers) = transfer_label(&output, "12 peers");
                let (_, rate) = transfer_label(&output, "↓ 8.0 MB/s");
                assert!((status - peers).abs() < 0.5);
                assert!((rate - peers).abs() < 0.5);
                let rectangle = |ink| {
                    output
                        .shapes
                        .iter()
                        .find_map(|shape| match &shape.shape {
                            Shape::Rect(rect) if rect.fill == ink => Some((rect, shape.clip_rect)),
                            _ => None,
                        })
                        .expect("transfer bar shape")
                };
                let (track, _) = rectangle(TRACK);
                let (first, first_clip) = rectangle(color(&state["links"][0]));
                let (second, second_clip) = rectangle(color(&state["links"][1]));
                assert_eq!(first.rect, second.rect);
                assert_eq!(first_clip.right(), second_clip.left());
                assert!(
                    first.rect.left() < first_clip.right()
                        && first_clip.right() < first.rect.right()
                );
                assert!(
                    ((first.rect.width() / track.rect.width()) - progress(&item)).abs() < 0.001
                );
            }
        }
    }

    // @personal-begin
    #[test]
    fn search_preserves_swarm_counts_with_long_name_and_provider() {
        let state = json!({
            "live":true,
            "search":{
                "settings":{"safe":true},
                "searched":true,
                "hits":[{
                    "name":"Fedora Workstation Live 43 — ".repeat(25),
                    "provider":"Fedora community index ".repeat(20), "category":"apps",
                    "size":2730*1024_u64.pow(2), "seeders":1482, "peers":935, "uploaded":1710000000,
                    "magnet":"magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
                    "details":"https://example.invalid/torrent"
                }]
            }
        });
        for width in [980.0, 1240.0] {
            for scale in [1.0, 1.25, 1.5] {
                let mut pages = TransferPages::default();
                let output = transfer_frame(width, scale, |ui| {
                    pages.search(ui, &state, &mut Vec::new());
                });
                let (seeds, _) = transfer_label(&output, "1482 seeding");
                let (peers, _) = transfer_label(&output, "935 downloading");
                let (action, _) = transfer_label(&output, "Download");
                assert!((seeds.center().y - peers.center().y).abs() < 1.0);
                assert!(seeds.right() < peers.left() && peers.right() < action.left());
            }
        }
    }
    // @personal-end

    #[test]
    fn source_parser_and_queue_order() {
        assert_eq!(
            source_list("  https://example.invalid/file\nmagnet:?abc https://example.invalid/file"),
            ["https://example.invalid/file", "magnet:?abc"]
        );
        assert!(torrent_source("test.TORRENT"));
        assert!(!torrent_source("https://example.invalid/test.torrent"));
        let items = vec![
            json!({"name":"Part 10","status":"paused","kind":"http"}),
            json!({"name":"Part 2","status":"seeding","kind":"torrent"}),
            json!({"name":"Part 1","status":"done","kind":"http"}),
        ];
        let sorted = sorted_downloads(&items, "part", "done", "name");
        assert_eq!(string(sorted[0], "name"), "Part 1");
        assert_eq!(string(sorted[1], "name"), "Part 2");
        assert_eq!(natural_compare("Part 9", "Part 10"), Ordering::Less);
    }

    #[test]
    fn torrent_file_groups_filter_and_keep_existing_priorities() {
        let files: Vec<_> = (0..12_000)
            .map(|i| {
                json!({
                    "index":i, "path":format!("Torrent/group-{}/file-{i}.mkv",i/1000),
                    "size":1024,"priority":if i == 0 { 3 } else { 0 },
                })
            })
            .collect();
        let mut tree = TorrentFileTree::new(&files);
        tree.refresh_rows("");
        assert_eq!(tree.rows.len(), 13);
        let group = tree.rows[1].0;
        assert_eq!(tree.nodes[group].members.len(), 1000);
        tree.expanded.insert(group);
        tree.dirty = true;
        tree.refresh_rows("");
        assert_eq!(tree.rows.len(), 1013);
        tree.refresh_rows("file-11999.mkv");
        assert_eq!(tree.rows.len(), 1);
        assert_eq!(tree.nodes[tree.rows[0].0].file, Some(11999));

        let mut draft = TorrentDialog::new(&json!({"id":"large-torrent"}), true);
        draft.priorities = files
            .iter()
            .map(|file| number(file, "priority") as u8)
            .collect();
        let mut actions = Vec::new();
        set_torrent_file_priorities(
            &mut draft,
            &files,
            &tree.nodes[group].members,
            1,
            true,
            &mut actions,
        );
        assert_eq!(draft.priorities[0], 3);
        assert_eq!(draft.priorities[999], 1);
        assert_eq!(draft.priorities[1000], 0);
        assert!(actions.is_empty());
    }

    #[test]
    fn variable_download_rows_keep_scroll_offsets_stable() {
        let edges = row_edges([106.0, 126.0, 143.0].into_iter());
        assert_eq!(edges, [0.0, 106.0, 232.0, 375.0]);
        assert_eq!(
            edges
                .partition_point(|edge| *edge <= 170.0)
                .saturating_sub(1),
            1
        );
        assert_eq!(edges.partition_point(|edge| *edge < 232.0), 2);
    }

    #[test]
    fn explorer_reveal_is_only_requested_for_finished_live_downloads() {
        let live = json!({"live":true});
        assert_eq!(
            download_location_command(&live, &json!({"status":"done","dir":r"C:\Downloads"})),
            "reveal_download"
        );
        assert_eq!(
            download_location_command(
                &live,
                &json!({"status":"seeding","dir":r"\\?\C:\Downloads"})
            ),
            "reveal_download"
        );
        assert_eq!(
            download_location_command(&live, &json!({"status":"running","dir":r"C:\Downloads"})),
            "download_path"
        );
        assert_eq!(
            download_location_command(&json!({}), &json!({"status":"done","dir":r"C:\Downloads"})),
            "download_path"
        );
        assert_eq!(
            download_location_command(&live, &json!({"status":"done","dir":r"\\server\media"})),
            "download_path"
        );
    }
}
