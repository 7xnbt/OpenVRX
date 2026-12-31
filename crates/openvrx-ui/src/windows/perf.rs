//! Advanced frame timing, in two views.  The first shows the frames of the
//! application and the compositor ([`frames`]).  The second shows what else
//! can be timed:
//!
//! * the runtime's housekeeping loop: how regularly it runs and how long
//!   each iteration works (sampled by the runtime itself, fetched over IPC);
//! * pose update rate of every device;
//! * IPC round-trip time of the device poll;
//! * CPU and GPU time of the VR View's rendering (GL timer queries).

mod frames;

use std::sync::{Arc, Mutex};

use egui::text::LayoutJob;
use egui::{pos2, vec2, Align2, Color32, Galley, Rect, RichText, Sense, Shape, Stroke, TextFormat, Ui};
use openvrx_brand::theme::{font, palette, with_alpha};
use openvrx_brand::widgets;
use openvrx_brand::{icons, metrics};
use openvrx_ipc::status::RefreshTiming;

use crate::app::{AppAction, WindowKind};
use crate::model::{device_order, display_name, Model};
use crate::render::RenderStats;

/// What the window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum View {
    /// The headset's refreshes.
    Frames,
    /// The runtime's loop, device updates, IPC and the VR View.
    Runtime,
}

/// Window state.
pub struct PerfWindow {
    pub view: View,
    pub paused: bool,
    pub span_s: f32,
    /// Show every number about the frames.
    pub details: bool,
    /// What there was when the user paused.
    frozen: Option<(Vec<openvrx_ipc::TimingSample>, Vec<RefreshTiming>)>,
}

impl Default for PerfWindow {
    fn default() -> Self {
        PerfWindow { view: View::Frames, paused: false, span_s: 5.0, details: false, frozen: None }
    }
}

fn percentile(sorted: &[f32], q: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f32 * q).round() as usize]
}

struct Summary {
    mean: f32,
    p50: f32,
    p99: f32,
    max: f32,
}

fn summarize(values: impl Iterator<Item = f32>) -> Option<Summary> {
    let mut v: Vec<f32> = values.filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f32::total_cmp);
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    Some(Summary { mean, p50: percentile(&v, 0.5), p99: percentile(&v, 0.99), max: *v.last().unwrap() })
}

/// How a series is drawn.
#[derive(Clone, Copy, PartialEq)]
enum Style {
    /// Mean line with a min–max band (for values around a level).
    Band,
    /// Mean line over an area filled up to the maximum (for costs).
    Area,
}

/// One plotted series: name, color, (time ms, value) samples, style.
type Series<'a> = (&'a str, Color32, Vec<(f64, f32)>, Style);

/// Per-column statistics of a series.
#[derive(Clone, Copy)]
struct Bucket {
    min: f32,
    max: f32,
    mean: f32,
}

/// Group samples into `n` equal time columns over `[now - span, now]`.
fn bucketize(samples: &[(f64, f32)], now_ms: f64, span_ms: f64, n: usize) -> Vec<Option<Bucket>> {
    let mut acc: Vec<(f32, f32, f64, u32)> = vec![(f32::INFINITY, f32::NEG_INFINITY, 0.0, 0); n];
    for (t, v) in samples {
        let age = now_ms - t;
        if !(0.0..=span_ms).contains(&age) || !v.is_finite() {
            continue;
        }
        let i = (((span_ms - age) / span_ms) * n as f64).floor().clamp(0.0, n as f64 - 1.0) as usize;
        let a = &mut acc[i];
        a.0 = a.0.min(*v);
        a.1 = a.1.max(*v);
        a.2 += *v as f64;
        a.3 += 1;
    }
    acc.into_iter().map(|(min, max, sum, count)| (count > 0).then(|| Bucket { min, max, mean: (sum / count as f64) as f32 })).collect()
}

/// A time-series plot with a grid, value labels and an optional target
/// line.  Dense data is drawn per pixel column (min, mean and max), so ten
/// seconds of a 250 Hz loop stay readable.
fn plot(ui: &mut Ui, height: f32, span_ms: f64, now_ms: f64, series: &[Series<'_>], unit: &str, target: Option<(f32, &str)>) {
    let p = palette();
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, metrics::corner(8), p.well);
    let plot =
        Rect::from_min_max(pos2(rect.left() + font::grown(46.0), rect.top() + font::grown(26.0)), pos2(rect.right() - 10.0, rect.bottom() - 10.0));
    let columns = ((plot.width() / 2.0).floor() as usize).max(8);
    let binned: Vec<Vec<Option<Bucket>>> = series.iter().map(|(_, _, s, _)| bucketize(s, now_ms, span_ms, columns)).collect();
    let max_v = binned.iter().flat_map(|b| b.iter().flatten().map(|b| b.max)).chain(target.map(|(t, _)| t * 1.25)).fold(0.0f32, f32::max).max(0.5);
    let top = nice_ceiling(max_v * 1.05);
    for k in 0..=4 {
        let v = top * k as f32 / 4.0;
        let y = plot.bottom() - plot.height() * k as f32 / 4.0;
        painter.line_segment([pos2(plot.left(), y), pos2(plot.right(), y)], Stroke::new(1.0, with_alpha(p.stroke, 0.7)));
        painter.text(
            pos2(plot.left() - 6.0, y),
            Align2::RIGHT_CENTER,
            format!("{}{unit}", widgets::trim_number(v)),
            font::regular(10.5),
            p.text_faint,
        );
    }
    let col_w = plot.width() / columns as f32;
    let x_of = |i: usize| plot.left() + (i as f32 + 0.5) * col_w;
    let y_of = |v: f32| plot.bottom() - (v / top).clamp(0.0, 1.02) * plot.height();
    for ((_, color, _, style), buckets) in series.iter().zip(&binned) {
        // Fill: band (min..max) or area (0..max), one quad per column pair.
        for i in 0..buckets.len().saturating_sub(1) {
            let (Some(a), Some(b)) = (buckets[i], buckets[i + 1]) else { continue };
            let (lo_a, lo_b) = match style {
                Style::Band => (a.min, b.min),
                Style::Area => (0.0, 0.0),
            };
            let quad = vec![pos2(x_of(i), y_of(a.max)), pos2(x_of(i + 1), y_of(b.max)), pos2(x_of(i + 1), y_of(lo_b)), pos2(x_of(i), y_of(lo_a))];
            painter.add(Shape::convex_polygon(quad, with_alpha(*color, if *style == Style::Band { 0.20 } else { 0.28 }), Stroke::NONE));
        }
        // Mean line, broken where there is no data.
        let mut run: Vec<egui::Pos2> = Vec::new();
        for (i, b) in buckets.iter().enumerate() {
            match b {
                Some(b) => run.push(pos2(x_of(i), y_of(b.mean))),
                None => {
                    if run.len() > 1 {
                        painter.add(Shape::line(std::mem::take(&mut run), Stroke::new(1.6, *color)));
                    }
                    run.clear();
                }
            }
        }
        if run.len() > 1 {
            painter.add(Shape::line(run, Stroke::new(1.6, *color)));
        }
    }
    let target_stroke = Stroke::new(1.0, with_alpha(p.text_dim, 0.8));
    if let Some((t, _)) = target {
        let y = y_of(t);
        painter.add(Shape::dashed_line(&[pos2(plot.left(), y), pos2(plot.right(), y)], target_stroke, 5.0, 4.0));
    }
    // Legend, with the target in it: next to its line it would cover data.
    let mut x = plot.left();
    for (name, color, _, style) in series {
        painter.circle_filled(pos2(x + 4.0, rect.top() + 13.0), 4.0, *color);
        let text = match style {
            Style::Band => format!("{name} (mean, min–max)"),
            Style::Area => format!("{name} (mean, max)"),
        };
        let g = painter.layout_no_wrap(text, font::regular(11.5), p.text_dim);
        let w = g.size().x;
        painter.galley(pos2(x + 12.0, rect.top() + 13.0 - g.size().y * 0.5), g, p.text_dim);
        x += w + 28.0;
    }
    if let Some((_, label)) = target {
        let y = rect.top() + 13.0;
        painter.add(Shape::dashed_line(&[pos2(x, y), pos2(x + 14.0, y)], target_stroke, 5.0, 4.0));
        painter.text(pos2(x + 20.0, y), Align2::LEFT_CENTER, label, font::regular(11.5), p.text_dim);
    }
    // Hover readout.
    if let Some(pos) = response.hover_pos() {
        if plot.contains(pos) {
            let i = (((pos.x - plot.left()) / col_w).floor() as usize).min(columns - 1);
            painter.line_segment([pos2(pos.x, plot.top()), pos2(pos.x, plot.bottom())], Stroke::new(1.0, p.stroke_hi));
            let mut lines = Vec::new();
            for ((name, _, _, _), buckets) in series.iter().zip(&binned) {
                if let Some(b) = buckets[i] {
                    lines.push(format!("{name}: {:.3}{unit} (min {:.3}, max {:.3})", b.mean, b.min, b.max));
                }
            }
            if !lines.is_empty() {
                let ago = span_ms * (1.0 - (i as f64 + 0.5) / columns as f64) / 1000.0;
                lines.push(format!("{ago:.1} s ago"));
                let g = painter.layout_no_wrap(lines.join("\n"), font::regular(11.5), p.text_strong);
                let r = Rect::from_min_size(pos + vec2(12.0, 8.0), g.size() + vec2(12.0, 8.0));
                let r = r.translate(vec2(
                    if r.right() > rect.right() { -r.width() - 24.0 } else { 0.0 },
                    if r.bottom() > rect.bottom() { rect.bottom() - r.bottom() } else { 0.0 },
                ));
                painter.rect(r, metrics::corner(6), p.surface_top, Stroke::new(1.0, p.stroke), egui::StrokeKind::Inside);
                painter.galley(r.min + vec2(6.0, 4.0), g, p.text_strong);
            }
        }
    }
}

fn nice_ceiling(v: f32) -> f32 {
    let exp = 10f32.powf(v.log10().floor());
    for m in [1.0, 2.0, 2.5, 5.0, 10.0] {
        if v <= m * exp {
            return m * exp;
        }
    }
    10.0 * exp
}

/// A left-aligned label in a column of fixed width.
fn fixed_label(ui: &mut Ui, width: f32, text: RichText) {
    ui.allocate_ui_with_layout(vec2(width, font::grown(18.0)), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_width(width);
        ui.add(egui::Label::new(text).truncate());
    });
}

/// One summary line: a label, then mean, p50, p99 and max.  Each "key value"
/// pair is a single piece of text, so where the line doesn't fit (a half-width
/// column) the label goes on its own line and the pairs wrap between them,
/// never inside one.
fn stat_row(ui: &mut Ui, label: &str, s: &Option<Summary>, unit: &str) {
    let label_w = font::grown(130.0);
    const GAP: f32 = 14.0;
    let p = palette();
    let Some(s) = s else {
        ui.horizontal(|ui| {
            fixed_label(ui, label_w, RichText::new(label).color(p.text_dim));
            ui.label(RichText::new("no samples yet").color(p.text_faint));
        });
        return;
    };
    let text = |font: egui::FontId, color: Color32| TextFormat { font_id: font, color, valign: egui::Align::Center, ..Default::default() };
    let pairs: Vec<Arc<Galley>> = [("mean", s.mean), ("p50", s.p50), ("p99", s.p99), ("max", s.max)]
        .into_iter()
        .map(|(k, v)| {
            let mut job = LayoutJob::default();
            job.append(k, 0.0, text(font::regular(11.5), p.text_faint));
            job.append(&format!("{v:.3} {unit}"), 5.0, text(font::mono(12.5), p.text_strong));
            ui.fonts(|f| f.layout_job(job))
        })
        .collect();
    let values_w = pairs.iter().map(|g| g.size().x).sum::<f32>() + GAP * (pairs.len() - 1) as f32;
    let values = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for g in pairs {
            ui.add(egui::Label::new(g));
        }
    };
    if ui.available_width() >= label_w + ui.spacing().item_spacing.x + values_w {
        ui.horizontal(|ui| {
            fixed_label(ui, label_w, RichText::new(label).color(p.text_dim));
            values(ui);
        });
    } else {
        ui.label(RichText::new(label).color(p.text_dim));
        ui.horizontal_wrapped(values);
    }
}

impl PerfWindow {
    pub fn show(&mut self, ui: &mut Ui, model: &Model, render: &Arc<Mutex<RenderStats>>, vr_view_open: bool, actions: &mut Vec<AppAction>) {
        egui::Frame::new().fill(palette().bg1).inner_margin(egui::Margin::symmetric(16, 8)).show(ui, |ui| self.bar(ui, model));
        // The graphs share the height of the window; scrolling is for small
        // windows and for the numbers.
        egui::ScrollArea::vertical().id_salt(self.view).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
                if !model.connected() {
                    widgets::empty_state(ui, icons::CHART_LINE, "The runtime isn't running", "Start it to see its timing.");
                } else if self.view == View::Frames {
                    let frames: Vec<RefreshTiming> = match &self.frozen {
                        Some((_, frames)) => frames.clone(),
                        None => model.live.frames.iter().copied().collect(),
                    };
                    frames::show(ui, model, &frames, self.span_s, self.details);
                } else {
                    self.runtime(ui, model, render, vr_view_open, actions);
                }
            });
        });
        if !self.paused {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// The bar above the graphs.
    fn bar(&mut self, ui: &mut Ui, model: &Model) {
        ui.horizontal(|ui| {
            widgets::segmented(ui, "perf-view", &mut self.view, &[(View::Frames, "Frames"), (View::Runtime, "Runtime")]);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::segmented(ui, "perf-span", &mut self.span_s, &[(2.0, "2 s"), (5.0, "5 s"), (10.0, "10 s"), (30.0, "30 s")]);
                ui.add_space(6.0);
                let (label, icon) = if self.paused { ("Resume", icons::PLAY) } else { ("Pause", icons::PAUSE) };
                if ui.add(widgets::Btn::secondary(label).icon(icon).small()).clicked() {
                    self.paused = !self.paused;
                    let now = || (model.timing.iter().copied().collect(), model.live.frames.iter().copied().collect());
                    self.frozen = self.paused.then(now);
                }
                if self.view == View::Frames {
                    let label = if self.details { "Fewer details" } else { "Details" };
                    if ui.add(widgets::Btn::ghost(label).small()).clicked() {
                        self.details = !self.details;
                    }
                }
            });
        });
    }

    fn runtime(&self, ui: &mut Ui, model: &Model, render: &Arc<Mutex<RenderStats>>, vr_view_open: bool, actions: &mut Vec<AppAction>) {
        let p = palette();
        let samples: Vec<openvrx_ipc::TimingSample> = match &self.frozen {
            Some((samples, _)) => samples.clone(),
            None => model.timing.iter().copied().collect(),
        };
        let now_ms = samples.last().map(|s| s.at_ms).unwrap_or(0.0);
        let span_ms = self.span_s as f64 * 1000.0;
        let window: Vec<_> = samples.iter().filter(|s| now_ms - s.at_ms <= span_ms).collect();

        ui.label(RichText::new("Runtime loop").font(font::semibold(14.5)).color(p.text_strong));
        let rate =
            if window.len() > 1 { (window.len() - 1) as f64 / ((window.last().unwrap().at_ms - window[0].at_ms) / 1000.0).max(1e-6) } else { 0.0 };
        ui.label(RichText::new(format!("The runtime's housekeeping loop · {rate:.0} iterations per second")).color(p.text_dim));
        ui.add_space(4.0);
        // The loop's design interval (the daemon is built from the same
        // workspace); `RuntimeInfo::housekeeping_hz` is a measurement,
        // so it would just sit on top of the data.
        let target_ms = openvrx_core::runtime::HOUSEKEEPING_INTERVAL.as_secs_f32() * 1000.0;
        let target_label = format!("target {} ms", widgets::trim_number(target_ms));
        plot(
            ui,
            190.0,
            span_ms,
            now_ms,
            &[
                ("Interval", p.accent, window.iter().map(|s| (s.at_ms, s.interval_ms)).collect(), Style::Band),
                ("Work", p.warn, window.iter().map(|s| (s.at_ms, s.work_ms)).collect(), Style::Area),
            ],
            " ms",
            Some((target_ms, target_label.as_str())),
        );
        stat_row(ui, "Interval", &summarize(window.iter().map(|s| s.interval_ms)), "ms");
        stat_row(ui, "Work", &summarize(window.iter().map(|s| s.work_ms)), "ms");
        ui.add_space(14.0);

        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            ui.label(RichText::new("Pose updates").font(font::semibold(14.5)).color(p.text_strong));
            let mut devices: Vec<_> = model.devices.iter().collect();
            devices.sort_by_key(|d| device_order(d));
            let max = model.history.values().map(|h| h.pose_rate_hz).fold(1.0f32, f32::max);
            for d in devices {
                let rate = model.history.get(&d.descriptor.id.0).map(|h| h.pose_rate_hz).unwrap_or(0.0);
                ui.horizontal(|ui| {
                    fixed_label(ui, 150.0, RichText::new(display_name(d)).color(p.text));
                    let (r, _) = ui.allocate_exact_size(vec2((ui.available_width() - font::grown(70.0)).max(20.0), 8.0), Sense::hover());
                    widgets::paint_meter(ui.painter(), r, rate / max, p.accent);
                    ui.label(RichText::new(format!("{rate:.0} Hz")).font(font::mono(12.0)).color(p.text_strong));
                });
            }

            let ui = &mut cols[1];
            ui.label(RichText::new("IPC round trip").font(font::semibold(14.5)).color(p.text_strong));
            let rtt: Vec<f32> = model.rtt_ms.iter().copied().collect();
            let s = summarize(rtt.iter().copied());
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::hover());
            ui.painter().rect_filled(r, metrics::corner(8), p.well);
            let top = s.as_ref().map(|s| s.max * 1.2).unwrap_or(1.0).max(0.5);
            widgets::paint_series(ui.painter(), r.shrink(6.0), &rtt, (0.0, top), p.info, true);
            stat_row(ui, "GetDevices", &s, "ms");
            ui.add_space(10.0);

            ui.label(RichText::new("VR View rendering").font(font::semibold(14.5)).color(p.text_strong));
            let stats = render.lock().map(|s| s.clone()).unwrap_or_default();
            if !vr_view_open {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Open the VR View to measure rendering.").color(p.text_dim));
                    if ui.add(widgets::Btn::secondary("Open VR View").small()).clicked() {
                        actions.push(AppAction::Open(WindowKind::VrView));
                    }
                });
            } else {
                stat_row(ui, "CPU (GL submit)", &summarize(stats.cpu_ms.iter().copied()), "ms");
                if stats.gpu_timing {
                    stat_row(ui, "GPU", &summarize(stats.gpu_ms.iter().copied()), "ms");
                } else {
                    ui.label(RichText::new("GPU timer queries aren't available on this driver.").color(p.text_faint));
                }
                ui.label(RichText::new(format!("{} triangles, {} draw calls per view", stats.triangles, stats.draw_calls)).color(p.text_dim));
                if let Some(missing) = stats.missing_models.text() {
                    // A column would stretch the lines to its width.
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| ui.label(RichText::new(missing).color(p.text_dim)));
                }
            }
            if !stats.gl_info.is_empty() {
                ui.add(egui::Label::new(RichText::new(&stats.gl_info).font(font::regular(11.5)).color(p.text_faint)).wrap());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Conn;
    use crate::render::MissingModels;

    /// The VR View itself doesn't write over its picture.
    #[test]
    fn models_that_the_vr_view_misses_are_named_with_its_numbers() {
        let ctx = egui::Context::default();
        openvrx_brand::theme::install_fonts(&ctx);
        let mut window = PerfWindow { view: View::Runtime, ..PerfWindow::default() };
        let mut model = Model::default();
        model.conn = Conn::Connected;
        let missing_models = MissingModels { replaced: vec!["a_headset".into()], not_drawn: Vec::new() };
        let stats = Arc::new(Mutex::new(RenderStats { missing_models, ..RenderStats::default() }));
        for vr_view_open in [true, false] {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1100.0, 900.0))), ..Default::default() };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| window.show(ui, &model, &stats, vr_view_open, &mut Vec::new()));
            });
            let names = |shape: &Shape| matches!(shape, Shape::Text(text) if text.galley.text() == "Models not found, shown with SteamVR's generic ones: a_headset");
            assert_eq!(output.shapes.iter().any(|shape| names(&shape.shape)), vr_view_open);
        }
    }
}
