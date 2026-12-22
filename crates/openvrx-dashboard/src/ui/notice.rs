//! Short messages.

use egui::{pos2, vec2, Align2, Rect, Ui};
use openvrx_brand::elements::Element;
use openvrx_brand::theme::{font, mix, palette, with_alpha, Tone};
use openvrx_brand::{icons, metrics, styled};

use super::widgets::{self, lay_out, line, touch};
use super::{begin, whole, MARGIN};
use crate::placement::{NOTICE, PANEL};
use crate::state::{Action, IpdView, State};

/// The message in view.  The headset's IPD stands in for it while its knob
/// moves.
pub fn notice(ctx: &egui::Context, state: &State, act: &mut Vec<Action>) {
    begin(ctx);
    if let Some(ipd) = &state.ipd {
        whole(ctx, |ui| ipd_view(ui, ipd));
        return;
    }
    let Some(notice) = &state.notice else { return };
    whole(ctx, |ui| {
        let p = palette();
        let rect = Rect::from_min_size(egui::Pos2::ZERO, NOTICE).shrink(1.0);
        let touch = touch(ui, rect, "notice", true);
        let s = styled::of(Element::DashNotice);
        let edge = egui::Stroke::new(1.5, mix(s.border(p.stroke_hi), p.text_strong, touch.hover));
        ui.painter().rect(touch.rect, s.corner(8), s.fill(p.surface), edge, egui::StrokeKind::Inside);
        let color = widgets::tone(notice.tone);
        let badge = pos2(touch.rect.left() + 42.0, touch.rect.center().y);
        ui.painter().circle_filled(badge, 23.0, with_alpha(color, 0.2));
        widgets::icon(ui, badge, notice.icon, 26.0, color);
        let left = badge.x + 38.0;
        let width = touch.rect.right() - 20.0 - left;
        let text = lay_out(ui, &notice.text, font::regular(14.0), s.text(p.text), width, 2);
        let top = touch.rect.center().y - (22.0 + text.size().y) / 2.0;
        line(ui, pos2(left, top), Align2::LEFT_TOP, &notice.title, font::semibold(15.5), s.text(p.text_strong), width);
        ui.painter().galley(pos2(left, top + 22.0), text, p.text);
        if touch.clicked {
            act.push(Action::DismissNotice);
        }
    });
}

/// The headset's IPD as its knob or slider moves, as SteamVR shows it: the
/// distance the headset reports, and where the eyes are drawn instead while
/// the user's IPD override is on.  Only to be read.
fn ipd_view(ui: &Ui, ipd: &IpdView) {
    let p = palette();
    let rect = Rect::from_min_size(egui::Pos2::ZERO, NOTICE).shrink(1.0);
    let s = styled::of(Element::DashNotice);
    let edge = egui::Stroke::new(1.5, s.border(p.stroke_hi));
    ui.painter().rect(rect, s.corner(8), s.fill(p.surface), edge, egui::StrokeKind::Inside);
    let badge = pos2(rect.left() + 42.0, rect.center().y);
    ui.painter().circle_filled(badge, 23.0, with_alpha(p.accent, 0.2));
    widgets::icon(ui, badge, icons::RULER, 26.0, p.accent);
    let left = badge.x + 38.0;
    let width = rect.right() - 20.0 - left;
    let detail = match ipd.drawn_at {
        Some(drawn) => format!("Drawn at {drawn:.1} mm: the IPD override is on"),
        None => "Distance between the lenses".to_owned(),
    };
    let top = rect.center().y - 33.0;
    line(ui, pos2(left, top), Align2::LEFT_TOP, "Headset IPD", font::semibold(14.0), s.text(p.text_dim), width);
    let value = format!("{:.1} mm", ipd.millimetres);
    line(ui, pos2(left, top + 17.0), Align2::LEFT_TOP, &value, font::semibold(26.0), s.text(p.text_strong), width);
    line(ui, pos2(left, top + 50.0), Align2::LEFT_TOP, &detail, font::regular(12.5), s.text(p.text_dim), width);
}

/// What went wrong, at the bottom of the main panel until it was read.
pub fn problem(ui: &Ui, text: &str, act: &mut Vec<Action>) {
    let p = palette();
    let width = PANEL.x - 2.0 * MARGIN - 130.0 - 56.0;
    let text = lay_out(ui, text, font::regular(14.5), p.text_strong, width, 3);
    let height = (text.size().y + 28.0).max(60.0);
    let rect = Rect::from_min_max(pos2(MARGIN, PANEL.y - 14.0 - height), pos2(PANEL.x - MARGIN, PANEL.y - 14.0));
    let color = widgets::tone(Tone::Bad);
    let edge = egui::Stroke::new(1.5, color);
    ui.painter().rect(rect, metrics::corner(6), mix(p.surface_hi, color, 0.12), edge, egui::StrokeKind::Inside);
    // Nothing behind it can be clicked by accident.
    touch(ui, rect, "problem", true);
    widgets::icon(ui, pos2(rect.left() + 30.0, rect.center().y), icons::WARNING_CIRCLE, 26.0, color);
    ui.painter().galley(pos2(rect.left() + 56.0, rect.center().y - text.size().y / 2.0), text, p.text_strong);
    let close = Rect::from_center_size(pos2(rect.right() - 66.0, rect.center().y), vec2(100.0, 38.0));
    if widgets::button(ui, close, "problem-read", widgets::Weight::Plain, "", "Close", true) {
        act.push(Action::DismissProblem);
    }
}
