use crate::model::DesktopTheme;
use eframe::egui::viewport::ResizeDirection;
use eframe::egui::{
    self, pos2, vec2, Area, Color32, CursorIcon, Id, Order, PointerButton, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, ViewportCommand, WidgetInfo, WidgetType,
};

const HEIGHT: f32 = 36.0;
const BUTTON_WIDTH: f32 = 44.0;
const RESIZE_EDGE: f32 = 5.0;
const RESIZE_CORNER: f32 = 12.0;
const BRAND_BOTTOM: f32 = 44.0;
const BRAND_RIGHT: f32 = 64.0;
const ID: &str = "twin-tunnel-window-caption";

const CLOSE_HOVER: Color32 = Color32::from_rgb(196, 43, 28);
const MUTED: Color32 = Color32::from_gray(161);

#[derive(Clone, Copy)]
enum Button {
    Minimize,
    Maximize,
    Close,
}

impl Button {
    const ALL: [Self; 3] = [Self::Minimize, Self::Maximize, Self::Close];

    fn id(self) -> &'static str {
        match self {
            Self::Minimize => "minimize",
            Self::Maximize => "maximize",
            Self::Close => "close",
        }
    }

    fn label(self, maximized: bool) -> &'static str {
        match self {
            Self::Minimize => "Minimize",
            Self::Maximize if maximized => "Restore down",
            Self::Maximize => "Maximize",
            Self::Close => "Close",
        }
    }

    fn tooltip(self, maximized: bool) -> &'static str {
        match self {
            Self::Close => "Close to the tray. The tunnels and downloads keep running. Quit from the tray icon.",
            _ => self.label(maximized),
        }
    }

    fn command(self, maximized: bool) -> ViewportCommand {
        match self {
            Self::Minimize => ViewportCommand::Minimized(true),
            Self::Maximize => ViewportCommand::Maximized(!maximized),
            Self::Close => ViewportCommand::Close,
        }
    }

    fn paint(self, painter: &egui::Painter, center: Pos2, ink: Color32, maximized: bool) {
        let stroke = Stroke::new(1.35_f32, ink);
        let line = |a: [f32; 2], b: [f32; 2]| {
            painter.line_segment(
                [center + vec2(a[0], a[1]), center + vec2(b[0], b[1])],
                stroke,
            );
        };
        match self {
            Self::Minimize => line([-4.7, 0.0], [4.7, 0.0]),
            Self::Maximize if maximized => {
                painter.add(Shape::line(
                    [
                        [-2.0, -3.0],
                        [-2.0, -4.5],
                        [-1.4, -5.1],
                        [4.5, -5.1],
                        [5.1, -4.5],
                        [5.1, 1.2],
                        [4.5, 1.9],
                        [3.0, 1.9],
                    ]
                    .map(|[x, y]| center + vec2(x, y))
                    .to_vec(),
                    stroke,
                ));
                painter.rect_stroke(
                    Rect::from_min_max(center + vec2(-5.0, -1.8), center + vec2(1.9, 5.1)),
                    1.1,
                    stroke,
                    StrokeKind::Middle,
                );
            }
            Self::Maximize => {
                painter.rect_stroke(
                    Rect::from_center_size(center, vec2(9.4, 9.4)),
                    1.1,
                    stroke,
                    StrokeKind::Middle,
                );
            }
            Self::Close => {
                line([-4.0, -4.0], [4.0, 4.0]);
                line([-4.0, 4.0], [4.0, -4.0]);
            }
        }
    }
}

fn top_bar(window: Rect) -> Rect {
    Rect::from_min_size(window.min, vec2(window.width(), HEIGHT))
}

fn button_rect(bar: Rect, index: usize) -> Rect {
    let right = bar.right() - (Button::ALL.len() - index - 1) as f32 * BUTTON_WIDTH;
    Rect::from_min_max(
        pos2(right - BUTTON_WIDTH, bar.top()),
        pos2(right, bar.bottom()),
    )
}

fn caption_interior(window: Rect, resizable: bool) -> Rect {
    window.shrink(if resizable { RESIZE_EDGE } else { 0.0 })
}

fn resize_direction(window: Rect, pointer: Pos2) -> Option<ResizeDirection> {
    use ResizeDirection::*;
    if !window.contains(pointer) {
        return None;
    }
    let north = pointer.y < window.top() + RESIZE_EDGE;
    let south = pointer.y > window.bottom() - RESIZE_EDGE;
    let west = pointer.x < window.left() + RESIZE_EDGE;
    let east = pointer.x > window.right() - RESIZE_EDGE;
    let near_north = pointer.y < window.top() + RESIZE_CORNER;
    let near_south = pointer.y > window.bottom() - RESIZE_CORNER;
    let near_west = pointer.x < window.left() + RESIZE_CORNER;
    let near_east = pointer.x > window.right() - RESIZE_CORNER;

    match () {
        _ if north && near_west || west && near_north => Some(NorthWest),
        _ if north && near_east || east && near_north => Some(NorthEast),
        _ if south && near_west || west && near_south => Some(SouthWest),
        _ if south && near_east || east && near_south => Some(SouthEast),
        _ if north => Some(North),
        _ if south => Some(South),
        _ if west => Some(West),
        _ if east => Some(East),
        _ => None,
    }
}

fn resize_cursor(direction: ResizeDirection) -> CursorIcon {
    use ResizeDirection::*;
    match direction {
        North | South => CursorIcon::ResizeVertical,
        West | East => CursorIcon::ResizeHorizontal,
        NorthWest | SouthEast => CursorIcon::ResizeNwSe,
        NorthEast | SouthWest => CursorIcon::ResizeNeSw,
    }
}

fn area(
    ctx: &egui::Context,
    name: &'static str,
    rect: Rect,
    interactive: bool,
    f: impl FnOnce(&mut egui::Ui),
) {
    Area::new(Id::new(ID).with(name))
        .order(Order::Middle)
        .movable(false)
        .interactable(interactive)
        .sense(Sense::hover())
        .constrain(false)
        .fade_in(false)
        .fixed_pos(rect.min)
        .default_size(rect.size())
        .show(ctx, |ui| {
            ui.set_min_size(rect.size());
            f(ui);
        });
}

fn drag_area(ui: &mut egui::Ui, rect: Rect, maximized: bool, name: &'static str) {
    let sense = Sense::click_and_drag() - Sense::focusable_noninteractive();
    let grip = ui.interact(rect, Id::new(ID).with(name), sense);
    let primary = PointerButton::Primary;
    if grip.double_clicked_by(primary) {
        ui.ctx()
            .send_viewport_cmd(Button::Maximize.command(maximized));
    } else if grip.drag_started_by(primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

fn resize_areas(ctx: &egui::Context, window: Rect) {
    let interior = caption_interior(window, true);
    let strips = [
        (
            "north",
            Rect::from_min_max(window.min, pos2(window.right(), interior.top())),
        ),
        (
            "south",
            Rect::from_min_max(pos2(window.left(), interior.bottom()), window.max),
        ),
        (
            "west",
            Rect::from_min_max(
                pos2(window.left(), interior.top()),
                pos2(interior.left(), interior.bottom()),
            ),
        ),
        (
            "east",
            Rect::from_min_max(
                pos2(interior.right(), interior.top()),
                pos2(window.right(), interior.bottom()),
            ),
        ),
    ];
    for (name, rect) in strips {
        area(ctx, name, rect, true, |ui| {
            let sense = Sense::drag() - Sense::focusable_noninteractive();
            let response = ui.interact(rect, Id::new(ID).with(("resize", name)), sense);
            if response.drag_started_by(PointerButton::Primary) {
                if let Some(direction) = ctx
                    .input(|i| i.pointer.press_origin())
                    .and_then(|p| resize_direction(window, p))
                {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
                }
            } else if response.hovered() {
                if let Some(direction) = ctx
                    .input(|i| i.pointer.hover_pos())
                    .and_then(|p| resize_direction(window, p))
                {
                    ctx.set_cursor_icon(resize_cursor(direction));
                }
            }
        });
    }
}

pub(crate) fn show(ctx: &egui::Context, appearance: DesktopTheme) {
    if !cfg!(windows) {
        return;
    }
    let window = ctx.content_rect();
    let (brand_right, brand_bottom) = if appearance == DesktopTheme::Classic {
        (188.0, 52.0)
    } else {
        (BRAND_RIGHT, BRAND_BOTTOM)
    };
    let (maximized, fullscreen) = ctx.input(|i| {
        (
            i.viewport().maximized == Some(true),
            i.viewport().fullscreen == Some(true),
        )
    });
    if fullscreen
        || window.width() < BUTTON_WIDTH * Button::ALL.len() as f32
        || window.height() < brand_bottom
    {
        return;
    }
    let blocked = ctx.memory(|memory| memory.top_modal_layer().is_some());
    let resizable = !maximized;
    let bar = top_bar(window);
    let interior = caption_interior(window, resizable);
    area(ctx, "controls", bar, !blocked, |ui| {
        if !blocked {
            let drag = Rect::from_min_max(bar.min, pos2(button_rect(bar, 0).left(), bar.bottom()))
                .intersect(interior);
            drag_area(ui, drag, maximized, "window-grip");
        }
        for (index, button) in Button::ALL.into_iter().enumerate() {
            let rect = button_rect(bar, index);
            let response = (!blocked).then(|| {
                let response = ui.interact(
                    rect.intersect(interior),
                    Id::new(ID).with(button.id()),
                    Sense::click(),
                );
                response.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, true, button.label(maximized))
                });
                if response.clicked() {
                    ctx.send_viewport_cmd(button.command(maximized));
                }
                response.on_hover_text(button.tooltip(maximized))
            });
            let hovered = response
                .as_ref()
                .is_some_and(|r| r.hovered() || r.is_pointer_button_down_on());
            if hovered {
                let ink = if matches!(button, Button::Close) {
                    CLOSE_HOVER
                } else {
                    Color32::from_white_alpha(18)
                };
                ui.painter().rect_filled(rect, 0.0, ink);
            }
            if response.as_ref().is_some_and(|r| r.has_focus()) {
                ui.painter().rect_stroke(
                    rect.shrink(2.0),
                    2.0,
                    Stroke::new(1.0_f32, MUTED),
                    StrokeKind::Inside,
                );
            }
            button.paint(
                ui.painter(),
                rect.center(),
                if hovered { Color32::WHITE } else { MUTED },
                maximized,
            );
        }
    });
    if !blocked {
        // The bottom of the rail's brand remains part of the window's drag region.
        let brand = Rect::from_min_max(
            pos2(window.left() + 12.0, bar.bottom()),
            pos2(window.left() + brand_right, window.top() + brand_bottom),
        );
        area(ctx, "brand", brand, true, |ui| {
            drag_area(ui, brand, maximized, "brand-grip")
        });
        if resizable {
            resize_areas(ctx, window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ResizeDirection::*;

    fn window() -> Rect {
        Rect::from_min_size(pos2(15.0, 20.0), vec2(980.0, 640.0))
    }

    #[test]
    fn attaches_the_expected_window_actions_and_labels() {
        assert_eq!(
            Button::Minimize.command(false),
            ViewportCommand::Minimized(true)
        );
        assert_eq!(
            Button::Maximize.command(false),
            ViewportCommand::Maximized(true)
        );
        assert_eq!(
            Button::Maximize.command(true),
            ViewportCommand::Maximized(false)
        );
        assert_eq!(Button::Maximize.label(true), "Restore down");
        assert_eq!(Button::Close.command(false), ViewportCommand::Close);
    }

    #[test]
    fn uses_all_eight_resize_directions_without_taking_caption_button_interiors() {
        let window = window();
        for (x, y, expected) in [
            (0.5, 0.5, NorthWest),
            (200.0, 0.5, North),
            (979.5, 0.5, NorthEast),
            (0.5, 125.0, West),
            (979.5, 125.0, East),
            (0.5, 639.5, SouthWest),
            (200.0, 639.5, South),
            (979.5, 639.5, SouthEast),
            (2.0, 10.0, NorthWest),
            (970.0, 2.0, NorthEast),
        ] {
            assert_eq!(
                resize_direction(window, window.min + vec2(x, y)),
                Some(expected)
            );
        }
        assert_eq!(resize_direction(window, window.center()), None);
        assert_eq!(resize_direction(window, window.min - vec2(1.0, 1.0)), None);
        let bar = top_bar(window);
        for index in 0..3 {
            let rect = button_rect(bar, index).intersect(caption_interior(window, true));
            assert_eq!(resize_direction(window, rect.center()), None);
        }
    }

    #[cfg(windows)]
    #[test]
    fn pointer_clicks_produce_viewport_commands_without_an_os_window() {
        use egui::{Event, Modifiers, RawInput, ViewportId};
        let window = window();
        let pointer = button_rect(top_bar(window), 2).center();
        let ctx = egui::Context::default();
        let frame = |events| {
            ctx.run(
                RawInput {
                    screen_rect: Some(window),
                    events,
                    ..Default::default()
                },
                |ctx| show(ctx, DesktopTheme::Midnight),
            )
        };
        frame(vec![]);
        frame(vec![Event::PointerMoved(pointer)]);
        frame(vec![Event::PointerButton {
            pos: pointer,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        let output = frame(vec![Event::PointerButton {
            pos: pointer,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
        assert!(output.viewport_output[&ViewportId::ROOT]
            .commands
            .contains(&ViewportCommand::Close));

        let corner = window.min + vec2(2.0, 2.0);
        frame(vec![Event::PointerMoved(corner)]);
        let output = frame(vec![Event::PointerButton {
            pos: corner,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        assert!(output.viewport_output[&ViewportId::ROOT]
            .commands
            .contains(&ViewportCommand::BeginResize(NorthWest)));
    }
}
