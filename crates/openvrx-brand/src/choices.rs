//! Choices that go on in the next line, for more or longer ones than a
//! segmented control has room for.  Use them through [`crate::widgets`].

use std::hash::Hash;

use egui::{vec2, Align2, Color32, CursorIcon, Response, Sense, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType};

use crate::elements::{Element, Weight};
use crate::inputs::{paint_focus, readable_on};
use crate::motion;
use crate::styled;
use crate::theme::{font, mix, palette, with_alpha};

/// A choice of one of `options`, each in a box as wide as its label.
pub fn chips<T: PartialEq + Copy>(ui: &mut Ui, id_salt: impl Hash, value: &mut T, options: &[(T, &str)]) -> Response {
    let id = ui.make_persistent_id(id_salt);
    let mut chosen = None;
    let mut row = ui
        // A layout of its own would put the first line in the middle of all the
        // room there is.
        .horizontal_wrapped(|ui| {
            let gap = styled::of(Element::Chips).spacing(6.0);
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            for (i, (option, label)) in options.iter().enumerate() {
                if chip(ui, id.with(i), label, *option == *value).clicked() {
                    chosen = Some(*option);
                }
            }
        })
        .response;
    if let Some(chosen) = chosen.filter(|chosen| chosen != value) {
        *value = chosen;
        row.mark_changed();
    }
    row
}

fn chip(ui: &mut Ui, id: egui::Id, label: &str, selected: bool) -> Response {
    let p = palette();
    let s = styled::of(Element::Chips);
    let size = s.text_size(13.0);
    // Measured in the heavier face of the selected one, so that choosing
    // another doesn't move anything.
    let width = ui.fonts(|f| f.layout_no_wrap(label.to_owned(), s.font(Weight::Semibold, 13.0), Color32::PLACEHOLDER).size().x) + 24.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width.min(ui.max_rect().width()), s.height(29.0)), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, selected, label));
    if ui.is_rect_visible(rect) {
        let hover = s.animate_bool(ui.ctx(), id.with("hover"), response.hovered() && !selected, motion::FAST);
        let on = s.animate_bool(ui.ctx(), id.with("on"), selected, motion::FAST);
        let radius = s.corner(8);
        let painter = ui.painter_at(rect.expand(4.0));
        let mark = s.accent(p.accent_soft);
        let line = if s.has_accent() { mark } else { p.accent };
        painter.rect(
            rect,
            radius,
            mix(with_alpha(s.fill(p.surface_hi), if s.has_fill() { 1.0 } else { hover }), mark, on),
            Stroke::new(s.border_width(1.0), mix(s.border(p.stroke), line, on)),
            StrokeKind::Inside,
        );
        let chosen = if s.has_accent() { readable_on(mark, p.text_strong, p.accent_ink) } else { p.text_strong };
        let (color, face) = if selected {
            (s.text(chosen), s.font(Weight::Semibold, 13.0))
        } else {
            (s.text(mix(p.text_dim, p.text, hover)), font::regular(size))
        };
        painter.text(rect.center(), Align2::CENTER_CENTER, label, face, color);
        if response.has_focus() {
            paint_focus(&painter, rect, radius.nw);
        }
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use egui::{pos2, vec2, Event, Modifiers, PointerButton, Rect};

    use super::chips;

    #[test]
    fn choices_wrap_and_can_be_picked() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let options = [(1, "Themes"), (2, "Colors"), (3, "Text and layout"), (4, "Status window"), (5, "Notifications")];
        let mut value = 1;
        let mut show = |events: Vec<Event>| {
            let mut out = (Rect::NOTHING, false);
            let screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(260.0, 300.0)));
            // Only what the closure reports is of interest.
            let _ = ctx.run(egui::RawInput { screen_rect, events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                    let response = chips(ui, "test", &mut value, &options);
                    out = (response.rect, response.changed());
                });
            });
            (out, value)
        };
        let ((rect, _), _) = show(Vec::new());
        assert!(rect.width() <= 260.0 && (60.0..150.0).contains(&rect.height()) && rect.top() < 5.0, "{rect:?}");
        // The first of the second line.
        let pos = pos2(20.0, rect.top() + 1.5 * crate::metrics::height(29.0) + 6.0);
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut changes = 0;
        for events in [vec![Event::PointerMoved(pos)], vec![button(true)], vec![button(false)], vec![]] {
            let ((_, changed), _) = show(events);
            changes += usize::from(changed);
        }
        let (_, value) = show(Vec::new());
        assert!((3..=4).contains(&value), "{value}");
        assert_eq!(changes, 1);
    }
}
