//! Meters, rings, spinners, statistics and charts.

use egui::epaint::Mesh;
use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, Ui, Vec2};

use super::baseline;
use crate::elements::Element;
use crate::motion::{self, easing};
use crate::styled;
use crate::theme::{font, palette, with_alpha};

/// A label above a large value with an optional unit.
pub fn stat(ui: &mut Ui, label: &str, value: &str, unit: &str, color: Color32) -> Response {
    let p = palette();
    let gap = if unit.is_empty() { 0.0 } else { 5.0 };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        // Never wrap: a stat squeezed into a narrow cell should overflow,
        // not break "Latency" into "Latenc / y".
        ui.add(egui::Label::new(RichText::new(label).font(font::semibold(12.0)).color(p.text_dim)).extend());
        let value = ui.painter().layout_no_wrap(value.to_owned(), font::display(26.0), color);
        let unit = ui.painter().layout_no_wrap(unit.to_owned(), font::regular(13.0), p.text_dim);
        let (rect, _) = ui.allocate_exact_size(vec2(value.size().x + gap + unit.size().x, value.size().y), Sense::hover());
        // In one text layout, the small unit would hang below the line the
        // value stands on.
        let unit_at = rect.min + vec2(value.size().x + gap, baseline(&value) - baseline(&unit));
        ui.painter().galley(rect.min, value, color);
        ui.painter().galley(unit_at, unit, p.text_dim);
    })
    .response
}

/// Horizontal progress meter with an animated fill.
pub fn meter(ui: &mut Ui, fraction: f32, color: Color32, size: Vec2) -> Response {
    let size = vec2(size.x, styled::of(Element::Meter).size(size.y).round().max(1.0));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let f = motion::value(ui.ctx(), resp.id, fraction.clamp(0.0, 1.0), motion::SLOW, easing::out_cubic);
    if ui.is_rect_visible(rect) {
        paint_meter(ui.painter(), rect, f, color);
    }
    resp
}

/// Paint a meter without allocating space.
pub fn paint_meter(painter: &Painter, rect: Rect, fraction: f32, color: Color32) {
    let p = palette();
    let s = styled::of(Element::Meter);
    let cr = s.pill(rect.height());
    painter.rect_filled(rect, cr, s.fill(p.surface_top));
    if fraction > 0.0 {
        let w = (rect.width() * fraction.clamp(0.0, 1.0)).max(rect.height());
        painter.rect_filled(Rect::from_min_size(rect.min, vec2(w, rect.height())), cr, color);
    }
}

/// A circular progress ring starting at 12 o'clock.
pub fn paint_ring(painter: &Painter, center: Pos2, radius: f32, width: f32, fraction: f32, color: Color32, track: Color32) {
    painter.circle_stroke(center, radius, Stroke::new(width, track));
    let f = fraction.clamp(0.0, 1.0);
    if f <= 0.001 {
        return;
    }
    let n = ((72.0 * f).ceil() as usize).max(2);
    let start = -std::f32::consts::FRAC_PI_2;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = start + std::f32::consts::TAU * f * i as f32 / n as f32;
            center + radius * vec2(a.cos(), a.sin())
        })
        .collect();
    painter.circle_filled(pts[0], width * 0.5, color);
    painter.circle_filled(pts[n], width * 0.5, color);
    painter.add(Shape::line(pts, Stroke::new(width, color)));
}

/// A rotating arc, for indeterminate progress.
pub fn spinner(ui: &mut Ui, size: f32) -> Response {
    let s = styled::of(Element::Spinner);
    let size = s.size(size).round();
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = palette();
        // Without motion it stands still, a third of the way round.
        let t = if s.animated() { motion::time(ui.ctx()) * s.speed() } else { 0.0 };
        let c = rect.center();
        let r = size * 0.5 - 2.0;
        ui.painter().circle_stroke(c, r, Stroke::new(2.0, s.fill(p.surface_top)));
        let start = t * 4.4;
        let len = 1.3 + 0.8 * (t * 1.9).sin();
        let n = 24;
        let pts: Vec<Pos2> = (0..=n).map(|i| c + r * Vec2::angled(start + len * i as f32 / n as f32)).collect();
        ui.painter().add(Shape::line(pts, Stroke::new(2.0, s.accent(p.accent))));
        if s.animated() {
            ui.ctx().request_repaint();
        }
    }
    resp
}

/// One line of a [`plot`].
pub struct Series<'a> {
    /// Values at even steps, oldest first; `NaN` where there is none.
    pub values: &'a [f32],
    /// Line color.
    pub color: Color32,
}

/// A small chart: recessed well, grid lines with labels, one or more lines;
/// the first series gets a soft area fill.
pub fn plot(ui: &mut Ui, series: &[Series<'_>], range: (f32, f32), size: Vec2, unit: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let p = palette();
    let s = styled::of(Element::Chart);
    let painter = ui.painter();
    painter.rect_filled(rect, s.corner(10), s.fill(p.well));
    let (lo, hi) = if (range.1 - range.0).abs() < 1e-6 { (range.0 - 1.0, range.1 + 1.0) } else { range };
    // The labels have a column of their own, so no line crosses them.  Its
    // minimum width keeps the time axes of stacked charts in line.
    let labels = [0.0, 0.5, 1.0].map(|t| {
        let text = format!("{}{}", trim_number(lo + (hi - lo) * t), unit);
        (t, painter.layout_no_wrap(text, font::regular(s.text_size(10.5)), s.text(p.text_faint)))
    });
    let label_w = labels.iter().map(|(_, g)| g.size().x).fold(font::grown(30.0), f32::max);
    let inner = Rect::from_min_max(rect.min + vec2(10.0, 12.0), rect.max - vec2(label_w + 18.0, 12.0));
    for (t, label) in labels {
        let y = inner.bottom() - t * inner.height();
        painter.line_segment([pos2(inner.left(), y), pos2(inner.right(), y)], Stroke::new(1.0, with_alpha(p.stroke, 0.9)));
        painter.galley(pos2(rect.right() - 10.0 - label.size().x, y - label.size().y * 0.5), label, s.text(p.text_faint));
    }
    for (k, s) in series.iter().enumerate() {
        paint_series(painter, inner, s.values, (lo, hi), s.color, k == 0);
    }
    resp
}

/// Paint a line (and optional area fill) into `rect`.  Values that aren't
/// numbers leave a gap.
pub fn paint_series(painter: &Painter, rect: Rect, values: &[f32], range: (f32, f32), color: Color32, fill: bool) {
    let (lo, hi) = range;
    let last = values.len().saturating_sub(1).max(1) as f32;
    let at = |i: usize, v: f32| {
        let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        pos2(rect.left() + rect.width() * i as f32 / last, rect.bottom() - t * rect.height())
    };
    let mut start = 0;
    for run in values.split(|v| !v.is_finite()) {
        let pts: Vec<Pos2> = run.iter().enumerate().map(|(i, v)| at(start + i, *v)).collect();
        start += run.len() + 1;
        if pts.len() < 2 {
            continue;
        }
        if fill {
            let mut mesh = Mesh::default();
            let top = with_alpha(color, 0.20);
            for (i, q) in pts.iter().enumerate() {
                mesh.colored_vertex(*q, top);
                mesh.colored_vertex(pos2(q.x, rect.bottom()), Color32::TRANSPARENT);
                if i > 0 {
                    let b = i as u32 * 2;
                    mesh.add_triangle(b - 2, b - 1, b);
                    mesh.add_triangle(b - 1, b + 1, b);
                }
            }
            painter.add(Shape::mesh(mesh));
        }
        painter.add(Shape::line(pts, Stroke::new(styled::of(Element::Chart).border_width(1.7), color)));
    }
}

/// Compact number formatting for axis labels.
pub fn trim_number(v: f32) -> String {
    let a = v.abs();
    if a >= 100.0 || a == 0.0 {
        format!("{v:.0}")
    } else if a >= 10.0 {
        format!("{v:.1}").trim_end_matches(".0").to_owned()
    } else {
        let s = format!("{v:.2}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        // Rounding can leave a minus sign on nothing.
        if s == "-0" {
            "0".to_owned()
        } else {
            s.to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::{pos2, vec2, Color32, Rect, Shape};

    use super::{paint_series, trim_number};

    #[test]
    fn lines_leave_out_what_is_missing() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 100.0));
        let out = ctx.run(egui::RawInput { screen_rect: Some(rect), ..Default::default() }, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                paint_series(ui.painter(), rect, &[0.0, 1.0, f32::NAN, 1.0, 0.5], (0.0, 1.0), Color32::RED, false);
            });
        });
        let lines: Vec<Vec<egui::Pos2>> = out
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                Shape::LineSegment { points, .. } => Some(points.to_vec()),
                Shape::Path(path) => Some(path.points),
                _ => None,
            })
            .collect();
        assert_eq!(lines, [vec![pos2(0.0, 100.0), pos2(100.0, 0.0)], vec![pos2(300.0, 0.0), pos2(400.0, 50.0)]]);
    }

    #[test]
    fn axis_numbers_are_compact() {
        assert_eq!(trim_number(0.0), "0");
        assert_eq!(trim_number(120.4), "120");
        assert_eq!(trim_number(12.0), "12");
        assert_eq!(trim_number(12.5), "12.5");
        assert_eq!(trim_number(0.5), "0.5");
        assert_eq!(trim_number(1.25), "1.25");
        assert_eq!(trim_number(-0.25), "-0.25");
        assert_eq!(trim_number(-0.000_004), "0");
    }
}
