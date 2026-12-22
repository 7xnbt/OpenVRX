//! What is running now, and the limits of that application.

use egui::{pos2, vec2, Align2, Rect, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};
use openvrx_config::{ApplicationProfile, CompositorConfig, FIELD_OF_VIEW_RANGE, WORLD_SCALE_RANGE};

use super::rows::{self, Rows};
use super::widgets::{self, lay_out, line, Span, Weight, BUTTON};
use super::{HEADER, MARGIN};
use crate::placement::PANEL;
use crate::state::{Action, Edit, State};

/// Resolution of the images, as a part of the recommended one.
pub const RESOLUTION: Span = Span::new(0.5, 2.0, 0.05);
/// How much of the view is drawn.
pub const VIEW: Span = Span::new(*FIELD_OF_VIEW_RANGE.start(), *FIELD_OF_VIEW_RANGE.end(), 0.01);
/// Size of the world; 100 % is in the middle.
pub const WORLD: Span = Span { min: *WORLD_SCALE_RANGE.start(), max: *WORLD_SCALE_RANGE.end(), step: 0.01, logarithmic: true };
/// The frame rate can be limited to the refresh rate divided by these.
const CAPS: [f32; 4] = [1.0, 2.0, 3.0, 4.0];

/// A fraction as a percentage.
pub fn percent(value: f32) -> String {
    format!("{:.0} %", value * 100.0)
}

/// The size of one eye's image.
pub fn pixels(size: [u32; 2], scale: f32) -> String {
    if size[0] == 0 {
        return String::new();
    }
    let [width, height] = size.map(|s| (s as f32 * scale).round());
    format!("{width:.0} × {height:.0} for each eye")
}

/// The choice that stands for a limit: none, or the part of the refresh rate
/// that comes closest.
fn cap_index(cap: f32, hz: f32) -> Option<usize> {
    if cap <= 0.0 || cap >= hz - 0.5 {
        return Some(0);
    }
    CAPS.iter().position(|part| *part > 1.0 && (hz / part - cap).abs() < 0.6)
}

/// A number with one digit after the point, if it has any.
fn short(number: f32) -> String {
    let rounded = (number * 10.0).round() / 10.0;
    format!("{rounded}")
}

/// Choose a frame-rate limit on a slider up to the refresh rate, whose far
/// right is no limit.  Returns the new one, 0 for none.
pub fn frame_cap(ui: &mut Ui, rows: &mut Rows, cap: f32, hz: f32) -> Option<f32> {
    let lowest = *openvrx_config::FRAME_RATE_CAP_RANGE.start();
    let top = hz.round().max(lowest + 1.0);
    let rate = if cap > 0.0 { cap.min(top) } else { top };
    let unlimited = rate >= top - 0.5;
    let detail = match cap_index(cap, hz) {
        Some(0) => "Every refresh of the headset".to_owned(),
        Some(_) => "Frames in between follow your head".to_owned(),
        None => format!("{:.0}% of the refresh rate", rate / hz * 100.0),
    };
    let text = if unlimited { "Off".to_owned() } else { format!("{} fps", short(rate)) };
    let span = Span::new(lowest, top, 1.0);
    rows.slider(ui, "cap", "Frame-rate limit", &detail, rate, span, &text).map(|value| if value >= top - 0.5 { 0.0 } else { value.round() })
}

/// Show it.
pub fn playing(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let p = palette();
    let page = Rect::from_min_max(pos2(MARGIN, HEADER + 22.0), pos2(PANEL.x - MARGIN, PANEL.y - 22.0));
    let Some(running) = state.running() else {
        widgets::empty(ui, page, icons::PLAY_CIRCLE, "Nothing is running", "Start an application from the library, or on the PC.");
        return;
    };
    let left = Rect::from_min_size(page.min, vec2(276.0, page.height()));
    let picture = Rect::from_min_size(left.min, vec2(left.width(), left.width() / (460.0 / 215.0)));
    widgets::picture(ui, picture, 4, state.pictures.get(running.key()), running.name(), 0.0);
    let name = lay_out(ui, running.name(), font::semibold(19.0), p.text_strong, left.width(), 3);
    let mut y = picture.bottom() + 16.0;
    let height = name.size().y;
    ui.painter().galley(pos2(left.left(), y), name, p.text_strong);
    y += height + 8.0;
    let session = running.session;
    let refresh = state.compositor.refresh_hz;
    let mut facts = Vec::new();
    if session.fps >= 1.0 {
        facts.push(if refresh > 0.0 {
            format!("{:.0} of {refresh:.0} frames per second", session.fps)
        } else {
            format!("{:.0} frames per second", session.fps)
        });
    } else {
        facts.push("No picture yet".to_owned());
    }
    facts.extend(Some(pixels(session.render_size, 1.0)).filter(|s| !s.is_empty()));
    for (index, fact) in facts.into_iter().enumerate() {
        // The dot says that the first line is live, as on the PC.
        let live = index == 0 && session.fps >= 1.0;
        if live {
            ui.painter().circle_filled(pos2(left.left() + 4.0, y + 10.0), 4.0, p.ok);
        }
        let indent = if live { 16.0 } else { 0.0 };
        line(ui, pos2(left.left() + indent, y + 10.0), Align2::LEFT_CENTER, &fact, font::regular(14.0), p.text_dim, left.width() - indent);
        y += 21.0;
    }
    let quit = Rect::from_min_size(pos2(left.left(), left.bottom() - BUTTON), vec2(left.width(), BUTTON));
    let resume = quit.translate(vec2(0.0, -BUTTON - 10.0));
    if widgets::button(ui, resume, "resume", Weight::Main, icons::PLAY, "Resume", true) {
        act.push(Action::Close);
    }
    if widgets::button(ui, quit, "quit", Weight::Plain, icons::X, "Quit this application", true) {
        act.push(Action::Quit(session.session));
    }

    let right = Rect::from_min_max(pos2(left.right() + 24.0, HEADER), pos2(page.right(), PANEL.y - 2.0));
    rows::scrolled(ui, right, "limits", |ui| limits(ui, state, running.key(), act));
}

/// Change a value of the application's profile.
fn edit<T: Clone + Send + Sync + 'static>(key: &str, name: &str, value: T, set: fn(&mut ApplicationProfile, T)) -> Action {
    let key = key.to_owned();
    Action::Configure(Edit::new(format!("{key}.{name}"), move |config| {
        set(config.applications.entry(key.clone()).or_default(), value.clone());
    }))
}

fn limits(ui: &mut Ui, state: &State, key: &str, act: &mut Vec<Action>) {
    let none = ApplicationProfile::default();
    let profile = state.config.applications.get(key).unwrap_or(&none);
    let global: &CompositorConfig = &state.config.compositor;
    // What counts for this application, and whether it is its own.
    let note = |own: bool, text: String| {
        if own {
            text
        } else if text.is_empty() {
            "As for all applications".into()
        } else {
            format!("{text} · as for all")
        }
    };
    ui.add_space(16.0);
    rows::narrow_group(ui, "Only for this application", |ui, rows| {
        let scale = profile.render_scale.unwrap_or(global.render_scale);
        let detail = note(profile.render_scale.is_some(), pixels(state.compositor.render_size, scale));
        if let Some(value) = rows.slider(ui, "app-resolution", "Resolution", &detail, scale, RESOLUTION, &percent(scale)) {
            act.push(edit(key, "render_scale", value, |p, v| p.render_scale = Some(v)));
        }
        let hz = if state.compositor.refresh_hz > 0.0 { state.compositor.refresh_hz } else { 90.0 };
        if let Some(cap) = frame_cap(ui, rows, profile.frame_rate_cap.unwrap_or(global.frame_rate_cap), hz) {
            // The one for all isn't kept as its own: it would stay when that
            // one changes.
            let own = (cap != global.frame_rate_cap).then_some(cap);
            act.push(edit(key, "frame_rate_cap", own, |p, v| p.frame_rate_cap = v));
        }
        let view = profile.field_of_view.unwrap_or(global.field_of_view);
        let detail = note(profile.field_of_view.is_some(), "Less is faster, but has a black edge".into());
        if let Some(value) = rows.slider(ui, "app-view", "Field of view", &detail, view, VIEW, &percent(view)) {
            act.push(edit(key, "field_of_view", value, |p, v| p.field_of_view = Some(v)));
        }
        let world = profile.world_scale.unwrap_or(global.world_scale);
        let detail = note(profile.world_scale.is_some(), "More makes the world larger".into());
        if let Some(value) = rows.slider(ui, "app-world", "World scale", &detail, world, WORLD, &percent(world)) {
            act.push(edit(key, "world_scale", value, |p, v| p.world_scale = Some(v)));
        }
        let choices = [None, Some(true), Some(false)];
        let selected = choices.iter().position(|c| *c == profile.asynchronous_reprojection);
        let on = profile.asynchronous_reprojection.unwrap_or(global.asynchronous_reprojection);
        let detail = note(profile.asynchronous_reprojection.is_some(), if on { "Repeated, turned with your head" } else { "Left as they are" }.into());
        let names = ["As for all", "On", "Off"];
        if let Some(index) = rows.choice(ui, "app-reprojection", "Late frames", &detail, &names, selected) {
            act.push(edit(key, "asynchronous_reprojection", choices[index], |p, v| p.asynchronous_reprojection = v));
        }
        // What only the settings file or the app on the PC can give it.
        if profile.motion_smoothing == Some(true) {
            let detail = "OpenVRX can't do it yet";
            if rows.button(ui, "app-smoothing", "Motion smoothing", detail, Weight::Plain, "Remove", true) {
                act.push(edit(key, "motion_smoothing", (), |p, ()| p.motion_smoothing = None));
            }
        }
        let own = [profile.render_scale, profile.frame_rate_cap, profile.field_of_view, profile.world_scale].iter().any(Option::is_some)
            || profile.asynchronous_reprojection.is_some();
        let text = if own { "Use the settings for all applications again" } else { "Nothing here differs from the other applications" };
        if rows.button(ui, "app-reset", "Reset", text, Weight::Plain, "Reset", own) {
            act.push(edit(key, "reset", (), |p, ()| {
                (p.render_scale, p.frame_rate_cap, p.field_of_view, p.world_scale) = (None, None, None, None);
                p.asynchronous_reprojection = None;
            }));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_is_a_part_of_the_refresh_rate() {
        assert_eq!(cap_index(0.0, 90.0), Some(0));
        assert_eq!(cap_index(45.0, 90.0), Some(1));
        assert_eq!(cap_index(48.0, 144.0), Some(2));
        assert_eq!(cap_index(120.0, 120.0), Some(0));
        assert_eq!(cap_index(50.0, 90.0), None, "one that was typed on the PC");
    }

    #[test]
    fn sizes_are_written_out() {
        assert_eq!(pixels([2000, 2200], 1.5), "3000 × 3300 for each eye");
        assert_eq!(pixels([0, 0], 1.0), "");
        assert_eq!(percent(1.05), "105 %");
        assert_eq!([short(45.0), short(22.5), short(144.0 / 3.1)], ["45", "22.5", "46.5"]);
    }
}
