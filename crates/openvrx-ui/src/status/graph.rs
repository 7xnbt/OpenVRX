//! The performance graph docked in the status window: the application's
//! frames, or how regularly the runtime's loop runs.

use std::time::Duration;

use egui::text::{LayoutJob, TextFormat};
use egui::{pos2, Align2, Color32, CornerRadius, Id, Painter, Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType};
use openvrx_brand::theme::{font, palette, with_alpha};
use openvrx_core::runtime::HOUSEKEEPING_INTERVAL;

use super::StatusCtx;
use crate::app::{AppAction, RuntimeView, WindowKind};
use crate::model::Model;
use crate::skin::Ink;

/// Time the graph shows.
const SPAN_MS: f64 = 5000.0;
/// Width of a bar.
const BAR: f32 = 2.0;

/// The values per column of the graph.
#[derive(Debug, Clone, PartialEq)]
struct Columns {
    /// The longest time in each column, in milliseconds; none where there
    /// are no samples.
    columns: Vec<Option<f32>>,
    /// Mean and longest time on the graph.
    mean_ms: f32,
    max_ms: f32,
    /// Samples per second.
    rate: f32,
}

impl Columns {
    /// Of samples (when, how long) in milliseconds, the newest first.
    fn new(samples: impl Iterator<Item = (f64, f32)>, columns: usize) -> Option<Columns> {
        let mut graph = Columns { columns: vec![None; columns.max(1)], mean_ms: 0.0, max_ms: 0.0, rate: 0.0 };
        let (mut end, mut sum, mut count, mut length) = (None, 0.0, 0, 0.0);
        for (at, ms) in samples.filter(|(_, ms)| ms.is_finite()) {
            let age = *end.get_or_insert(at) - at;
            if !(0.0..SPAN_MS).contains(&age) {
                break;
            }
            let column = graph.columns.len() - 1 - (age / SPAN_MS * graph.columns.len() as f64) as usize;
            let longest = graph.columns[column].get_or_insert(0.0);
            *longest = longest.max(ms);
            graph.max_ms = graph.max_ms.max(ms);
            sum += ms;
            count += 1;
            length = age;
        }
        graph.mean_ms = sum / count.max(1) as f32;
        if length > 0.0 {
            graph.rate = (f64::from(count - 1) * 1000.0 / length) as f32;
        }
        (count > 0).then_some(graph)
    }
}

/// What the graph is about.
struct Graph {
    name: &'static str,
    /// A longer time than this is late, in milliseconds.
    target: f32,
    /// What its samples are counted in.
    unit: &'static str,
    columns: Columns,
}

impl Graph {
    /// The frames of the application, or without one the runtime's loop.
    fn of(model: &Model, columns: usize) -> Option<Graph> {
        let live = &model.live;
        let hz = live.compositor.as_ref().map_or(0.0, |c| c.refresh_hz);
        if hz > 0.0 && live.frames.back().is_some_and(|f| f.session != 0) {
            // The application works on the next frame with the CPU while the
            // GPU draws the last, so the slower of them counts.
            let frames = live.frames.iter().rev().filter(|f| f.session != 0 && f.fresh);
            let times = frames.map(|f| (f.at_ms, f.app_cpu_ms.max(f.app_gpu_ms)));
            let columns = Columns::new(times, columns)?;
            return Some(Graph { name: "Frame", target: 1000.0 / hz, unit: "fps", columns });
        }
        let columns = Columns::new(model.timing.iter().rev().map(|s| (s.at_ms, s.interval_ms)), columns)?;
        Some(Graph { name: "Runtime loop", target: HOUSEKEEPING_INTERVAL.as_secs_f32() * 1000.0, unit: "Hz", columns })
    }

    /// The color of a time.
    fn tone(&self, ms: f32) -> Color32 {
        let p = palette();
        // The loop's timer is never exact, a frame's budget is.
        let late = if self.unit == "fps" { 1.0 } else { 1.5 };
        match ms / self.target {
            x if x <= late => p.ok,
            x if x < late + 1.0 => p.warn,
            _ => p.bad,
        }
    }
}

/// The graph; a click opens the performance window.
pub fn show(ui: &mut Ui, sc: &mut StatusCtx<'_>, plot: Rect, text: Rect, ink: Ink) {
    let response = ui.interact(plot.union(text), Id::new("status-graph"), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Performance graph"));
    if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        sc.actions.push(AppAction::Open(WindowKind::Performance));
    }
    let columns = (plot.shrink(1.0).width() / BAR) as usize;
    let graph = Graph::of(sc.model, columns).filter(|_| sc.view == RuntimeView::Running);
    paint(ui.painter(), plot, graph.as_ref(), ink);

    if let Some(graph) = graph {
        let y = text.center().y - 1.0;
        let small = font::regular(12.0);
        let Columns { mean_ms, max_ms, rate, .. } = graph.columns;
        let mut job = LayoutJob::default();
        let format = |color: Color32| TextFormat::simple(small.clone(), color);
        job.append(graph.name, 0.0, format(ink.dim));
        job.append(&format!("{mean_ms:.1}"), 6.0, format(ink.readable(graph.tone(mean_ms))));
        job.append(&format!(" ms ({rate:.0} {})", graph.unit), 0.0, format(ink.dim));
        let label = ui.fonts(|f| f.layout_job(job));
        let painter = ui.painter();
        painter.galley(pos2(text.left(), y - label.size().y * 0.5), label, ink.dim);
        painter.text(pos2(text.right(), y), Align2::RIGHT_CENTER, format!("max {max_ms:.1} ms"), small, ink.dim);
    }
    ui.ctx().request_repaint_after(Duration::from_millis(100));
}

/// An empty graph, to show where it goes.
pub fn paint_empty(painter: &Painter, plot: Rect, ink: Ink) {
    paint(painter, plot, None, ink);
}

/// Bars up to the first line are on time.
fn paint(painter: &Painter, plot: Rect, graph: Option<&Graph>, ink: Ink) {
    painter.rect_filled(plot, CornerRadius::ZERO, with_alpha(ink.text, 0.06));
    let inner = plot.shrink(1.0);
    if let Some(graph) = graph {
        for (i, ms) in graph.columns.columns.iter().enumerate() {
            let Some(ms) = ms else { continue };
            let h = (ms / (graph.target * 3.0)).min(1.0) * inner.height();
            let x = inner.left() + i as f32 * BAR;
            let bar = Rect::from_min_max(pos2(x, inner.bottom() - h), pos2(x + BAR, inner.bottom()));
            painter.rect_filled(bar, CornerRadius::ZERO, with_alpha(graph.tone(*ms), 0.75));
        }
    }
    let line = Stroke::new(1.0, with_alpha(ink.text, 0.3));
    for third in [1.0, 2.0] {
        painter.hline(plot.x_range(), (plot.bottom() - plot.height() * third / 3.0).round(), line);
    }
    painter.rect_stroke(plot, CornerRadius::ZERO, line, StrokeKind::Inside);
}

#[cfg(test)]
mod tests {
    use openvrx_ipc::status::{CompositorStatus, RefreshTiming};
    use openvrx_ipc::TimingSample;

    use super::*;

    #[test]
    fn the_graph_keeps_the_longest_time_of_each_column() {
        let samples = [(0.0, 90.0), (5000.0, 4.0), (7000.0, 12.0), (7001.0, 5.0), (9999.0, 4.0)];
        let graph = Columns::new(samples.into_iter().rev(), 5).unwrap();
        // Five columns of a second each, ending at the newest sample; the
        // first sample is too old.
        assert_eq!(graph.columns, [Some(4.0), None, Some(12.0), None, Some(4.0)]);
        assert_eq!(graph.max_ms, 12.0);
        assert_eq!(Columns::new([].into_iter(), 5), None);
    }

    #[test]
    fn an_application_counts_more_than_the_runtimes_loop() {
        let mut model = Model::default();
        model.timing.extend((0..100).map(|i| TimingSample { seq: i, at_ms: i as f64 * 4.0, interval_ms: 4.0, work_ms: 0.1 }));
        assert_eq!(Graph::of(&model, 10).map(|g| g.name), Some("Runtime loop"));
        let drawn = RefreshTiming { session: 1, app_cpu_ms: 3.0, app_gpu_ms: 8.0, ..Default::default() };
        let frame = |i: u64| RefreshTiming { seq: i, at_ms: i as f64 * 10.0, fresh: i % 2 == 0, ..drawn };
        model.live.frames.extend((0..101).map(frame));
        model.live.compositor = Some(CompositorStatus { refresh_hz: 100.0, ..Default::default() });
        let graph = Graph::of(&model, 10).unwrap();
        assert_eq!((graph.name, graph.target, graph.columns.mean_ms), ("Frame", 10.0, 8.0));
        assert!((graph.columns.rate - 50.0).abs() < 0.1, "every other refresh: {}", graph.columns.rate);
        // Without an application it is about the runtime again.
        model.live.frames.push_back(RefreshTiming { seq: 101, at_ms: 1010.0, ..Default::default() });
        assert_eq!(Graph::of(&model, 10).map(|g| g.name), Some("Runtime loop"));
    }
}
