use super::{
    button, bytes_text, color, colored, emit, faint, flag, globe_card, list, metric_number, number,
    primary, string, Form, AMBER, BLUE, GREEN, RED,
};
use crate::{
    model::Action,
    ui::{motion_time, numeric_font, paint_icon, palette, tight_semibold, Page, Palette},
};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Layout, Painter, Pos2, Rect, RichText, Sense,
    Shape, Stroke, StrokeKind, Ui,
};
use serde_json::{json, Value};

const SAMPLE_INTERVAL: f64 = 0.25;
const PHASE_SECONDS: f64 = 8.0;
const PLAYBACK_LAG: f64 = 0.42;
const SCALE_DURATION: f64 = 0.28;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Direction {
    Download,
    Upload,
}

impl Direction {
    const BOTH: [Self; 2] = [Self::Download, Self::Upload];

    fn parse(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "download" => Some(Self::Download),
            "upload" => Some(Self::Upload),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Download => "Download",
            Self::Upload => "Upload",
        }
    }

    fn fields(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Download => ("down", "downBytes", "downError"),
            Self::Upload => ("up", "upBytes", "upError"),
        }
    }

    fn ink(self) -> Color32 {
        match self {
            Self::Download => GREEN,
            Self::Upload => BLUE,
        }
    }

    fn paint(self, painter: &Painter, center: Pos2) {
        let tip = if self == Self::Download { 4.0 } else { -4.0 };
        let stroke = Stroke::new(1.35_f32, self.ink());
        painter.line_segment([center + vec2(0.0, -tip), center + vec2(0.0, tip)], stroke);
        painter.add(Shape::line(
            [-3.1, 0.0, 3.1]
                .into_iter()
                .map(|x: f32| center + vec2(x, tip - tip.signum() * x.abs()))
                .collect(),
            stroke,
        ));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reading {
    Rate(u64),
    Waiting,
    Unmeasured,
    Failed,
}

impl Reading {
    fn display(self) -> (String, &'static str) {
        match self {
            Self::Rate(value) => (speed_text(to_mbps(value)), "Mbps"),
            Self::Waiting => ("Waiting".into(), ""),
            Self::Unmeasured => ("No result".into(), ""),
            Self::Failed => ("Failed".into(), ""),
        }
    }
}

struct Test<'a> {
    result: &'a Value,
    links: &'a [Value],
    phase: &'a str,
    sample_phase: Option<Direction>,
    running: bool,
    cancelled: bool,
}

impl<'a> Test<'a> {
    fn new(result: &'a Value) -> Self {
        Self {
            result,
            links: list(result, "links"),
            phase: string(result, "phase"),
            sample_phase: Direction::parse(&result["samplePhase"])
                .or_else(|| Direction::parse(&result["phase"])),
            running: flag(result, "running"),
            cancelled: flag(result, "cancelled"),
        }
    }

    fn reading(&self, row: &Value, direction: Direction) -> Reading {
        let (rate_key, bytes_key, error_key) = direction.fields();
        if row["error"].is_string() || row[error_key].is_string() {
            return Reading::Failed;
        }
        let Some(rate) = row[rate_key].as_u64() else {
            return Reading::Unmeasured;
        };
        let previous =
            direction == Direction::Download && self.sample_phase == Some(Direction::Upload);
        let current = self.sample_phase == Some(direction);
        if previous || rate > 0 || number(row, bytes_key) > 0 {
            return Reading::Rate(rate);
        }
        if self.running {
            return if current && list(self.result, "samples").len() >= 2 {
                Reading::Rate(rate)
            } else {
                Reading::Waiting
            };
        }
        // A stopped phase still has the last live window, but its initial zero is just a default.
        if self.phase == "done"
            && !self.cancelled
            && (current || self.sample_phase.is_none() && self.result["error"].is_null())
        {
            return Reading::Rate(rate);
        }
        Reading::Unmeasured
    }

    fn combined(&self, direction: Direction) -> Reading {
        self.links.iter().fold(
            if self.running {
                Reading::Waiting
            } else {
                Reading::Unmeasured
            },
            |combined, row| match (combined, self.reading(row, direction)) {
                (Reading::Rate(a), Reading::Rate(b)) => Reading::Rate(a.saturating_add(b)),
                (Reading::Rate(value), _) | (_, Reading::Rate(value)) => Reading::Rate(value),
                (Reading::Waiting, _) | (_, Reading::Waiting) if self.running => Reading::Waiting,
                (Reading::Failed, _) | (_, Reading::Failed) => Reading::Failed,
                _ => Reading::Unmeasured,
            },
        )
    }

    fn series(&self, direction: Direction) -> Vec<Sample> {
        let (rates, times) = if self.sample_phase == Some(direction) {
            ("samples", "sampleTimesMs")
        } else if direction == Direction::Download && self.sample_phase == Some(Direction::Upload) {
            ("downloadSamples", "downloadTimesMs")
        } else {
            return Vec::new();
        };
        parse_samples(list(self.result, rates), list(self.result, times))
    }
}

fn to_mbps(rate: u64) -> f64 {
    rate as f64 * 8.0 / 1_000_000.0
}

fn speed_text(value: f64) -> String {
    let precision = if value >= 100.0 {
        0
    } else if value >= 10.0 {
        1
    } else {
        2
    };
    format!("{value:.precision$}")
}

pub(super) fn show(ui: &mut Ui, state: &Value, out: &mut Vec<Action>, modal: &mut Option<Form>) {
    let colors = palette(ui);
    let test = Test::new(&state["shellResults"]["speedtest_status"]);
    let links = list(state, "links");
    let idle = matches!(test.phase, "" | "idle");
    let can_weigh = test.phase == "done"
        && !test.running
        && !test.cancelled
        && test
            .links
            .iter()
            .filter(|row| {
                matches!(test.reading(row, Direction::Download), Reading::Rate(rate) if rate > 0)
                    && links.iter().any(|link| link["id"] == row["id"])
            })
            .count()
            >= 2;

    globe_card(ui, egui::Margin::same(19), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::Sides::new().height(32.0).wrap().show(ui, |ui| {
            let (glyph, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            paint_icon(ui.painter(), Page::Overview, glyph.center(), colors.muted);
            ui.label(tight_semibold("Speed test", 14.0));
        }, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if test.running {
                    if button(ui, "Stop", "Stop measuring and keep the results so far.") {
                        emit(out, "speedtest_stop", json!({}));
                    }
                } else if primary(ui, if idle { "Start" } else { "Run again" },
                    "Measure latency, download and upload on each usable network. This transfers test data.",
                    links.iter().any(|link| flag(link, "usable"))) {
                    emit(out, "speedtest_start", json!({}));
                }
                if can_weigh && button(ui, "Use these speeds", "Review new network shares based on these measurements.") {
                    emit(out, "speedtest_weights", json!({}));
                    *modal = Some(Form::SpeedWeights);
                }
            });
        });
        if idle {
            faint(
                ui,
                "Measure latency, download and upload on each usable network.",
                12.0,
            );
            return;
        }

        let (caption, ink) = match test.phase {
            "ping" => ("Checking latency", colors.muted),
            "download" => ("Measuring download", GREEN),
            "upload" => ("Measuring upload", BLUE),
            _ if test.cancelled => ("Stopped · Partial measurements", AMBER),
            _ if test.result["error"].is_string() => ("Test failed", RED),
            _ => ("Combined results", colors.muted),
        };
        ui.add_space(8.0);
        colored(ui, caption, ink);
        let [download, upload] = Direction::BOTH.map(|direction| test.series(direction));
        let series = [download.as_slice(), upload.as_slice()];
        let motion = live_view(ui, state, &test, series);
        if test.running {
            ui.add_space(8.0);
            progress(ui, &test, motion, ink);
        }
        ui.add_space(16.0);
        summary(ui, &test, series, motion);
        if test.running || !download.is_empty() || !upload.is_empty() {
            ui.add_space(12.0);
            chart(ui, &test, series, motion);
        }
        if !test.links.is_empty() {
            ui.add_space(16.0);
            network_results(ui, &test, links, out);
        }
        if let Some(error) = test.result["error"].as_str() {
            ui.add_space(8.0);
            colored(ui, error, RED);
        }
    });
}

fn progress(ui: &mut Ui, test: &Test<'_>, motion: Option<LiveView>, ink: Color32) {
    let colors = palette(ui);
    let measured = test.result["progress"].as_f64().unwrap_or_default();
    let fraction = motion
        .map_or(measured, |view| {
            let down = view.heads[0].unwrap_or(if test.sample_phase == Some(Direction::Upload) {
                PHASE_SECONDS
            } else {
                0.0
            });
            let up = view.heads[1].unwrap_or_default();
            (0.08 + 0.46 * ((down + up) / PHASE_SECONDS)).min(measured)
        })
        .clamp(0.0, 1.0) as f32;
    let (track, response) = ui.allocate_exact_size(vec2(ui.available_width(), 3.0), Sense::hover());
    ui.painter().rect_filled(track, 2, colors.line);
    if fraction > 0.0 {
        ui.painter().rect_filled(
            track.with_max_x(track.left() + track.width() * fraction),
            2,
            ink,
        );
    }
    response.on_hover_text("Progress through latency, download and upload.");
}

fn summary(ui: &mut Ui, test: &Test<'_>, series: [&[Sample]; 2], motion: Option<LiveView>) {
    let ping = test
        .links
        .iter()
        .filter_map(|row| row["pingMs"].as_u64())
        .min();
    let bytes = test.links.iter().fold(0u64, |sum, row| {
        sum.saturating_add(number(row, "downBytes"))
            .saturating_add(number(row, "upBytes"))
    });
    let has_traffic_sample = bytes > 0 || list(test.result, "samples").len() >= 2;
    let pending = if test.running { "Waiting" } else { "No result" };
    let throughput = |index: usize| {
        let direction = Direction::BOTH[index];
        let reading = test.combined(direction);
        if test.sample_phase == Some(direction) && matches!(reading, Reading::Rate(_)) {
            if let Some(head) = motion.and_then(|view| view.heads[index]) {
                return (speed_text(sample_at(series[index], head).mbps), "Mbps");
            }
        }
        reading.display()
    };
    let metrics = [
        (
            "Download",
            Some(Direction::Download),
            throughput(0),
            "Combined download throughput. Partial results show the most recent measured rate.",
        ),
        (
            "Upload",
            Some(Direction::Upload),
            throughput(1),
            "Combined upload throughput. Partial results show the most recent measured rate.",
        ),
        (
            "Latency",
            None,
            ping.map_or((pending.into(), ""), |ms| (ms.to_string(), "ms")),
            "Lowest latency measured across the tested networks.",
        ),
        (
            "Data used",
            None,
            if has_traffic_sample {
                (bytes_text(bytes), "")
            } else {
                (pending.into(), "")
            },
            "Total bytes transferred during the download and upload phases.",
        ),
    ];
    let columns = if ui.available_width() >= 482.0 { 4 } else { 2 };
    for (row, entries) in metrics.chunks(columns).enumerate() {
        if row > 0 {
            ui.add_space(12.0);
        }
        ui.columns(columns, |columns| {
            for (ui, (label, direction, (value, unit), tip)) in columns.iter_mut().zip(entries) {
                metric(ui, label, *direction, value, unit, tip);
            }
        });
    }
}

fn metric(
    ui: &mut Ui,
    label: &str,
    direction: Option<Direction>,
    value: &str,
    unit: &str,
    tip: &str,
) {
    let colors = palette(ui);
    let result = ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            if let Some(direction) = direction {
                let (icon, _) = ui.allocate_exact_size(vec2(12.0, 14.0), Sense::hover());
                direction.paint(ui.painter(), icon.center());
            }
            ui.label(RichText::new(label).size(12.0).color(colors.muted));
        });
        ui.add_space(3.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
        let missing = value
            .as_bytes()
            .first()
            .is_none_or(|byte| !byte.is_ascii_digit());
        if missing {
            let ink = if value == "Failed" { RED } else { colors.muted };
            ui.painter().text(
                rect.left_center(),
                Align2::LEFT_CENTER,
                value,
                FontId::proportional(14.0),
                ink,
            );
            return;
        }
        let painter = ui.painter().with_clip_rect(rect);
        let units = painter.layout_no_wrap(unit.into(), FontId::proportional(11.0), colors.muted);
        let gap = if unit.is_empty() { 0.0 } else { 5.0 };
        let value_width = rect.width() - units.size().x - gap;
        let mut amount = metric_number(ui, value, 30.0);
        if amount.size().x > value_width {
            amount = metric_number(ui, value, 22.0);
        }
        let top = rect.center().y - amount.size().y / 2.0;
        let width = amount.size().x;
        let baseline = |galley: &egui::Galley| {
            galley
                .rows
                .first()
                .and_then(|row| row.glyphs.first())
                .map_or(0.0, |glyph| glyph.pos.y)
        };
        let baseline_y = top + baseline(&amount);
        painter.galley(pos2(rect.left(), top), amount, colors.fg);
        if !unit.is_empty() {
            painter.galley(
                pos2(rect.left() + width + gap, baseline_y - baseline(&units)),
                units,
                colors.muted,
            );
        }
    });
    result.response.on_hover_text(tip);
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sample {
    time: f64,
    mbps: f64,
}

fn parse_samples(rates: &[Value], times_ms: &[Value]) -> Vec<Sample> {
    let has_times = rates.len() == times_ms.len()
        && times_ms.iter().all(Value::is_u64)
        && times_ms
            .windows(2)
            .all(|pair| pair[0].as_u64() < pair[1].as_u64());
    rates
        .iter()
        .enumerate()
        .filter_map(|(i, rate)| {
            Some(Sample {
                time: if has_times {
                    times_ms[i].as_f64()? / 1_000.0
                } else {
                    i as f64 * SAMPLE_INTERVAL
                },
                mbps: to_mbps(rate.as_u64()?),
            })
        })
        .collect()
}

fn time_extent(series: [&[Sample]; 2], running: bool) -> f64 {
    let latest = series
        .into_iter()
        .filter_map(|samples| samples.last())
        .map(|sample| sample.time)
        .fold(0.0, f64::max);
    // Keep the live axis steady. A stopped test fills the chart with the time actually measured.
    if running {
        latest.max(PHASE_SECONDS)
    } else if latest > 0.0 && series.iter().any(|samples| samples.len() > 1) {
        latest
    } else {
        latest.max(SAMPLE_INTERVAL)
    }
}

fn axis(peak: f64) -> (f64, usize) {
    let rough = (peak * 1.08).max(0.1) / 4.0;
    let magnitude = 10.0_f64.powf(rough.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|factor| factor * magnitude)
        .find(|step| *step >= rough)
        .unwrap_or(10.0 * magnitude);
    (step, (rough * 4.0 / step).ceil() as usize)
}

#[derive(Clone, Copy)]
struct Plot {
    rect: Rect,
    end: f64,
    top: f64,
}

impl Plot {
    fn x(self, time: f64) -> f32 {
        self.rect.left() + self.rect.width() * (time / self.end) as f32
    }

    fn point(self, sample: Sample) -> Pos2 {
        pos2(
            self.x(sample.time),
            self.rect.bottom() - self.rect.height() * (sample.mbps / self.top) as f32,
        )
    }
}

fn chart(ui: &mut Ui, test: &Test<'_>, series: [&[Sample]; 2], motion: Option<LiveView>) {
    let colors = palette(ui);
    let has_samples = series.iter().any(|samples| !samples.is_empty());
    let (outer, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 192.0), Sense::hover());
    if !ui.is_rect_visible(outer) {
        return;
    }
    if motion.is_some_and(|view| view.repaint) {
        ui.ctx().request_repaint();
    }
    let painter = ui.painter().with_clip_rect(outer);
    painter.rect(
        outer,
        9,
        colors.bg.gamma_multiply(0.20),
        Stroke::new(1.0_f32, colors.line),
        StrokeKind::Inside,
    );
    if !has_samples {
        painter.text(
            outer.center(),
            Align2::CENTER_CENTER,
            "Waiting for throughput samples",
            FontId::proportional(12.0),
            colors.muted,
        );
        return;
    }

    let (step, ticks) = axis(peak(series));
    let default_top = step * ticks as f64;
    let top = motion.map_or(default_top, |view| view.top);
    let axis_font = numeric_font(10.0, false);
    let max_label = format_axis(default_top);
    let label_width = painter
        .layout_no_wrap(max_label, axis_font.clone(), colors.muted)
        .size()
        .x
        .max(32.0);
    let plot = Plot {
        rect: Rect::from_min_max(
            outer.left_top() + vec2(label_width + 19.0, 31.0),
            outer.right_bottom() - vec2(19.0, 42.0),
        ),
        end: time_extent(series, test.running),
        top,
    };
    if !plot.rect.is_positive() {
        return;
    }
    painter.text(
        outer.left_top() + vec2(11.0, 11.0),
        Align2::LEFT_TOP,
        "Mbps",
        FontId::proportional(10.0),
        colors.muted,
    );
    let grid = Stroke::new(1.0_f32, colors.line);
    let grid_axis = |step: f64, opacity: f32| {
        let gap = plot.rect.height() * (step / top) as f32;
        let opacity = opacity * ((gap - 10.0) / 8.0).clamp(0.0, 1.0);
        for i in 1..=6 {
            let mbps = i as f64 * step;
            if mbps > top * 1.00001 {
                break;
            }
            let y = plot.point(Sample { time: 0.0, mbps }).y;
            painter.hline(
                plot.rect.x_range(),
                y,
                Stroke::new(1.0_f32, colors.line.gamma_multiply(opacity)),
            );
            painter.text(
                pos2(plot.rect.left() - 8.0, y),
                Align2::RIGHT_CENTER,
                format_axis(mbps),
                axis_font.clone(),
                colors.muted.gamma_multiply(opacity),
            );
        }
    };
    if let Some((old_step, opacity)) = motion.and_then(|view| view.old_grid) {
        grid_axis(old_step, opacity);
        grid_axis(step, 1.0 - opacity);
    } else {
        grid_axis(step, 1.0);
    }
    painter.hline(plot.rect.x_range(), plot.rect.bottom(), grid);
    painter.text(
        plot.rect.left_bottom() - vec2(8.0, 0.0),
        Align2::RIGHT_CENTER,
        "0",
        axis_font.clone(),
        colors.muted,
    );
    let tick_step = if plot.rect.width() >= 500.0 {
        1.0
    } else if plot.rect.width() >= 240.0 {
        2.0
    } else {
        4.0
    };
    let tick_step = if plot.end < tick_step * 2.0 && plot.end > 0.5 {
        tick_step / 2.0
    } else {
        tick_step
    };
    let times = std::iter::once(0.0)
        .chain(
            (1..=16)
                .map(|i| f64::from(i) * tick_step)
                .take_while(|time| plot.x(plot.end) - plot.x(*time) > 35.0),
        )
        .chain(std::iter::once(plot.end));
    for time in times {
        let x = plot.x(time);
        painter.vline(x, plot.rect.y_range(), grid);
        painter.text(
            pos2(x, plot.rect.bottom() + 8.0),
            Align2::CENTER_TOP,
            format_axis(time),
            axis_font.clone(),
            colors.muted,
        );
    }
    painter.text(
        pos2(plot.rect.center().x, outer.bottom() - 9.0),
        Align2::CENTER_BOTTOM,
        "Time in each phase (s)",
        FontId::proportional(10.0),
        colors.muted,
    );

    for (index, (direction, samples)) in Direction::BOTH.into_iter().zip(series).enumerate() {
        if let Some(last) = samples.last() {
            let until = motion
                .and_then(|view| view.heads[index])
                .unwrap_or(last.time);
            paint_series(&painter, plot, direction, samples, until, colors);
        }
    }
    if let Some(pos) = response.hover_pos().filter(|pos| plot.rect.contains(*pos)) {
        let shown = |index: usize| {
            let samples = series[index];
            let count = motion
                .and_then(|view| view.heads[index])
                .map_or(samples.len(), |head| {
                    samples.partition_point(|sample| sample.time <= head)
                });
            &samples[..count]
        };
        inspect(&painter, plot, pos, [shown(0), shown(1)], colors);
    }
}

fn format_axis(value: f64) -> String {
    format!("{value:.3}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}

fn peak(series: [&[Sample]; 2]) -> f64 {
    series
        .into_iter()
        .flatten()
        .map(|sample| sample.mbps)
        .fold(0.0, f64::max)
}

#[derive(Clone, Copy)]
struct PhaseClock {
    origin: f64,
    count: usize,
    last: f64,
}

impl PhaseClock {
    fn advance(prior: Option<Self>, now: f64, samples: &[Sample]) -> Option<(Self, f64, bool)> {
        let (first, last) = (samples.first()?.time, samples.last()?.time);
        let prior = prior.filter(|clock| {
            samples
                .get(clock.count - 1)
                .is_some_and(|sample| sample.time == clock.last)
        });
        let mut origin = prior.map_or(now - last, |clock| clock.origin);
        if let Some(clock) = prior {
            // Restart from the old edge after a stalled publication instead of jumping to catch up.
            if last > clock.last && now - origin - PLAYBACK_LAG > clock.last + 0.04 {
                origin = now - clock.last - PLAYBACK_LAG;
            }
        }
        let time = (now - origin - PLAYBACK_LAG).clamp(first, last);
        Some((
            Self {
                origin,
                count: samples.len(),
                last,
            },
            time,
            time < last,
        ))
    }
}

#[derive(Clone, Copy)]
struct Scale {
    initial: f64,
    target: f64,
    old_step: f64,
    step: f64,
    at: f64,
}

impl Scale {
    fn fraction(self, now: f64) -> f64 {
        ((now - self.at) / SCALE_DURATION).clamp(0.0, 1.0)
    }

    fn value(self, now: f64) -> f64 {
        let t = self.fraction(now);
        if t == 1.0 {
            self.target
        } else {
            self.initial + (self.target - self.initial) * (1.0 - (1.0 - t).powi(3))
        }
    }

    fn advance(prior: Option<Self>, now: f64, target: f64, step: f64) -> Self {
        if let Some(scale) = prior.filter(|scale| scale.target == target && scale.step == step) {
            return scale;
        }
        let old_step = prior.map_or(step, |scale| {
            if scale.fraction(now) < 0.5 {
                scale.old_step
            } else {
                scale.step
            }
        });
        Self {
            initial: prior.map_or(target, |scale| scale.value(now)),
            target,
            old_step,
            step,
            at: now,
        }
    }
}

#[derive(Clone, Copy)]
struct Motion {
    clocks: [Option<PhaseClock>; 2],
    scale: Scale,
    at: f64,
}

#[derive(Clone, Copy)]
struct LiveView {
    heads: [Option<f64>; 2],
    top: f64,
    old_grid: Option<(f64, f32)>,
    repaint: bool,
}

fn live_view(ui: &Ui, state: &Value, test: &Test<'_>, series: [&[Sample]; 2]) -> Option<LiveView> {
    let id = ui.id().with("speed-test-motion");
    let allowed = flag(state, "smoothSpeedChart") || motion_time(ui, 1.0) > 0.0;
    if !test.running || !allowed || test.phase == "ping" {
        ui.ctx().data_mut(|data| data.remove::<Motion>(id));
        return None;
    }
    let now = ui.input(|input| input.time);
    let (motion, view) = ui.ctx().data(|data| {
        let prior = data
            .get_temp::<Motion>(id)
            .filter(|motion| now - motion.at < 1.25);
        motion_frame(prior, now, series)
    });
    ui.ctx().data_mut(|data| data.insert_temp(id, motion));
    Some(view)
}

fn motion_frame(prior: Option<Motion>, now: f64, series: [&[Sample]; 2]) -> (Motion, LiveView) {
    let (step, ticks) = axis(peak(series));
    let scale = Scale::advance(
        prior.map(|motion| motion.scale),
        now,
        step * ticks as f64,
        step,
    );
    let mut top = scale.value(now);
    let old_grid = (scale.old_step != scale.step && scale.fraction(now) < 1.0)
        .then(|| (scale.old_step, 1.0 - scale.fraction(now) as f32));
    let mut repaint = top != scale.target || old_grid.is_some();
    let mut clocks = [None; 2];
    let heads = std::array::from_fn(|i| {
        let (clock, head, moving) =
            PhaseClock::advance(prior.and_then(|motion| motion.clocks[i]), now, series[i])?;
        clocks[i] = Some(clock);
        repaint |= moving;
        let visible_peak = series[i]
            .iter()
            .take_while(|sample| sample.time <= head)
            .map(|sample| sample.mbps)
            .fold(sample_at(series[i], head).mbps, f64::max);
        top = top.max(visible_peak * 1.02);
        Some(head)
    });
    (
        Motion {
            clocks,
            scale,
            at: now,
        },
        LiveView {
            heads,
            top,
            old_grid,
            repaint,
        },
    )
}

fn sample_at(samples: &[Sample], time: f64) -> Sample {
    let i = samples
        .partition_point(|sample| sample.time <= time)
        .saturating_sub(1);
    if i + 1 == samples.len() {
        samples[i]
    } else {
        interpolate(samples, i, time)
    }
}

fn tangent(left: f64, right: f64) -> f64 {
    if left * right > 0.0 {
        2.0 * left * right / (left + right)
    } else {
        0.0
    }
}

fn interpolate(samples: &[Sample], i: usize, time: f64) -> Sample {
    let (a, b) = (samples[i], samples[i + 1]);
    let slope = |a: Sample, b: Sample| (b.mbps - a.mbps) / (b.time - a.time);
    let secant = slope(a, b);
    let incoming = |end: usize| {
        let last = slope(samples[end - 1], samples[end]);
        if end > 1 {
            tangent(slope(samples[end - 2], samples[end - 1]), last)
        } else {
            last
        }
    };
    // Use only rates known when this segment arrived, so future samples cannot move the visible line.
    let entering = if i > 0 { incoming(i) } else { secant };
    let limit = 2.0 * secant.abs();
    let m0 = if entering * secant > 0.0 {
        entering.clamp(-limit, limit)
    } else {
        0.0
    };
    let m1 = incoming(i + 1);
    let width = b.time - a.time;
    let t = (time - a.time) / width;
    let delta = b.mbps - a.mbps;
    let mbps = a.mbps
        + t * (width * m0
            + t * (3.0 * delta - width * (2.0 * m0 + m1) + t * (width * (m0 + m1) - 2.0 * delta)));
    Sample {
        time,
        mbps: mbps.clamp(a.mbps.min(b.mbps), a.mbps.max(b.mbps)),
    }
}

fn paint_series(
    painter: &Painter,
    plot: Plot,
    direction: Direction,
    samples: &[Sample],
    until: f64,
    colors: Palette,
) {
    let ink = direction.ink();
    let mut points = vec![plot.point(samples[0])];
    for (i, pair) in samples.windows(2).enumerate() {
        if pair[0].time >= until {
            break;
        }
        let span = pair[1].time.min(until) - pair[0].time;
        for n in 1..=5 {
            let sample = interpolate(samples, i, pair[0].time + span * f64::from(n) / 5.0);
            points.push(plot.point(sample));
        }
    }
    let mut fill = egui::Mesh::default();
    for (i, point) in points.iter().enumerate() {
        fill.colored_vertex(*point, ink.gamma_multiply(0.19));
        fill.colored_vertex(pos2(point.x, plot.rect.bottom()), ink.gamma_multiply(0.025));
        if i > 0 {
            let k = 2 * i as u32;
            fill.add_triangle(k - 2, k, k - 1);
            fill.add_triangle(k - 1, k, k + 1);
        }
    }
    let end = *points.last().unwrap();
    if points.len() > 1 {
        painter.add(Shape::mesh(fill));
        painter.add(Shape::line(points, Stroke::new(1.8_f32, ink)));
    }
    painter.circle_filled(end, 4.2, colors.bg);
    painter.circle_filled(end, 2.8, ink);
}

fn nearest(samples: &[Sample], time: f64) -> Option<Sample> {
    samples
        .iter()
        .copied()
        .min_by(|a, b| (a.time - time).abs().total_cmp(&(b.time - time).abs()))
}

fn inspect(painter: &Painter, plot: Plot, cursor: Pos2, series: [&[Sample]; 2], colors: Palette) {
    let time = f64::from((cursor.x - plot.rect.left()) / plot.rect.width()) * plot.end;
    let closest = series
        .into_iter()
        .filter_map(|samples| nearest(samples, time))
        .min_by(|a, b| (a.time - time).abs().total_cmp(&(b.time - time).abs()));
    let Some(closest) = closest else { return };
    let readings = Direction::BOTH
        .into_iter()
        .zip(series)
        .filter_map(|(direction, samples)| {
            nearest(samples, closest.time)
                .filter(|sample| (sample.time - closest.time).abs() <= SAMPLE_INTERVAL / 2.0)
                .map(|sample| (direction, sample))
        })
        .collect::<Vec<_>>();
    let x = plot.x(closest.time);
    painter.vline(x, plot.rect.y_range(), Stroke::new(1.0_f32, colors.faint));
    let width = 186.0_f32.min(plot.rect.width());
    let right = x + width + 10.0 <= plot.rect.right();
    let left = if right { x + 10.0 } else { x - width - 10.0 };
    let tip = Rect::from_min_size(
        pos2(left.max(plot.rect.left()), plot.rect.top() + 5.0),
        vec2(width, 31.0 + 19.0 * readings.len() as f32),
    );
    painter.rect(
        tip,
        6,
        colors.raised,
        Stroke::new(1.0_f32, colors.line),
        StrokeKind::Inside,
    );
    let text = painter.with_clip_rect(tip.shrink(1.0));
    text.text(
        tip.left_top() + vec2(10.0, 7.0),
        Align2::LEFT_TOP,
        format!("{} s into phase", format_axis(closest.time)),
        FontId::proportional(11.0),
        colors.muted,
    );
    for (i, (direction, sample)) in readings.into_iter().enumerate() {
        let point = plot.point(sample);
        painter.circle_filled(point, 4.0, colors.bg);
        painter.circle_stroke(point, 3.5, Stroke::new(1.4_f32, direction.ink()));
        let y = tip.top() + 29.0 + 19.0 * i as f32;
        text.circle_filled(pos2(tip.left() + 12.0, y), 2.5, direction.ink());
        let label = if width >= 146.0 {
            direction.label()
        } else if direction == Direction::Download {
            "Down"
        } else {
            "Up"
        };
        text.text(
            pos2(tip.left() + 22.0, y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(11.0),
            colors.fg,
        );
        text.text(
            pos2(tip.right() - 10.0, y),
            Align2::RIGHT_CENTER,
            format!("{} Mbps", speed_text(sample.mbps)),
            numeric_font(11.0, false),
            colors.fg,
        );
    }
}

fn network_results(ui: &mut Ui, test: &Test<'_>, links: &[Value], out: &mut Vec<Action>) {
    let colors = palette(ui);
    let width = ui.available_width();
    let compact = width < 525.0;
    let stat_width = ((width - 205.0) / 3.0).clamp(92.0, 142.0);
    let heading = FontId::proportional(11.0);
    let (header, _) = ui.allocate_exact_size(vec2(width, 23.0), Sense::hover());
    let metric_x = |rect: Rect, index: usize| {
        if compact {
            rect.left() + 6.0 + index as f32 * (rect.width() - 12.0) / 3.0
        } else {
            rect.right() - 64.0 - (3 - index) as f32 * stat_width
        }
    };
    ui.painter().text(
        header.left_center() + vec2(6.0, 0.0),
        Align2::LEFT_CENTER,
        "Network",
        heading.clone(),
        colors.muted,
    );
    if !compact {
        for (i, label) in ["Download", "Upload", "Latency"].into_iter().enumerate() {
            ui.painter().text(
                pos2(metric_x(header, i), header.center().y),
                Align2::LEFT_CENTER,
                label,
                heading.clone(),
                colors.muted,
            );
        }
    }

    for (row, link) in links
        .iter()
        .filter_map(|link| {
            test.links
                .iter()
                .find(|row| row["id"] == link["id"])
                .map(|row| (row, Some(link)))
        })
        .chain(
            test.links
                .iter()
                .filter(|row| !links.iter().any(|link| link["id"] == row["id"]))
                .map(|row| (row, None)),
        )
    {
        let can_retest = !test.running && link.is_some_and(|link| flag(link, "usable"));
        let sense = if can_retest {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) =
            ui.allocate_exact_size(vec2(width, if compact { 67.0 } else { 46.0 }), sense);
        let hovered = can_retest && (response.hovered() || response.has_focus());
        let painter = ui.painter().with_clip_rect(rect);
        if hovered {
            painter.rect_filled(rect.shrink(1.0), 5, colors.raised);
        }
        if response.has_focus() {
            painter.rect_stroke(
                rect.shrink(1.0),
                5,
                Stroke::new(1.0_f32, colors.faint),
                StrokeKind::Inside,
            );
        }
        painter.hline(
            rect.x_range(),
            rect.top() + 0.5,
            Stroke::new(1.0_f32, colors.line),
        );

        let name = string(row, "name");
        let route = link.unwrap_or(row);
        let provider = if flag(route, "vpn") {
            let provider = string(route, "provider");
            if provider.is_empty() {
                "VPN"
            } else {
                provider
            }
        } else {
            "No VPN"
        };
        let name_x = rect.left() + 20.0;
        let name_y = rect.top() + 15.0;
        let name_end = if compact {
            rect.right() - 66.0
        } else {
            metric_x(rect, 0) - 12.0
        };
        painter.circle_filled(pos2(rect.left() + 9.0, name_y), 3.2, color(route));
        cell(
            &painter,
            pos2(name_x, name_y),
            name,
            FontId::proportional(13.0),
            colors.fg,
            name_end - name_x,
        );
        cell(
            &painter,
            pos2(name_x, name_y + 17.0),
            provider,
            FontId::proportional(11.0),
            colors.muted,
            name_end - name_x,
        );

        let ping = row["pingMs"].as_u64().map_or_else(
            || {
                if row["error"].is_string() {
                    "Failed".into()
                } else if test.running {
                    "Waiting".into()
                } else {
                    "No result".into()
                }
            },
            |ms| format!("{ms} ms"),
        );
        let values = Direction::BOTH.map(|direction| {
            let (value, unit) = test.reading(row, direction).display();
            if unit.is_empty() {
                value
            } else {
                format!("{value} {unit}")
            }
        });
        let y = if compact {
            rect.top() + 52.0
        } else {
            rect.center().y
        };
        for (i, value) in values.iter().chain(std::iter::once(&ping)).enumerate() {
            let mut x = metric_x(rect, i);
            let mut width = if compact {
                (width - 12.0) / 3.0
            } else {
                stat_width
            };
            if let Some(direction) = Direction::BOTH.get(i).copied().filter(|_| compact) {
                direction.paint(&painter, pos2(x + 5.0, y));
                x += 15.0;
                width -= 15.0;
            }
            let ink = if value == "Failed" {
                RED
            } else if value.as_bytes()[0].is_ascii_digit() {
                colors.fg
            } else {
                colors.muted
            };
            cell(
                &painter,
                pos2(x, y),
                value,
                FontId::proportional(12.0),
                ink,
                width - 4.0,
            );
        }
        if can_retest {
            let y = if compact { name_y } else { rect.center().y };
            let ink = if hovered { colors.fg } else { colors.muted };
            painter.text(
                pos2(rect.right() - 18.0, y),
                Align2::RIGHT_CENTER,
                "Retest",
                FontId::proportional(11.0),
                ink,
            );
            let pos = pos2(rect.right() - 10.0, y);
            painter.add(Shape::line(
                vec![
                    pos + vec2(-2.0, -3.0),
                    pos + vec2(1.0, 0.0),
                    pos + vec2(-2.0, 3.0),
                ],
                Stroke::new(1.2_f32, ink),
            ));
        }

        let mut detail = format!(
            "{name} · {provider}\nDownload  {}\nUpload  {}\nLatency  {ping}",
            values[0], values[1]
        );
        for (key, prefix) in [
            ("error", ""),
            ("downError", "Download · "),
            ("upError", "Upload · "),
        ] {
            if let Some(error) = row[key].as_str() {
                detail.push_str(&format!("\n{prefix}{error}"));
            }
        }
        response.widget_info(|| {
            let label = if can_retest {
                format!("Retest {name}")
            } else {
                detail.clone()
            };
            egui::WidgetInfo::labeled(egui::WidgetType::Button, can_retest, label)
        });
        let response = if can_retest {
            response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!(
                    "Run the speed test on this network only.\n\n{detail}"
                ))
        } else {
            response.on_hover_text(detail)
        };
        if response.clicked() {
            emit(out, "speedtest_start", json!({"id": row["id"]}));
        }
    }
}

fn cell(painter: &Painter, at: Pos2, text: &str, font: FontId, ink: Color32, width: f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, ink);
    job.wrap.max_width = width.max(0.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = painter.layout_job(job);
    painter.galley(at - vec2(0.0, galley.size().y / 2.0), galley, ink);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_download_keeps_its_measurement_without_a_phantom_upload() {
        let result = json!({
            "phase": "done", "samplePhase": "download", "cancelled": true,
            "links": [{"down": 8_000_000, "up": 0, "downBytes": 2_000_000, "upBytes": 0}],
            "samples": [0, 2_000_000, 8_000_000], "sampleTimesMs": [0, 250, 516]
        });
        let test = Test::new(&result);
        assert_eq!(test.combined(Direction::Download), Reading::Rate(8_000_000));
        assert_eq!(test.combined(Direction::Upload), Reading::Unmeasured);
        let download = test.series(Direction::Download);
        assert_eq!(
            download[2],
            Sample {
                time: 0.516,
                mbps: 64.0
            }
        );
        assert_eq!(time_extent([&download, &[]], false), 0.516);
        assert_eq!(time_extent([&download, &[]], true), 8.0);
    }

    #[test]
    fn upload_keeps_completed_download_and_its_own_timestamps() {
        let result = json!({
            "phase": "upload", "samplePhase": "upload", "running": true,
            "links": [{"down": 0, "up": 0, "downBytes": 1_000_000, "upBytes": 0}],
            "downloadSamples": [0, 1_000_000], "downloadTimesMs": [0, 8002],
            "samples": [0], "sampleTimesMs": [1]
        });
        let test = Test::new(&result);
        assert_eq!(test.combined(Direction::Download), Reading::Rate(0));
        assert_eq!(test.combined(Direction::Upload), Reading::Waiting);
        assert_eq!(test.series(Direction::Download)[1].time, 8.002);
        assert_eq!(test.series(Direction::Upload)[0].time, 0.001);
    }

    #[test]
    fn legacy_status_uses_zero_based_quarter_second_samples() {
        let result = json!({"phase": "done", "samplePhase": "upload", "samples": [0, 1, 2, 3]});
        let test = Test::new(&result);
        assert!(test.series(Direction::Download).is_empty());
        assert_eq!(test.series(Direction::Upload)[3].time, 0.75);
    }

    #[test]
    fn rounded_chart_scale_fits_the_peak_and_curves_stay_within_adjacent_samples() {
        let samples = parse_samples(
            &[json!(0), json!(10_000_000), json!(9_000_000)],
            &[json!(0), json!(300), json!(510)],
        );
        let (step, ticks) = axis(80.0);
        assert!(step * ticks as f64 > 80.0);
        for i in 0..samples.len() - 1 {
            let (a, b) = (samples[i], samples[i + 1]);
            assert_eq!(interpolate(&samples, i, a.time), a);
            assert!((interpolate(&samples, i, b.time).mbps - b.mbps).abs() < 0.00001);
            let midpoint = interpolate(&samples, i, (a.time + b.time) / 2.0).mbps;
            assert!((a.mbps.min(b.mbps)..=a.mbps.max(b.mbps)).contains(&midpoint));
            assert_eq!(
                interpolate(&samples[..i + 2], i, (a.time + b.time) / 2.0).mbps,
                midpoint
            );
        }
    }

    #[test]
    fn playback_keeps_its_speed_across_quarter_second_publications() {
        let samples: Vec<_> = (0..=8)
            .map(|i| Sample {
                time: f64::from(i) * SAMPLE_INTERVAL,
                mbps: f64::from(i) * 11.0,
            })
            .collect();
        let mut motion = None;
        let mut previous = 0.0;
        for frame in 0..=120 {
            let elapsed = f64::from(frame) / 60.0;
            let visible = samples.partition_point(|sample| sample.time <= elapsed);
            let (next, view) = motion_frame(motion, 90.0 + elapsed, [&samples[..visible], &[]]);
            motion = Some(next);
            let head = view.heads[0].unwrap();
            if frame > 28 {
                assert!((head - previous - 1.0 / 60.0).abs() < 0.00001);
            }
            assert!(head <= samples[visible - 1].time);
            previous = head;
        }
    }

    #[test]
    fn scale_starts_from_the_previous_frame_and_settles_before_playback_reaches_a_new_peak() {
        let low = Sample {
            time: 0.0,
            mbps: 4.0,
        };
        let high = Sample {
            time: 0.25,
            mbps: 280.0,
        };
        let (prior, start) = motion_frame(None, 90.0, [&[low], &[]]);
        let samples = [low, high];
        let (mut motion, change) = motion_frame(Some(prior), 90.25, [&samples, &[]]);
        let final_top = motion.scale.target;
        assert_eq!(change.top, start.top);
        let mut previous = change.top;
        for frame in 1..=24 {
            let (next, view) = motion_frame(
                Some(motion),
                90.25 + f64::from(frame) / 60.0,
                [&samples, &[]],
            );
            assert!((previous..=final_top).contains(&view.top));
            motion = next;
            previous = view.top;
        }
        assert_eq!(previous, final_top);
    }
}
