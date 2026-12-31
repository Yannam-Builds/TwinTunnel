use crate::ui::series_color;
use eframe::egui::{self, Color32, Pos2, Sense, Stroke, Ui, Vec2};
use serde_json::Value;
use std::{
    f32::consts::{PI, TAU},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::OnceLock,
};

const IPV4: &[u8] = include_bytes!("../assets/atlas/ipv4.bin");
const IPV6: &[u8] = include_bytes!("../assets/atlas/ipv6.bin");
const LABELS: &str = include_str!("../assets/atlas/countries.tsv");
const DOWNLOAD: Color32 = Color32::from_rgb(34, 222, 119);
const UPLOAD: Color32 = Color32::from_rgb(70, 147, 255);
const MUTED: Color32 = Color32::from_gray(145);
const ROTATION_SPEED: f64 = std::f64::consts::TAU / 100.0;
#[path = "globe_scene.rs"]
mod scene;

pub(crate) use scene::scene;

struct Motion {
    rotate: bool,
    reduced: bool,
}

impl Motion {
    fn from_state(state: &Value) -> Self {
        let reduced = state["reducedMotion"].as_bool().unwrap_or(true);
        Self {
            rotate: !reduced || state["alwaysRotateGlobes"].as_bool().unwrap_or(false),
            reduced,
        }
    }
}

#[derive(Clone, Copy)]
struct Direction {
    x: f32,
    y: f32,
    z: f32,
}

impl Direction {
    fn from_location(lat: f32, lon: f32) -> Self {
        let (y, distance) = lat.to_radians().sin_cos();
        let (x, z) = lon.to_radians().sin_cos();
        Self {
            x: distance * x,
            y,
            z: distance * z,
        }
    }
}

struct Country {
    code: &'static str,
    name: &'static str,
    lat: f32,
    lon: f32,
    position: Direction,
}

fn countries() -> &'static [Country] {
    static COUNTRIES: OnceLock<Vec<Country>> = OnceLock::new();
    COUNTRIES.get_or_init(|| {
        LABELS
            .lines()
            .map(|line| {
                let mut fields = line.splitn(4, '\t');
                let code = fields.next().expect("country code");
                let lat = fields.next().expect("latitude").parse().expect("latitude");
                let lon = fields
                    .next()
                    .expect("longitude")
                    .parse()
                    .expect("longitude");
                let name = fields.next().expect("country name");
                Country {
                    code,
                    name,
                    lat,
                    lon,
                    position: Direction::from_location(lat, lon),
                }
            })
            .collect()
    })
}

fn lookup<const WIDTH: usize>(table: &[u8], key: &[u8; WIDTH]) -> Option<usize> {
    let stride = WIDTH + 1;
    let mut low = 0;
    let mut high = table.len() / stride;
    while low < high {
        let middle = low + (high - low) / 2;
        let start = middle * stride;
        if &table[start..start + WIDTH] <= key.as_slice() {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    low.checked_sub(1)
        .and_then(|row| usize::from(table[row * stride + WIDTH]).checked_sub(1))
}

fn ipv4_country(ip: Ipv4Addr) -> Option<usize> {
    let key = ip.octets();
    match key {
        [0 | 10 | 127 | 224..=255, ..]
        | [100, 64..=127, ..]
        | [169, 254, ..]
        | [172, 16..=31, ..]
        | [192, 0, 0 | 2, _]
        | [192, 88, 99, _]
        | [192, 168, ..]
        | [198, 18 | 19, ..]
        | [198, 51, 100, _]
        | [203, 0, 113, _] => None,
        _ => lookup(IPV4, &key),
    }
}

fn ipv6_country(ip: Ipv6Addr) -> Option<usize> {
    if let Some(ip) = ip.to_ipv4_mapped() {
        return ipv4_country(ip);
    }
    let key = ip.octets();
    match key {
        [0x20, 0x01, 0..=1, ..]
        | [0x20, 0x01, 0x0d, 0xb8, ..]
        | [0x20, 0x02, ..]
        | [0x3f, 0xff, 0..=15, ..] => None,
        [0x20..=0x3f, ..] => lookup(IPV6, &[key[0], key[1], key[2], key[3], key[4], key[5]]),
        _ => None,
    }
}

fn peer_country(address: &str) -> Option<usize> {
    match address
        .parse::<SocketAddr>()
        .map(|socket| socket.ip())
        .or_else(|_| address.parse::<IpAddr>())
        .ok()?
    {
        IpAddr::V4(ip) => ipv4_country(ip),
        IpAddr::V6(ip) => ipv6_country(ip),
    }
}

#[derive(Clone, Copy, Default)]
struct Activity {
    peers: usize,
    down: u64,
    up: u64,
}

fn activities(detail: &Value) -> (Vec<Activity>, usize) {
    let mut locations = vec![Activity::default(); countries().len()];
    let mut unknown = 0;
    if let Some(peers) = detail["peers"].as_array() {
        for peer in peers {
            let country = peer["addr"]
                .as_str()
                .or_else(|| peer["ip"].as_str())
                .and_then(peer_country)
                .or_else(|| {
                    // Only the synthetic preview fixture supplies this field.
                    let code = peer["demoCountry"].as_str()?;
                    (peer["client"].as_str() == Some("Preview peer"))
                        .then(|| countries().iter().position(|country| country.code == code))
                        .flatten()
                });
            if let Some(activity) = country.and_then(|country| locations.get_mut(country)) {
                activity.peers += 1;
                activity.down = activity
                    .down
                    .saturating_add(peer["down"].as_u64().unwrap_or(0));
                activity.up = activity.up.saturating_add(peer["up"].as_u64().unwrap_or(0));
            } else {
                unknown += 1;
            }
        }
    }
    (locations, unknown)
}

#[derive(Clone, Copy)]
struct Rotation {
    lon: f64,
    lat: f32,
    last_frame: f64,
    moving: bool,
}

impl Rotation {
    fn new(lat: f32, lon: f32, now: f64, reduced: bool) -> Self {
        Self {
            lon: f64::from(lon).to_radians(),
            lat: lat.to_radians(),
            last_frame: now,
            moving: !reduced,
        }
    }

    fn advance(&mut self, now: f64, reduced: bool) {
        if self.moving && !reduced {
            let elapsed = (now - self.last_frame).max(0.0);
            self.lon = (self.lon + elapsed * ROTATION_SPEED).rem_euclid(std::f64::consts::TAU);
        }
        self.moving = !reduced;
        self.last_frame = now;
    }
}

struct View {
    center: Pos2,
    radius: f32,
    sin_lon: f32,
    cos_lon: f32,
    sin_lat: f32,
    cos_lat: f32,
    sin_tilt: f32,
    cos_tilt: f32,
}

impl View {
    fn new(center: Pos2, radius: f32, rotation: Rotation) -> Self {
        let (sin_lon, cos_lon) = (rotation.lon as f32).sin_cos();
        let (sin_lat, cos_lat) = rotation.lat.sin_cos();
        let (sin_tilt, cos_tilt) = 26.0_f32.to_radians().sin_cos();
        Self {
            center,
            radius,
            sin_lon,
            cos_lon,
            sin_lat,
            cos_lat,
            sin_tilt,
            cos_tilt,
        }
    }

    fn project(&self, point: Direction) -> Option<(Pos2, f32)> {
        let x = self.cos_lon * point.x - self.sin_lon * point.z;
        let z = self.sin_lon * point.x + self.cos_lon * point.z;
        let y = self.cos_lat * point.y - self.sin_lat * z;
        let depth = self.sin_lat * point.y + self.cos_lat * z;
        let tilted = Vec2::new(
            self.cos_tilt * x + self.sin_tilt * y,
            self.sin_tilt * x - self.cos_tilt * y,
        );
        (depth > 0.0).then_some((self.center + tilted * self.radius, depth))
    }
}

fn marker_arc(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    start: f32,
    length: f32,
    color: Color32,
) {
    let points: Vec<_> = (0..=10)
        .map(|step| {
            let angle = start + length * (step as f32 / 10.0);
            center + Vec2::angled(angle) * radius
        })
        .collect();
    painter.add(egui::Shape::line(points, Stroke::new(1.4_f32, color)));
}

fn paint_marker(
    painter: &egui::Painter,
    center: Pos2,
    activity: Activity,
    depth: f32,
    phase: f32,
    animate: bool,
    opacity: f32,
) {
    let shade = (0.60 + depth * 0.40) * opacity;
    let radius = (2.7 + (activity.peers as f32).log2().min(5.0) * 0.5) * (0.60 + depth * 0.40);
    let active = activity.down > 0 || activity.up > 0;
    if animate && active {
        let pulse = (phase + center.y / 49.0).rem_euclid(1.0);
        let pulse_ink = if activity.down > 0 { DOWNLOAD } else { UPLOAD };
        painter.circle_stroke(
            center,
            radius + pulse * 8.0,
            Stroke::new(
                1.0_f32,
                pulse_ink.gamma_multiply((1.0 - pulse) * 0.45 * shade),
            ),
        );
    }
    painter.circle_filled(center, radius + 1.1, Color32::BLACK.gamma_multiply(opacity));
    match (activity.down > 0, activity.up > 0) {
        (true, true) => {
            marker_arc(
                painter,
                center,
                radius,
                PI * 0.5,
                PI,
                DOWNLOAD.gamma_multiply(shade),
            );
            marker_arc(
                painter,
                center,
                radius,
                -PI * 0.5,
                PI,
                UPLOAD.gamma_multiply(shade),
            );
        }
        (true, false) => {
            painter.circle_filled(center, radius, DOWNLOAD.gamma_multiply(shade));
        }
        (false, true) => {
            painter.circle_filled(center, radius, UPLOAD.gamma_multiply(shade));
        }
        (false, false) => {
            painter.circle_stroke(
                center,
                radius,
                Stroke::new(1.0_f32, MUTED.gamma_multiply(shade)),
            );
        }
    }
}

fn route_country(link: &Value, locations: &Value) -> Option<&'static Country> {
    let id = link.get("id")?.as_str()?;
    let code = locations.get(id)?.get("country")?.as_str()?;
    countries()
        .iter()
        .find(|country| country.code.eq_ignore_ascii_case(code))
}

pub(crate) fn route_location(link: &Value, locations: &Value) -> Option<&'static str> {
    route_country(link, locations).map(|country| country.name)
}

struct RouteGroup<'a> {
    country: &'static Country,
    links: Vec<&'a Value>,
}

fn route_groups<'a>(links: &'a [Value], locations: &Value) -> Vec<RouteGroup<'a>> {
    let mut groups: Vec<RouteGroup<'_>> = Vec::new();
    for link in links
        .iter()
        .filter(|link| link["usable"].as_bool() == Some(true))
    {
        let Some(country) = route_country(link, locations) else {
            continue;
        };
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group.country.code == country.code)
        {
            group.links.push(link);
        } else {
            groups.push(RouteGroup {
                country,
                links: vec![link],
            });
        }
    }
    groups
}

fn paint_route_marker(
    painter: &egui::Painter,
    center: Pos2,
    depth: f32,
    links: &[&Value],
    opacity: f32,
) {
    let shade = (0.72 + depth * 0.28) * opacity;
    let radius = (4.0 + (links.len() as f32).log2().min(4.0)) * (0.8 + depth * 0.2);
    painter.circle_filled(center, radius + 1.3, Color32::BLACK.gamma_multiply(opacity));
    if let [link] = links {
        let color = series_color(link);
        painter.circle_stroke(
            center,
            radius + 2.0,
            Stroke::new(1.0_f32, color.gamma_multiply(0.35 * opacity)),
        );
        painter.circle_filled(center, radius, color.gamma_multiply(shade));
    } else {
        let arc = TAU / links.len() as f32;
        let gap = arc.min(0.26) * 0.28;
        for (index, link) in links.iter().enumerate() {
            marker_arc(
                painter,
                center,
                radius,
                -PI * 0.5 + index as f32 * arc + gap,
                arc - gap * 2.0,
                series_color(link).gamma_multiply(shade),
            );
        }
        painter.circle_filled(center, 1.45, Color32::from_gray(210).gamma_multiply(shade));
    }
}

fn route_focus(groups: &[RouteGroup<'_>]) -> (f32, f32) {
    groups
        .iter()
        .max_by_key(|group| group.links.len())
        .map_or((34.0, 40.0), |group| {
            (
                (group.country.lat - 10.0).clamp(-65.0, 65.0),
                group.country.lon + 45.0,
            )
        })
}

fn rate(bytes: u64) -> String {
    let mut amount = bytes as f64;
    for unit in ["B/s", "KiB/s", "MiB/s", "GiB/s", "TiB/s"] {
        if amount < 1024.0 || unit == "TiB/s" {
            return if unit == "B/s" {
                format!("{bytes} {unit}")
            } else {
                format!("{amount:.1} {unit}")
            };
        }
        amount /= 1024.0;
    }
    unreachable!()
}

pub(super) fn legend(ui: &mut Ui, detail: &Value) {
    let (activity, unknown) = activities(detail);
    let located: usize = activity.iter().map(|summary| summary.peers).sum();
    let text = format!("{located} located · {unknown} unknown");
    let status = |ui: &mut Ui| {
        ui.add(egui::Label::new(egui::RichText::new(&text).color(MUTED).size(12.0)).truncate())
            .on_hover_text(format!(
                "{text}\nUnknown locations include private, reserved and unlisted addresses."
            ));
    };
    let markers = [("Download", DOWNLOAD), ("Upload", UPLOAD)];
    let text_width = |label: &str| {
        ui.painter()
            .layout_no_wrap(label.to_owned(), egui::FontId::proportional(12.0), MUTED)
            .size()
            .x
    };
    let gap = 12.0;
    let marker_width: f32 = markers
        .iter()
        .map(|(label, _)| 11.0 + text_width(label))
        .sum();
    let single_row = ui.available_width() >= marker_width + text_width(&text) + gap * 2.0 + 2.0;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (label, color) in markers {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.0, color);
                ui.add(
                    egui::Label::new(egui::RichText::new(label).color(MUTED).size(12.0)).extend(),
                );
            });
        }
        if single_row {
            status(ui);
        }
    });
    if !single_row {
        status(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Rect;

    #[test]
    fn route_pins_group_usable_routes_with_measured_countries() {
        let links = serde_json::json!([
            {"id": "unchecked-warp", "provider": "Cloudflare WARP", "endpoint": "1.0.0.1:2408", "usable": true},
            {"id": "unchecked-direct", "usable": true},
            {"id": "checked-warp", "provider": "Cloudflare WARP", "usable": true},
            {"id": "checked-direct", "usable": true},
            {"id": "inactive", "usable": false},
            {"id": "invalid", "usable": true}
        ]);
        let links = links.as_array().unwrap();
        let locations = serde_json::json!({
            "unchecked-direct": null,
            "checked-warp": {"country": "CH"},
            "checked-direct": {"country": "ch"},
            "inactive": {"country": "US"},
            "invalid": {"country": "XX"}
        });
        assert_eq!(route_location(&links[0], &locations), None);
        assert_eq!(route_location(&links[1], &locations), None);
        assert_eq!(route_location(&links[2], &locations), Some("Switzerland"));
        assert_eq!(route_location(&links[5], &locations), None);

        let groups = route_groups(links, &locations);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].country.code, "CH");
        assert_eq!(groups[0].links, vec![&links[2], &links[3]]);
    }

    #[test]
    fn legend_keeps_the_location_summary_together_at_narrow_widths() {
        let detail = serde_json::json!({"peers": [
            {"addr": "1.0.0.1:6881"},
            {"addr": "192.0.2.2:6881"}
        ]});
        for (width, narrow) in [(190.0, true), (390.0, false)] {
            let ctx = egui::Context::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 90.0))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| legend(ui, &detail));
                },
            );
            let label = |name| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == name => Some(text),
                        _ => None,
                    })
                    .unwrap()
            };
            let download = label("Download");
            let summary = label("1 located · 1 unknown");
            assert_eq!(summary.galley.rows.len(), 1);
            assert_eq!(summary.pos.y - download.pos.y > 5.0, narrow);
            assert!(output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Circle(dot) if dot.fill == DOWNLOAD)
            }));
        }
    }

    #[test]
    fn public_country_lookup_accepts_both_address_families() {
        for (address, code) in [
            ("1.0.0.1:8080", "AU"),
            ("1.0.1.1", "CN"),
            ("[::ffff:1.0.0.1]:6881", "AU"),
            ("[2001:200::f00]:6881", "JP"),
        ] {
            assert_eq!(
                countries()[peer_country(address).unwrap()].code,
                code,
                "{address}"
            );
        }
    }

    #[test]
    fn reserved_and_unreadable_addresses_have_no_location() {
        for address in [
            "0.0.0.0",
            "10.0.0.1:8080",
            "100.64.0.254",
            "127.0.0.1",
            "169.254.0.1",
            "172.20.0.2",
            "192.0.2.1",
            "192.168.0.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "239.0.0.1",
            "[::ffff:10.0.0.1]:6881",
            "::1",
            "2001:db8::1",
            "3fff::1",
            "fc00::10",
            "fe80::2",
            "ff02::1",
            "example.invalid:1234",
        ] {
            assert_eq!(peer_country(address), None, "{address}");
        }
    }

    #[test]
    fn table_lookup_respects_boundaries_and_missing_ranges() {
        let table = [2, 1, 4, 0, 8, 2, 15, 0];
        assert_eq!(lookup(&table, &[1]), None);
        assert_eq!(lookup(&table, &[2]), Some(0));
        assert_eq!(lookup(&table, &[3]), Some(0));
        assert_eq!(lookup(&table, &[4]), None);
        assert_eq!(lookup(&table, &[8]), Some(1));
        assert_eq!(lookup(&table, &[15]), None);
        for (table, width) in [(IPV4, 4), (IPV6, 6)] {
            assert_eq!(table.len() % (width + 1), 0);
            let rows: Vec<_> = table.chunks_exact(width + 1).collect();
            assert!(rows
                .windows(2)
                .all(|pair| pair[0][..width] < pair[1][..width]));
            assert!(rows
                .iter()
                .all(|row| usize::from(row[width]) <= countries().len()));
        }
    }

    #[test]
    fn reduced_motion_resumes_the_turn_from_its_frozen_angle() {
        let mut angle = Rotation::new(34.0, 40.0, 0.0, false);
        angle.advance(0.8, false);
        let frozen = angle.lon;
        angle.advance(1.0, true);
        angle.advance(2.0, true);
        angle.advance(15.0, false);
        assert_eq!(angle.lon, frozen);
        angle.advance(15.2, false);
        assert!((angle.lon - (frozen + 0.2 * ROTATION_SPEED)).abs() < 1e-10);
    }

    #[test]
    fn the_axis_tilts_north_to_the_right() {
        let rotation = Rotation::new(0.0, 0.0, 0.0, false);
        let view = View::new(Pos2::ZERO, 100.0, rotation);
        let (north, _) = view.project(Direction::from_location(50.0, 0.0)).unwrap();
        let (south, _) = view.project(Direction::from_location(-50.0, 0.0)).unwrap();
        let axis = (north - south).normalized();
        assert!((axis.x - 0.44).abs() < 0.01 && (axis.y + 0.90).abs() < 0.01);
    }

    #[test]
    fn projection_hides_the_far_side_and_stays_within_the_disc() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(320.0, 200.0));
        let rotation = Rotation::new(0.0, 0.0, 0.0, false);
        let view = View::new(rect.center(), 100.0, rotation);
        assert_eq!(
            view.project(Direction::from_location(0.0, 0.0)).unwrap().0,
            view.center
        );
        assert!(view.project(Direction::from_location(0.0, 180.0)).is_none());
        assert!(countries()
            .iter()
            .filter_map(|country| view.project(country.position))
            .all(|(pos, _)| pos.distance(view.center) <= view.radius));
    }
}
