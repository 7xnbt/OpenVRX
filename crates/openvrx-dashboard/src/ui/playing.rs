//! What is running now, and the limits of that application.

use egui::{pos2, vec2, Align2, Rect, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};
use openvrx_config::{frame_limit, ApplicationProfile, CompositorConfig, MotionSmoothing, FIELD_OF_VIEW_RANGE, WORLD_SCALE_RANGE};

use super::rows::{self, Rows};
use super::widgets::{self, lay_out, line, Span, Weight, BUTTON};
use super::{HEADER, MARGIN};
use crate::placement::PANEL;
use crate::state::{Action, Edit, Leaving, State};

/// Resolution of the images, as a part of the recommended one.
pub const RESOLUTION: Span = Span::new(0.5, 2.0, 0.05);
/// How much of the view is drawn.
pub const VIEW: Span = Span::new(*FIELD_OF_VIEW_RANGE.start(), *FIELD_OF_VIEW_RANGE.end(), 0.01);
/// Size of the world; 100 % is in the middle.
pub const WORLD: Span = Span { min: *WORLD_SCALE_RANGE.start(), max: *WORLD_SCALE_RANGE.end(), step: 0.01, logarithmic: true };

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
    format!("{width:.0} × {height:.0} per eye")
}

/// Choose a frame-rate limit: a new frame at every refresh, every second one
/// and so on.  `detail` is the row's help, unless the limit is a number
/// between two of them.  Returns the new one, 0 for none.
pub fn frame_cap(ui: &mut Ui, rows: &mut Rows, cap: f32, hz: f32, detail: &str) -> Option<f32> {
    let refreshes = frame_limit::refreshes_per_frame(cap, hz);
    let names = frame_limit::STEPS.map(|step| frame_limit::rate(step, hz).to_string());
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let selected = frame_limit::STEPS.iter().position(|step| *step == refreshes);
    let detail = counts_as(cap, hz).map_or(detail.into(), std::borrow::Cow::Owned);
    rows.choice(ui, "cap", "Frame rate limit", &detail, &names, selected).map(|index| frame_limit::limit_for(frame_limit::STEPS[index], hz))
}

/// What a limit from a settings file is taken for, when it isn't one of
/// those that are offered.
fn counts_as(cap: f32, hz: f32) -> Option<String> {
    let refreshes = frame_limit::refreshes_per_frame(cap, hz);
    // More than the display shows is no limit at all.
    let between = cap > 0.0 && cap < hz.round() - 0.5 && (cap - frame_limit::limit_for(refreshes, hz)).abs() >= 1.0;
    between.then(|| format!("{cap:.0} counts as {}", frame_limit::rate(refreshes, hz)))
}

/// Show it.
pub fn playing(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let p = palette();
    let page = Rect::from_min_max(pos2(MARGIN, HEADER + 22.0), pos2(PANEL.x - MARGIN, PANEL.y - 22.0));
    let Some(running) = state.running() else {
        if let Some(leaving) = state.leaving() {
            closing(ui, state, &leaving, act);
            return;
        }
        widgets::empty(ui, page, icons::PLAY_CIRCLE, "Nothing is running", "Start a game from the library, or on the PC.");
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
    if widgets::button(ui, quit, "quit", Weight::Plain, icons::X, "Quit game", true) {
        act.push(Action::Quit(session.session));
    }

    let right = Rect::from_min_max(pos2(left.right() + 24.0, HEADER), pos2(page.right(), PANEL.y - 2.0));
    rows::scrolled(ui, right, "limits", |ui| limits(ui, state, running.key(), act));
}

/// An application that was asked to quit and is still there.  When it has had
/// its time, the user can have it ended, after a question in the same place.
fn closing(ui: &Ui, state: &State, leaving: &Leaving, act: &mut Vec<Action>) {
    let p = palette();
    let page = Rect::from_min_max(pos2(MARGIN, HEADER), pos2(PANEL.x - MARGIN, PANEL.y - 2.0));
    let wide = ["End it", "Keep waiting"].map(|text| widgets::button_width(ui, true, text)).into_iter().fold(150.0, f32::max);
    let can_end = leaving.closing.filter(|closing| closing.can_end);
    let asked = can_end.filter(|closing| state.ending == Some(closing.pid));
    let buttons = match (can_end, asked) {
        (_, Some(_)) => 2.0 * wide + 10.0,
        (Some(_), None) => wide,
        (None, _) => 0.0,
    };
    let name_y = super::library::across(ui, state, leaving.key, leaving.name, page, buttons + 20.0);
    let status_y = name_y + 34.0;
    let left = page.left() + 32.0;
    let width = page.right() - left - buttons - 20.0;
    let words = match (asked, leaving.closing) {
        (Some(_), _) => "End it now? What isn't saved is lost.".to_owned(),
        (None, Some(closing)) => closing.words(),
        (None, None) => "Closing for another game".to_owned(),
    };
    if asked.is_some() {
        widgets::icon(ui, pos2(page.left() + 11.0, status_y), icons::WARNING, 20.0, p.warn);
    } else {
        widgets::spinner(ui, pos2(page.left() + 10.0, status_y), 9.0);
    }
    line(ui, pos2(left, status_y), Align2::LEFT_CENTER, &words, font::regular(14.0), p.text_dim, width);
    let Some(closing) = can_end else { return };
    let place = Rect::from_min_size(pos2(page.right() - wide, name_y + 17.0 - BUTTON / 2.0), vec2(wide, BUTTON));
    if asked.is_none() {
        if widgets::button(ui, place, "end", Weight::Danger, icons::X, "End it", true) {
            act.push(Action::AskToEnd(Some(closing.pid)));
        }
        return;
    }
    // Where "End it" was, so that a second click by mistake does no harm.
    if widgets::button(ui, place, "keep-waiting", Weight::Plain, icons::HOURGLASS, "Keep waiting", true) {
        act.push(Action::AskToEnd(None));
    }
    if widgets::button(ui, place.translate(vec2(-wide - 10.0, 0.0)), "end-now", Weight::Danger, icons::X, "End it", true) {
        act.push(Action::End(closing.pid));
    }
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
    // Whether what counts here is this game's own.
    let whose = |own: bool| if own { "Only for this game" } else { "Same as everywhere" };
    ui.add_space(16.0);
    rows::narrow_group(ui, "Settings for this game", |ui, rows| {
        let scale = profile.render_scale.unwrap_or(global.render_scale);
        if let Some(value) = rows.slider(ui, "app-resolution", "Render resolution", whose(profile.render_scale.is_some()), scale, RESOLUTION, &percent(scale)) {
            act.push(edit(key, "render_scale", value, |p, v| p.render_scale = Some(v)));
        }
        let hz = if state.compositor.refresh_hz > 0.0 { state.compositor.refresh_hz } else { 90.0 };
        let cap = profile.frame_rate_cap.unwrap_or(global.frame_rate_cap);
        if let Some(cap) = frame_cap(ui, rows, cap, hz, whose(profile.frame_rate_cap.is_some())) {
            // The one for all isn't kept as its own: it would stay when that
            // one changes.
            let own = (cap != global.frame_rate_cap).then_some(cap);
            act.push(edit(key, "frame_rate_cap", own, |p, v| p.frame_rate_cap = v));
        }
        let world = profile.world_scale.unwrap_or(global.world_scale);
        if let Some(value) = rows.slider(ui, "app-world", "World scale", whose(profile.world_scale.is_some()), world, WORLD, &percent(world)) {
            act.push(edit(key, "world_scale", value, |p, v| p.world_scale = Some(v)));
        }
        let own_smoothing = profile.smoothing(global);
        // What this game has of its own can be seen.
        let rare = profile.field_of_view.is_some() || profile.asynchronous_reprojection.is_some() || own_smoothing.is_some();
        rows.fold(ui, "playing", "More", "", rare, |ui, rows| {
            let view = profile.field_of_view.unwrap_or(global.field_of_view);
            if let Some(value) = rows.slider(ui, "app-view", "Field of view", whose(profile.field_of_view.is_some()), view, VIEW, &percent(view)) {
                act.push(edit(key, "field_of_view", value, |p, v| p.field_of_view = Some(v)));
            }
            let choices = [None, Some(true), Some(false)];
            let selected = choices.iter().position(|c| *c == profile.asynchronous_reprojection);
            let names = ["Same", "On", "Off"];
            if let Some(index) = rows.choice(ui, "app-reprojection", "Smooth late frames", "", &names, selected) {
                act.push(edit(key, "asynchronous_reprojection", choices[index], |p, v| p.asynchronous_reprojection = v));
            }
            let choices = [None, Some(MotionSmoothing::Off), Some(MotionSmoothing::WhenLate), Some(MotionSmoothing::HalfRate)];
            let selected = choices.iter().position(|c| *c == own_smoothing);
            let names = choices.map(|c| c.map_or("Same", MotionSmoothing::name));
            if let Some(index) = rows.choice(ui, "app-smoothing", "Motion smoothing", "", &names, selected) {
                act.push(edit(key, "motion_smoothing", choices[index], |p, v| p.set_smoothing(v)));
            }
        });
        let own = rare || [profile.render_scale, profile.frame_rate_cap, profile.world_scale].iter().any(Option::is_some);
        if rows.button(ui, "app-reset", "Reset these settings", "", Weight::Plain, "Reset", own) {
            act.push(edit(key, "reset", (), |p, ()| {
                (p.render_scale, p.frame_rate_cap, p.field_of_view, p.world_scale) = (None, None, None, None);
                p.asynchronous_reprojection = None;
                p.set_smoothing(None);
            }));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_written_out() {
        assert_eq!(pixels([2000, 2200], 1.5), "3000 × 3300 per eye");
        assert_eq!(pixels([0, 0], 1.0), "");
        assert_eq!(percent(1.05), "105 %");
    }

    #[test]
    fn a_limit_nobody_can_choose_says_what_it_counts_as() {
        assert_eq!(counts_as(53.0, 90.0).as_deref(), Some("53 counts as 45"));
        for cap in frame_limit::STEPS.map(|step| frame_limit::limit_for(step, 90.0)).into_iter().chain([120.0]) {
            assert_eq!(counts_as(cap, 90.0), None, "{cap}");
        }
    }
}
