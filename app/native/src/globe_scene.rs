use super::{
    activities, countries, paint_marker, paint_route_marker, rate, route_focus, route_groups,
    Activity, Direction, Motion, Rotation, RouteGroup, View,
};
use crate::ui::Page;
use eframe::egui::{self, pos2, vec2, Color32, Id, Mesh, Painter, Pos2, Rect, Sense, Ui, Vec2};
use serde_json::Value;
use std::{
    f32::consts::TAU,
    sync::{Arc, OnceLock},
};

const LAND: &[u8] = include_bytes!("../assets/atlas/land.bin");
const TRANSITION_SECONDS: f64 = 0.435;
const PIN_HIT_RADIUS: f32 = 15.0;
const PIN_REFRESH_SECONDS: f64 = 0.25;
const DOT_ORIENTATIONS: [Vec2; 8] = [
    vec2(1.0, 0.0),
    vec2(
        std::f32::consts::FRAC_1_SQRT_2,
        std::f32::consts::FRAC_1_SQRT_2,
    ),
    vec2(0.0, 1.0),
    vec2(
        -std::f32::consts::FRAC_1_SQRT_2,
        std::f32::consts::FRAC_1_SQRT_2,
    ),
    vec2(-1.0, 0.0),
    vec2(
        -std::f32::consts::FRAC_1_SQRT_2,
        -std::f32::consts::FRAC_1_SQRT_2,
    ),
    vec2(0.0, -1.0),
    vec2(
        std::f32::consts::FRAC_1_SQRT_2,
        -std::f32::consts::FRAC_1_SQRT_2,
    ),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    Page(Page),
    Torrent,
    TorrentQuiet,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Emphasis {
    axis: Vec2,
    offset: f32,
}

impl Emphasis {
    fn new(axis: Vec2, start: f32, end: f32) -> Self {
        let slope = 1.0 / (end - start);
        Self {
            axis: axis * slope,
            offset: -start * slope,
        }
    }

    fn at(self, panel: Rect, position: Pos2) -> f32 {
        let relative = position - panel.min;
        let point = vec2(relative.x / panel.width(), relative.y / panel.height());
        ease((self.axis.dot(point) + self.offset).clamp(0.0, 1.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    center: Pos2,
    radius: f32,
    opacity: f32,
    emphasis: Emphasis,
    routes: f32,
    peers: f32,
}

impl Pose {
    fn for_placement(placement: Placement, panel: Rect) -> Self {
        let width = panel.width();
        let height = panel.height();
        let left = panel.left();
        let top = panel.top();
        let right = panel.right();
        let bottom = panel.bottom();
        let horizontal = |start, end| Emphasis::new(Vec2::X, start, end);
        let vertical = |start, end| Emphasis::new(Vec2::Y, start, end);
        let (center, radius, opacity, emphasis, routes, peers) = match placement {
            Placement::Page(Page::Overview) => {
                let radius = (height * 0.55).min(width * 0.43);
                let center = pos2(right - radius * 0.24, bottom + radius - height * 0.37);
                (center, radius, 0.96, horizontal(0.57, 0.84), 1.0, 0.0)
            }
            Placement::Page(Page::Networks) => {
                let radius = (width * 0.40).min(height * 0.98);
                let center = pos2(right - radius * 0.12, top + height * 0.72);
                (center, radius, 0.88, horizontal(0.55, 0.86), 0.84, 0.0)
            }
            // @personal-begin
            Placement::Page(Page::Search) => {
                let (center, radius) = horizon(panel, 0.50, 0.49, 0.41);
                (center, radius, 0.88, vertical(0.56, 0.86), 0.82, 0.0)
            }
            // @personal-end
            Placement::Page(Page::Downloads) => {
                let (center, radius) = horizon(panel, 0.59, 0.52, 0.27);
                (center, radius, 0.82, vertical(0.71, 0.94), 0.78, 0.0)
            }
            Placement::Page(Page::WholePc) => {
                let radius = (width * 0.27).min(height * 0.65);
                let center = pos2(left + radius * 0.12, bottom + radius * 0.08);
                (center, radius, 0.86, horizontal(0.36, 0.13), 0.82, 0.0)
            }
            Placement::Page(Page::OtherApps) => {
                let radius = (width * 0.28).min(height * 0.73);
                let center = pos2(left + radius * 0.12, top + height * 0.62);
                (center, radius, 0.86, horizontal(0.36, 0.12), 0.82, 0.0)
            }
            Placement::Page(Page::Settings) => {
                let radius = (width * 0.42).min(height * 0.56);
                let center = pos2(right - radius * 0.24, bottom + radius - height * 0.32);
                (center, radius, 0.48, horizontal(0.62, 0.88), 0.0, 0.0)
            }
            Placement::Torrent | Placement::TorrentQuiet => {
                let radius = (width * 0.23).min(height * 0.31);
                let center = pos2(left + radius * 0.40, bottom - radius * 0.255);
                let (opacity, peers) = if placement == Placement::Torrent {
                    (0.92, 1.0)
                } else {
                    (0.56, 0.0)
                };
                (center, radius, opacity, horizontal(0.33, 0.10), 0.0, peers)
            }
            Placement::Hidden => {
                return Self::for_placement(Placement::Page(Page::Overview), panel).hidden();
            }
        };
        let narrow = 0.55 + 0.45 * ease(((width - 570.0) / 420.0).clamp(0.0, 1.0));
        let recovery = ease(((width - 1_000.0) / 320.0).clamp(0.0, 1.0));
        let (compact_land, compact_routes) = match placement {
            Placement::Page(Page::WholePc) => (0.50, 0.40),
            Placement::Page(Page::OtherApps) => (0.43, 0.32),
            Placement::Page(Page::Settings) => (0.50, 1.0),
            _ => (1.0, 1.0),
        };
        let restore = |compact: f32| compact + (1.0 - compact) * recovery;
        Self {
            center,
            radius,
            opacity: opacity * narrow * restore(compact_land),
            emphasis,
            routes: routes * narrow * restore(compact_routes),
            peers,
        }
    }

    fn hidden(self) -> Self {
        Self {
            opacity: 0.0,
            routes: 0.0,
            peers: 0.0,
            ..self
        }
    }

    fn interpolate(self, to: Self, amount: f32) -> Self {
        let mix = |from, to| from + (to - from) * amount;
        Self {
            center: self.center + (to.center - self.center) * amount,
            radius: mix(self.radius, to.radius),
            opacity: mix(self.opacity, to.opacity),
            emphasis: Emphasis {
                axis: self.emphasis.axis + (to.emphasis.axis - self.emphasis.axis) * amount,
                offset: mix(self.emphasis.offset, to.emphasis.offset),
            },
            routes: mix(self.routes, to.routes),
            peers: mix(self.peers, to.peers),
        }
    }

    fn ink(self, panel: Rect, position: Pos2) -> f32 {
        self.opacity * (0.32 + self.emphasis.at(panel, position) * 0.68)
    }
}

// Use the desired height above the bottom and half the visible chord to size the arc.
fn horizon(
    panel: Rect,
    center_share: f32,
    half_width_share: f32,
    height_share: f32,
) -> (Pos2, f32) {
    let rise = panel.height() * height_share;
    let half_width = (panel.width() * half_width_share).max(rise);
    let radius = (half_width.powi(2) + rise.powi(2)) / (2.0 * rise);
    let center = pos2(
        panel.left() + panel.width() * center_share,
        panel.bottom() + radius - rise,
    );
    (center, radius)
}

fn ease(amount: f32) -> f32 {
    amount * amount * (3.0 - 2.0 * amount)
}

#[derive(Clone)]
struct PeerPins {
    torrent_id: Arc<str>,
    available: bool,
    updated: f64,
    activity: Arc<[Activity]>,
}

#[derive(Clone)]
struct Scene {
    from: Pose,
    to: Pose,
    placement: Placement,
    started: f64,
    rotation: Rotation,
    peers: Option<PeerPins>,
}

impl Scene {
    fn new(
        placement: Placement,
        panel: Rect,
        now: f64,
        motion: &Motion,
        focus: (f32, f32),
    ) -> Self {
        let pose = Pose::for_placement(placement, panel);
        Self {
            from: pose,
            to: pose,
            placement,
            started: now - TRANSITION_SECONDS,
            rotation: Rotation::new(focus.0, focus.1, now, !motion.rotate),
            peers: None,
        }
    }

    fn pose(&self, now: f64) -> Pose {
        let progress = ((now - self.started) / TRANSITION_SECONDS) as f32;
        if progress >= 1.0 {
            self.to
        } else {
            self.from.interpolate(self.to, ease(progress.max(0.0)))
        }
    }

    fn advance(&mut self, placement: Placement, panel: Rect, now: f64, motion: &Motion) -> Pose {
        let target = if placement == Placement::Hidden {
            self.to.hidden()
        } else {
            Pose::for_placement(placement, panel)
        };
        if self.placement != placement {
            self.from = self.pose(now);
            self.started = now;
            self.placement = placement;
        }
        self.to = target;
        if !motion.rotate {
            self.started = now - TRANSITION_SECONDS;
            self.from = target;
        }
        self.rotation.advance(now, !motion.rotate);
        self.pose(now)
    }

    fn update_peers(&mut self, torrent: Option<(&Value, &Value)>, now: f64, opacity: f32) {
        if let Some((item, detail)) = torrent {
            let id = item["id"].as_str().unwrap_or_default();
            let available = detail["peers"].is_array();
            if self.peers.as_ref().is_none_or(|pins| {
                pins.torrent_id.as_ref() != id
                    || pins.available != available
                    || now - pins.updated >= PIN_REFRESH_SECONDS
            }) {
                self.peers = Some(PeerPins {
                    torrent_id: Arc::from(id),
                    available,
                    updated: now,
                    activity: activities(detail).0.into(),
                });
            }
        } else if opacity <= 0.01 {
            self.peers = None;
        }
    }
}

struct LandDots {
    base: Vec<Direction>,
    detail: Vec<Direction>,
}

fn land() -> &'static LandDots {
    static DOTS: OnceLock<LandDots> = OnceLock::new();
    DOTS.get_or_init(|| {
        let (header, bytes) = LAND.split_first_chunk::<4>().expect("land point count");
        let base_len = u32::from_le_bytes(*header) as usize;
        let (base, detail) = bytes.split_at(base_len * 6);
        LandDots {
            base: decode_dots(base),
            detail: decode_dots(detail),
        }
    })
}

fn decode_dots(bytes: &[u8]) -> Vec<Direction> {
    let coordinate = |bytes| f32::from(i16::from_le_bytes(bytes)) / 32767.0;
    bytes
        .as_chunks::<6>()
        .0
        .iter()
        .map(|&[a, b, c, d, e, f]| Direction {
            x: coordinate([a, b]),
            y: coordinate([c, d]),
            z: coordinate([e, f]),
        })
        .collect()
}

fn detail_opacity(radius: f32) -> f32 {
    ease(((radius - 280.0) / 210.0).clamp(0.0, 1.0))
}

fn paint_earth(painter: &Painter, panel: Rect, pose: Pose, view: &View) {
    let mut mesh = Mesh::default();
    let dot_scale = (view.radius / 235.0).clamp(0.85, 1.52);
    let clip = painter.clip_rect().expand(2.5);
    let detail_opacity = detail_opacity(view.radius);
    for (points, detail) in [(&land().base, 1.0), (&land().detail, detail_opacity)] {
        if detail <= 0.001 {
            continue;
        }
        for (position, depth) in points.iter().filter_map(|&point| view.project(point)) {
            if !clip.contains(position) {
                continue;
            }
            let radius = (0.62 + depth * 0.73) * dot_scale;
            let alpha = pose.ink(panel, position) * (0.33 + 0.45 * depth.sqrt()) * detail;
            let start = mesh.vertices.len() as u32;
            mesh.colored_vertex(position, Color32::from_white_alpha((alpha * 255.0) as u8));
            for (index, direction) in DOT_ORIENTATIONS.into_iter().enumerate() {
                mesh.colored_vertex(position + direction * radius, Color32::TRANSPARENT);
                mesh.add_triangle(
                    start,
                    start + 1 + index as u32,
                    start + 1 + (index as u32 + 1) % 8,
                );
            }
        }
    }
    // A translucent rim defines the sphere even where the atlas has no land dots.
    let rim_start = mesh.vertices.len() as u32;
    const SEGMENTS: u32 = 128;
    for index in 0..SEGMENTS {
        let dir = Vec2::angled(index as f32 * TAU / SEGMENTS as f32);
        let rim = view.center + dir * view.radius;
        let opacity = pose.ink(panel, rim) * (0.12 - 0.10 * dir.y);
        mesh.colored_vertex(
            rim - dir * (view.radius * 0.025).min(16.0),
            Color32::TRANSPARENT,
        );
        mesh.colored_vertex(
            rim - dir * 0.6,
            Color32::from_white_alpha((255.0 * opacity) as u8),
        );
        mesh.colored_vertex(rim + dir * 0.6, Color32::TRANSPARENT);
        let current = rim_start + index * 3;
        let next = rim_start + (index + 1) % SEGMENTS * 3;
        for ring in 0..2 {
            mesh.add_triangle(current + ring, next + ring, current + ring + 1);
            mesh.add_triangle(current + ring + 1, next + ring, next + ring + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn nearest_pin<T: Copy>(
    nearest: &mut Option<(T, Pos2, f32)>,
    pin: T,
    position: Pos2,
    pointer: Option<Pos2>,
) {
    if let Some(pointer) = pointer {
        let distance = pointer.distance_sq(position);
        if distance < PIN_HIT_RADIUS.powi(2) && nearest.is_none_or(|(_, _, best)| distance < best) {
            *nearest = Some((pin, position, distance));
        }
    }
}

fn pin_rect(position: Pos2, clip: Rect) -> Rect {
    Rect::from_center_size(position, Vec2::splat(PIN_HIT_RADIUS * 2.0)).intersect(clip)
}

fn paint_routes(
    ui: &mut Ui,
    painter: &Painter,
    view: &View,
    groups: &[RouteGroup<'_>],
    pointer: Option<Pos2>,
    opacity: f32,
) {
    let clip = painter.clip_rect();
    let mut nearest = None;
    for group in groups {
        let Some((position, depth)) = view.project(group.country.position) else {
            continue;
        };
        if clip.contains(position) {
            paint_route_marker(painter, position, depth, &group.links, opacity);
            nearest_pin(&mut nearest, group, position, pointer);
        }
    }
    if let Some((group, position, _)) = nearest {
        let names = group
            .links
            .iter()
            .map(|link| link["name"].as_str().unwrap_or("Network"))
            .collect::<Vec<_>>()
            .join("\n");
        ui.interact(
            pin_rect(position, clip),
            ui.id().with(("route-globe-pin", group.country.code)),
            Sense::hover(),
        )
        .on_hover_text_at_pointer(format!(
            "{}\n{names}\nApproximate country from the route check.",
            group.country.name
        ));
    }
}

fn paint_peers(
    ui: &mut Ui,
    painter: &Painter,
    view: &View,
    pins: &PeerPins,
    pointer: Option<Pos2>,
    opacity: f32,
    pulse: bool,
) {
    let clip = painter.clip_rect();
    let mut nearest = None;
    let phase = (ui.input(|input| input.time).rem_euclid(1.6) / 1.6) as f32;
    for (country, &summary) in countries().iter().zip(pins.activity.iter()) {
        if summary.peers == 0 {
            continue;
        }
        let Some((position, depth)) = view.project(country.position) else {
            continue;
        };
        if clip.contains(position) {
            paint_marker(painter, position, summary, depth, phase, pulse, opacity);
            nearest_pin(&mut nearest, (country, summary), position, pointer);
        }
    }
    if let Some(((country, summary), position, _)) = nearest {
        let peers = if summary.peers == 1 { "peer" } else { "peers" };
        ui.interact(
            pin_rect(position, clip),
            ui.id()
                .with(("peer-globe-pin", pins.torrent_id.as_ref(), country.code)),
            Sense::hover(),
        )
        .on_hover_text_at_pointer(format!(
            "{} · {} {}\nDownload {}\nUpload {}\nApproximate country from an offline IP lookup.",
            country.name,
            summary.peers,
            peers,
            rate(summary.down),
            rate(summary.up)
        ));
    }
}

pub(crate) fn scene(
    ui: &mut Ui,
    page: Page,
    state: &Value,
    torrent: Option<(&Value, &Value)>,
    hidden: bool,
) {
    let panel = ui
        .max_rect()
        .intersect(ui.clip_rect())
        .intersect(ui.ctx().content_rect());
    if !ui.is_visible() || !panel.is_positive() {
        return;
    }
    let placement = if hidden {
        Placement::Hidden
    } else if let Some((_, detail)) = torrent {
        if detail.is_null() {
            Placement::TorrentQuiet
        } else {
            Placement::Torrent
        }
    } else {
        Placement::Page(page)
    };
    let id = Id::new(("desktop-globe", ui.ctx().viewport_id()));
    let now = ui.input(|input| input.time);
    let motion = Motion::from_state(state);
    let links = state["links"].as_array().map_or(&[][..], Vec::as_slice);
    let locations = &state["routeLocations"];
    let mut scene = ui
        .ctx()
        .data(|data| data.get_temp::<Scene>(id))
        .unwrap_or_else(|| {
            let focus = route_focus(&route_groups(links, locations));
            Scene::new(placement, panel, now, &motion, focus)
        });
    let pose = scene.advance(placement, panel, now, &motion);
    scene.update_peers(
        torrent.filter(|_| placement == Placement::Torrent),
        now,
        pose.peers,
    );
    if pose.opacity > 0.001 {
        let view = View::new(pose.center, pose.radius, scene.rotation);
        let painter = ui.painter().with_clip_rect(panel);
        paint_earth(&painter, panel, pose, &view);
        let pointer = ui.input(|input| {
            input
                .pointer
                .hover_pos()
                .filter(|pos| panel.contains(*pos) && !input.pointer.any_down())
        });
        if pose.routes > 0.01 {
            let groups = route_groups(links, locations);
            let hover = pointer.filter(|_| placement == Placement::Page(Page::Overview));
            paint_routes(ui, &painter, &view, &groups, hover, pose.routes);
        }
        if pose.peers > 0.01 {
            if let Some(peers) = &scene.peers {
                let hover = pointer.filter(|_| placement == Placement::Torrent);
                paint_peers(
                    ui,
                    &painter,
                    &view,
                    peers,
                    hover,
                    pose.peers,
                    !motion.reduced,
                );
            }
        }
    }
    let transitioning = motion.rotate && now - scene.started < TRANSITION_SECONDS;
    if transitioning || (pose.opacity > 0.001 && motion.rotate) {
        ui.ctx().request_repaint();
    }
    ui.ctx().data_mut(|data| data.insert_temp(id, scene));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // @personal-begin
    const PAGES: [Page; 7] = [
    // @personal-end
    // @public: const PAGES: [Page; 6] = [
        Page::Overview,
        Page::Networks,
        // @personal-begin
        Page::Search,
        // @personal-end
        Page::Downloads,
        Page::WholePc,
        Page::OtherApps,
        Page::Settings,
    ];

    fn panel() -> Rect {
        Rect::from_min_size(pos2(72.0, 0.0), vec2(1168.0, 820.0))
    }

    #[test]
    fn every_page_pair_animates_with_the_globe_override_and_keeps_its_rotation() {
        let panel = panel();
        let motion =
            Motion::from_state(&json!({"reducedMotion": true, "alwaysRotateGlobes": true}));
        assert!(motion.reduced);
        for from in PAGES {
            for to in PAGES.into_iter().filter(|to| *to != from) {
                let from = Placement::Page(from);
                let to = Placement::Page(to);
                let mut scene = Scene::new(from, panel, 0.0, &motion, (34.0, 40.0));
                let initial = scene.pose(0.0);
                let start_angle = scene.rotation.lon;
                let start = 1.0;
                assert_eq!(scene.advance(to, panel, start, &motion), initial);
                let middle = start + TRANSITION_SECONDS / 2.0;
                let in_flight = scene.advance(to, panel, middle, &motion);
                let target = Pose::for_placement(to, panel);
                assert_ne!(in_flight, initial);
                assert_ne!(in_flight, target);
                assert_eq!(scene.advance(to, panel, 2.0, &motion), target);
                let expected = start_angle + 2.0 * super::super::ROTATION_SPEED;
                assert!((scene.rotation.lon - expected).abs() < 1e-10);
            }
        }
    }

    #[test]
    fn interrupted_globe_transitions_restart_at_the_visible_pose_and_can_reverse() {
        let panel = panel();
        let motion = Motion::from_state(&json!({"reducedMotion": false}));
        let overview = Placement::Page(Page::Overview);
        // @personal-begin
        let search = Placement::Page(Page::Search);
        // @personal-end
        // @public: let downloads = Placement::Page(Page::Downloads);
        let settings = Placement::Page(Page::Settings);
        let mut scene = Scene::new(overview, panel, 0.0, &motion, (34.0, 40.0));
        // @personal-begin
        scene.advance(search, panel, 0.10, &motion);
        // @personal-end
        // @public: scene.advance(downloads, panel, 0.10, &motion);
        // @personal-begin
        let first = scene.advance(search, panel, 0.29, &motion);
        // @personal-end
        // @public: let first = scene.advance(downloads, panel, 0.29, &motion);
        assert_eq!(scene.advance(settings, panel, 0.29, &motion), first);
        let second = scene.advance(settings, panel, 0.45, &motion);
        assert_eq!(scene.advance(overview, panel, 0.45, &motion), second);
        let angle = scene.rotation.lon;
        assert_eq!(
            scene.advance(overview, panel, 1.1, &motion),
            Pose::for_placement(overview, panel)
        );
        assert!(scene.rotation.lon > angle);
    }

    #[test]
    fn globe_and_page_switches_still_respect_reduced_motion_by_default() {
        let panel = panel();
        let motion = Motion::from_state(&json!({"reducedMotion": true}));
        let mut scene = Scene::new(
            // @personal-begin
            Placement::Page(Page::Search),
            // @personal-end
            // @public: Placement::Page(Page::Downloads),
            panel,
            0.0,
            &motion,
            (34.0, 40.0),
        );
        let lon = scene.rotation.lon;
        assert_eq!(
            scene.advance(Placement::Torrent, panel, 1.0, &motion),
            Pose::for_placement(Placement::Torrent, panel)
        );
        assert_eq!(scene.rotation.lon, lon);
    }

    #[test]
    fn route_and_peer_pins_crossfade_without_rebuilding_the_globe() {
        let panel = panel();
        let motion = Motion::from_state(&json!({"reducedMotion": false}));
        let overview = Placement::Page(Page::Overview);
        let mut scene = Scene::new(overview, panel, 0.0, &motion, (34.0, 40.0));
        let item = json!({"id": "test torrent"});
        let detail = json!({"peers": [{"client": "Preview peer", "demoCountry": "CH"}]});
        let start = scene.advance(Placement::Torrent, panel, 0.1, &motion);
        scene.update_peers(Some((&item, &detail)), 0.1, start.peers);
        assert_eq!(start.peers, 0.0);
        assert_eq!(
            scene
                .peers
                .as_ref()
                .unwrap()
                .activity
                .iter()
                .map(|pin| pin.peers)
                .sum::<usize>(),
            1
        );
        let entering = scene.advance(Placement::Torrent, panel, 0.39, &motion);
        assert!(entering.routes > 0.0 && entering.peers > 0.0);
        let pose = scene.advance(overview, panel, 0.39, &motion);
        assert_eq!(pose, entering);
        scene.update_peers(None, 0.39, pose.peers);
        assert!(scene.peers.is_some());
        let done = scene.advance(overview, panel, 1.0, &motion);
        scene.update_peers(None, 1.0, done.peers);
        assert_eq!(done.peers, 0.0);
        assert!(scene.peers.is_none());
    }

    #[test]
    fn wide_horizons_reach_the_reference_heights_and_settings_stays_visible() {
        let panel = panel();
        // @personal-begin
        for (page, rise, center) in [(Page::Search, 0.41, 0.50), (Page::Downloads, 0.27, 0.59)] {
        // @personal-end
        // @public: for (page, rise, center) in [(Page::Downloads, 0.27, 0.59)] {
            let pose = Pose::for_placement(Placement::Page(page), panel);
            let visible = panel.bottom() - pose.center.y + pose.radius;
            assert!((visible / panel.height() - rise).abs() < 0.001);
            assert!((pose.center.x - panel.left() - panel.width() * center).abs() < 0.001);
            let half_chord =
                (pose.radius.powi(2) - (pose.center.y - panel.bottom()).powi(2)).sqrt();
            assert!(half_chord * 2.0 >= panel.width() * 0.97);
        }
        let overview = Pose::for_placement(Placement::Page(Page::Overview), panel);
        let settings = Pose::for_placement(Placement::Page(Page::Settings), panel);
        assert!(settings.opacity > 0.0 && settings.opacity < overview.opacity);
    }

    #[test]
    fn dense_atlas_preserves_a_small_base_and_fades_in_the_remaining_land() {
        let dots = land();
        assert!((4_000..5_200).contains(&dots.base.len()));
        assert!((2.8..3.2).contains(&(dots.detail.len() as f32 / dots.base.len() as f32)));
        assert_eq!(detail_opacity(280.0), 0.0);
        assert_eq!(detail_opacity(385.0), 0.5);
        assert_eq!(detail_opacity(490.0), 1.0);
    }

    #[test]
    fn compact_side_globes_are_dimmed_until_content_has_dedicated_space() {
        let compact = Rect::from_min_size(Pos2::ZERO, vec2(990.0, 650.0));
        let wide = Rect::from_min_size(Pos2::ZERO, vec2(1380.0, 650.0));
        for page in [Page::WholePc, Page::OtherApps, Page::Settings] {
            let placement = Placement::Page(page);
            let compact = Pose::for_placement(placement, compact);
            let wide = Pose::for_placement(placement, wide);
            assert!(compact.opacity <= wide.opacity * 0.51);
            assert!(compact.routes <= wide.routes * 0.41);
        }
    }

    #[test]
    fn the_scene_paints_one_clipped_mesh_and_repaints_when_downloads_are_idle() {
        let ctx = egui::Context::default();
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(1240.0, 820.0));
        let state = json!({"reducedMotion": true, "alwaysRotateGlobes": true, "downloads": []});
        let mut panel = Rect::NOTHING;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            },
            |ctx| {
                egui::SidePanel::left("test sidebar")
                    .exact_width(72.0)
                    .frame(egui::Frame::NONE)
                    .show(ctx, |_| {});
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        panel = ui
                            .max_rect()
                            .intersect(ui.clip_rect())
                            .intersect(ctx.content_rect());
                        scene(ui, Page::Downloads, &state, None, false);
                    });
            },
        );
        let ellipses: Vec<_> = output.shapes.iter().filter(|clipped| {
            matches!(&clipped.shape, egui::Shape::Mesh(mesh) if mesh.vertices.len() > 384)
        }).collect();
        assert_eq!(ellipses.len(), 1);
        assert_eq!(ellipses[0].clip_rect, panel);
        assert!(panel.left() >= 72.0);
        assert!(output.viewport_output[&egui::ViewportId::ROOT]
            .repaint_delay
            .is_zero());
    }

    #[test]
    fn overview_route_pins_and_torrent_peer_pins_remain_hoverable() {
        let state = json!({
            "reducedMotion": true,
            "links": [{"id": "test", "name": "Test connection", "usable": true}],
            "routeLocations": {"test": {"country": "CH"}}
        });
        let item = json!({"id": "test torrent"});
        let detail = json!({"peers": [{"client": "Preview peer", "demoCountry": "CH"}]});
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(1240.0, 820.0));
        let country = countries()
            .iter()
            .find(|country| country.code == "CH")
            .unwrap();
        let frames = [
            (Page::Overview, None),
            (Page::Downloads, Some((&item, &detail))),
        ];
        let ctx = egui::Context::default();
        let mut frame_time = 0.0;
        for (page, torrent) in frames {
            let mut pointer = None;
            for frame in 0..4 {
                frame_time += 0.05;
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(viewport),
                        time: Some(frame_time),
                        events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default()
                            .frame(egui::Frame::NONE)
                            .show(ctx, |ui| {
                                scene(ui, page, &state, torrent, false);
                                if frame == 0 {
                                    let id = Id::new(("desktop-globe", ctx.viewport_id()));
                                    let globe =
                                        ctx.data(|data| data.get_temp::<Scene>(id)).unwrap();
                                    let pose = globe.pose(frame_time);
                                    pointer = View::new(pose.center, pose.radius, globe.rotation)
                                        .project(country.position)
                                        .map(|(position, _)| position);
                                    assert!(
                                        pointer.is_some_and(|position| viewport.contains(position))
                                    );
                                }
                                if frame == 3 {
                                    let id = match page {
                                        Page::Overview => ui.id().with(("route-globe-pin", "CH")),
                                        _ => ui.id().with(("peer-globe-pin", "test torrent", "CH")),
                                    };
                                    assert!(ctx.read_response(id).is_some_and(|pin| pin.hovered()));
                                }
                            });
                    },
                );
            }
        }
    }
}
