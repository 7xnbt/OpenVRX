//! Frame timing: what the application and the compositor needed for every
//! refresh of the headset, and which of them got no new frame.

use egui::{pos2, vec2, Align2, Color32, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui};
use openvrx_brand::theme::{font, palette, with_alpha, Tone};
use openvrx_brand::{icons, metrics, widgets};
use openvrx_ipc::status::RefreshTiming;

use crate::live::{FrameSummary, Spread, Verdict};
use crate::model::Model;

/// Width of the column with the names of the colors and the numbers.
const LEGEND: f32 = 126.0;
/// Height of the strip that tells what was shown.
const STRIP: f32 = 6.0;
/// A graph is never lower than this.
const LOWEST: f32 = 110.0;

/// The refreshes of the last `span_s` seconds.
pub fn recent(frames: &[RefreshTiming], span_s: f32) -> &[RefreshTiming] {
    let Some(last) = frames.last() else { return &[] };
    let from = frames.partition_point(|f| last.at_ms - f.at_ms > f64::from(span_s) * 1000.0);
    &frames[from..]
}

/// What one column of a graph shows: the slowest of its refreshes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Bar {
    app: f32,
    compositor: f32,
    /// The worst thing that happened.
    verdict: Option<Verdict>,
}

fn rank(verdict: Option<Verdict>) -> u8 {
    match verdict {
        None => 0,
        Some(Verdict::NoApplication) => 1,
        Some(Verdict::Fresh) => 2,
        Some(Verdict::Repeated) => 3,
        Some(Verdict::Missed) => 4,
    }
}

/// Which half of a frame's work a graph is about.
#[derive(Clone, Copy, PartialEq)]
enum Half {
    Cpu,
    Gpu,
}

impl Half {
    fn times(self, refresh: &RefreshTiming) -> (f32, f32) {
        let (app, compositor) = match self {
            Half::Cpu => (refresh.app_cpu_ms, refresh.compositor_cpu_ms),
            Half::Gpu => (refresh.app_gpu_ms, refresh.compositor_gpu_ms),
        };
        // An old frame shown again cost the application nothing.
        (if refresh.session != 0 && refresh.fresh { app } else { 0.0 }, compositor)
    }
}

/// `count` columns over the `span_ms` before the newest refresh.
fn bars(frames: &[RefreshTiming], half: Half, span_ms: f64, count: usize) -> Vec<Bar> {
    let mut bars = vec![Bar::default(); count.max(1)];
    let Some(last) = frames.last() else { return bars };
    for frame in frames {
        let age = last.at_ms - frame.at_ms;
        if !(0.0..=span_ms).contains(&age) {
            continue;
        }
        let column = (((span_ms - age) / span_ms) * count as f64).min(count as f64 - 1.0) as usize;
        let bar = &mut bars[column];
        let (app, compositor) = half.times(frame);
        if app + compositor > bar.app + bar.compositor {
            (bar.app, bar.compositor) = (app, compositor);
        }
        let verdict = Some(Verdict::of(frame));
        if rank(verdict) > rank(bar.verdict) {
            bar.verdict = verdict;
        }
    }
    bars
}

fn verdict_color(verdict: Verdict) -> Color32 {
    let p = palette();
    match verdict {
        Verdict::Fresh => with_alpha(p.ok, 0.55),
        Verdict::Repeated => p.warn,
        Verdict::Missed => p.bad,
        Verdict::NoApplication => with_alpha(p.text_faint, 0.35),
    }
}

/// Both graphs, with the numbers beside them.  `details` adds the numbers of
/// single parts.
pub fn show(ui: &mut Ui, model: &Model, frames: &[RefreshTiming], span_s: f32, details: bool) {
    let frames = recent(frames, span_s);
    if frames.is_empty() {
        let why = match &model.live.compositor {
            None => "The runtime hasn't said anything about its compositor yet.",
            Some(status) => status.problem.as_deref().unwrap_or("The compositor isn't sending a picture at the moment."),
        };
        widgets::empty_state(ui, icons::CHART_BAR, "No frames yet", why);
        return;
    }
    let hz = model.live.compositor.as_ref().map_or(0.0, |c| c.refresh_hz);
    let budget = (hz > 0.0).then(|| 1000.0 / hz);
    let summary = FrameSummary::of(frames);
    headline(ui, model, &summary, hz);
    let numbers = if details { font::grown(96.0) } else { 0.0 };
    let height = ((ui.available_height() - numbers - 12.0) / 2.0).max(LOWEST);
    let halves = [(Half::Cpu, "CPU", summary.app_cpu, summary.compositor_cpu), (Half::Gpu, "GPU", summary.app_gpu, summary.compositor_gpu)];
    for (half, title, app, compositor) in halves {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let legend = font::grown(LEGEND);
            graph(ui, vec2((ui.available_width() - legend - 10.0).max(120.0), height), frames, half, span_s, budget);
            let (rect, _) = ui.allocate_exact_size(vec2(legend, height), Sense::hover());
            legend_of(ui, rect, title, app, compositor, budget);
        });
    }
    if details {
        numbers_of(ui, &summary);
    }
}

/// What the numbers come down to, in a line.
fn headline(ui: &mut Ui, model: &Model, summary: &FrameSummary, hz: f32) {
    let p = palette();
    ui.horizontal_wrapped(|ui| {
        let name = model.live.scene().map(|s| if s.name.is_empty() { s.app_key.as_str() } else { s.name.as_str() });
        ui.label(RichText::new(name.unwrap_or("No application")).font(font::semibold(13.5)).color(p.text_strong));
        let mut parts = vec![format!("{:.0} fps", summary.fps)];
        if hz > 0.0 {
            parts.push(format!("display {hz:.0} Hz"));
        }
        ui.label(RichText::new(parts.join(" · ")).color(p.text_dim));
        if let Some(share) = summary.fresh_share() {
            let tone = match share {
                s if s > 0.98 => Tone::Ok,
                s if s > 0.8 => Tone::Warn,
                _ => Tone::Bad,
            };
            widgets::pill(ui, &format!("{:.0}% of refreshes had a new frame", share * 100.0), tone);
        }
        if summary.missed > 0 {
            widgets::pill(ui, &format!("{} refreshes without a new picture", summary.missed), Tone::Bad);
        }
        if summary.mistimed > 0 {
            widgets::pill(ui, &wrong_refresh(summary.mistimed), Tone::Bad);
        }
    });
}

/// What the user reads about pictures that came at another refresh than theirs.
fn wrong_refresh(count: u32) -> String {
    match count {
        1 => "1 picture shown at the wrong refresh".to_owned(),
        _ => format!("{count} pictures shown at the wrong refresh"),
    }
}

/// Round up to a number that divides well.
fn top_of(highest: f32) -> f32 {
    [4.0, 8.0, 12.0, 16.0, 20.0, 24.0, 32.0, 40.0, 60.0, 80.0, 100.0].into_iter().find(|top| highest <= *top).unwrap_or(200.0)
}

fn graph(ui: &mut Ui, size: egui::Vec2, frames: &[RefreshTiming], half: Half, span_s: f32, budget: Option<f32>) {
    let p = palette();
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, metrics::corner(8), p.well);
    let left = font::grown(44.0);
    let plot = Rect::from_min_max(rect.min + vec2(left, 10.0), rect.max - vec2(10.0, 10.0 + STRIP + 3.0));
    let span_ms = f64::from(span_s) * 1000.0;
    // Columns are three points wide, unless that is more than one for each
    // refresh: then some would stay empty.
    let refreshes = budget.map_or(frames.len(), |budget| (span_ms / f64::from(budget)) as usize);
    let columns = ((plot.width() / 3.0) as usize).min(refreshes).max(8);
    let bars = bars(frames, half, span_ms, columns);
    let highest = bars.iter().map(|b| b.app + b.compositor).chain(budget.map(|b| b * 1.3)).fold(1.0, f32::max);
    // One hitch shouldn't flatten everything else.
    let top = top_of(highest.min(budget.map_or(highest, |b| b * 4.0)));
    for k in 0..=2 {
        let value = top * k as f32 / 2.0;
        let y = plot.bottom() - plot.height() * k as f32 / 2.0;
        painter.hline(plot.x_range(), y, Stroke::new(1.0, with_alpha(p.stroke, 0.7)));
        let text = format!("{} ms", widgets::trim_number(value));
        painter.text(pos2(plot.left() - 5.0, y), Align2::RIGHT_CENTER, text, font::regular(10.5), p.text_faint);
    }
    let width = plot.width() / columns as f32;
    let gap = if width > 3.0 { 1.0 } else { 0.0 };
    let y = |ms: f32| plot.bottom() - (ms / top).min(1.0) * plot.height();
    for (i, bar) in bars.iter().enumerate() {
        let x = plot.left() + i as f32 * width;
        let Some(verdict) = bar.verdict else { continue };
        let column = |from: f32, to: f32| Rect::from_min_max(pos2(x, y(to)), pos2(x + width - gap, y(from)));
        painter.rect_filled(column(0.0, bar.app), 0, p.accent);
        painter.rect_filled(column(bar.app, bar.app + bar.compositor), 0, p.info);
        let strip = Rect::from_min_size(pos2(x, plot.bottom() + 3.0), vec2(width - gap, STRIP));
        painter.rect_filled(strip, 0, verdict_color(verdict));
    }
    if let Some(budget) = budget {
        let line = [pos2(plot.left(), y(budget)), pos2(plot.right(), y(budget))];
        painter.add(Shape::dashed_line(&line, Stroke::new(1.0, p.text_dim), 5.0, 4.0));
    }
    let Some(pointer) = response.hover_pos().filter(|at| plot.expand2(vec2(0.0, STRIP + 4.0)).contains(*at)) else { return };
    let bar = bars[(((pointer.x - plot.left()) / width) as usize).min(columns - 1)];
    let Some(verdict) = bar.verdict else { return };
    painter.vline(pointer.x, plot.y_range(), Stroke::new(1.0, p.stroke_hi));
    let shown = match verdict {
        Verdict::Fresh => "New frame",
        Verdict::Repeated => "Last frame shown again",
        Verdict::NoApplication => "No application",
        Verdict::Missed => "No new picture from the compositor",
    };
    response.on_hover_text_at_pointer(format!("{shown}\nApplication {:.1} ms\nCompositor {:.1} ms", bar.app, bar.compositor));
}

fn legend_of(ui: &Ui, rect: Rect, title: &str, app: Option<Spread>, compositor: Option<Spread>, budget: Option<f32>) {
    let p = palette();
    let painter = ui.painter_at(rect);
    let line = font::grown(15.0);
    let mut y = rect.top() + 1.0;
    painter.text(pos2(rect.left(), y), Align2::LEFT_TOP, title, font::semibold(13.5), p.text_strong);
    y += line + 5.0;
    for (color, name, spread) in [(p.accent, "Application", app), (p.info, "Compositor", compositor)] {
        let square = Rect::from_min_size(pos2(rect.left(), y + line * 0.5 - 4.0), vec2(8.0, 8.0));
        painter.rect(square, 2, color, Stroke::NONE, StrokeKind::Inside);
        painter.text(pos2(rect.left() + 13.0, y), Align2::LEFT_TOP, name, font::regular(12.0), p.text_dim);
        y += line;
        let value = spread.map_or_else(|| "–".to_owned(), |s| format!("{:.1} ms, 1% over {:.1}", s.median, s.p99));
        painter.text(pos2(rect.left() + 13.0, y), Align2::LEFT_TOP, value, font::regular(11.0), p.text);
        y += line + 2.0;
    }
    // Left out where large text leaves no room; the line is in the graph, too.
    if let Some(budget) = budget.filter(|_| y + line <= rect.bottom() + 1.0) {
        let dashes = [pos2(rect.left(), y + line * 0.5), pos2(rect.left() + 10.0, y + line * 0.5)];
        painter.add(Shape::dashed_line(&dashes, Stroke::new(1.0, p.text_dim), 3.0, 2.0));
        painter.text(pos2(rect.left() + 13.0, y), Align2::LEFT_TOP, format!("Budget {budget:.1} ms"), font::regular(12.0), p.text_dim);
    }
}

fn numbers_of(ui: &mut Ui, summary: &FrameSummary) {
    let p = palette();
    let without = summary.refreshes - summary.fresh - summary.repeated - summary.missed;
    let counts = [
        (Verdict::Fresh, "New frames", summary.fresh),
        (Verdict::Repeated, "Shown again", summary.repeated),
        (Verdict::Missed, "No new picture", summary.missed),
        (Verdict::NoApplication, "Without an application", without),
    ];
    ui.horizontal_wrapped(|ui| {
        for (verdict, name, count) in counts {
            let (square, _) = ui.allocate_exact_size(vec2(9.0, 9.0), Sense::hover());
            ui.painter().rect_filled(square, 2, verdict_color(verdict));
            ui.label(RichText::new(format!("{name}: {count}")).color(p.text));
            ui.add_space(6.0);
        }
        ui.label(RichText::new(format!("of {} refreshes", summary.refreshes)).color(p.text_dim));
    });
    let Some(age) = summary.pose_age else { return };
    let text = format!("From reading the head's position to the light of the frame: {:.1} ms, 1% over {:.1} ms", age.median, age.p99);
    ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
    let text = "Application: its CPU time from being let go until it handed the frame over, and its GPU time after that.";
    ui.add(egui::Label::new(RichText::new(text).font(font::regular(12.0)).color(p.text_dim)).wrap());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(i: u64, fresh: bool) -> RefreshTiming {
        RefreshTiming {
            seq: i,
            at_ms: i as f64 * 10.0,
            session: 1,
            fresh,
            app_cpu_ms: 5.0,
            compositor_cpu_ms: 1.0,
            app_gpu_ms: 8.0,
            ..RefreshTiming::default()
        }
    }

    #[test]
    fn only_the_chosen_seconds_are_shown() {
        let frames: Vec<_> = (0..1000).map(|i| frame(i, true)).collect();
        assert_eq!(recent(&frames, 5.0).len(), 501);
        assert_eq!(recent(&frames, 60.0).len(), 1000);
        assert!(recent(&[], 5.0).is_empty());
    }

    #[test]
    fn a_column_shows_its_slowest_refresh_and_the_worst_that_happened() {
        let mut frames: Vec<_> = (0..=100).map(|i| frame(i, true)).collect();
        frames[12].app_cpu_ms = 30.0;
        frames[15].fresh = false;
        frames[95].missed = 1;
        let bars = bars(&frames, Half::Cpu, 1000.0, 10);
        assert_eq!((bars[1].app, bars[1].compositor), (30.0, 1.0));
        assert_eq!(bars[1].verdict, Some(Verdict::Repeated));
        assert_eq!(bars[9].verdict, Some(Verdict::Missed));
        assert_eq!(bars[4], Bar { app: 5.0, compositor: 1.0, verdict: Some(Verdict::Fresh) });
    }

    #[test]
    fn pictures_at_the_wrong_refresh_are_told() {
        assert_eq!(wrong_refresh(1), "1 picture shown at the wrong refresh");
        assert_eq!(wrong_refresh(90), "90 pictures shown at the wrong refresh");
    }

    #[test]
    fn a_repeated_frame_costs_the_application_nothing() {
        assert_eq!(Half::Cpu.times(&frame(0, false)), (0.0, 1.0));
        assert_eq!(Half::Gpu.times(&frame(0, true)), (8.0, 0.0));
    }
}
