//! The card on which a device is chosen, and how its tracking is filtered.

use egui::{vec2, Align2, Rect, RichText, Sense, Stroke, StrokeKind, Ui};
use openvrx_brand::theme::{font, mix, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics, motion};
use openvrx_tracking::filters::{
    FilterConfig, FilterKind, FilterNumbers, FilterPreset, FilterSettings, FilterTarget, PositionFilter, BRIDGE_MS_RANGE, CUTOFF_RANGE, HEADSET_NOTE,
    HEADSET_WARNING, HOLD_DEGREES_RANGE, HOLD_MM_RANGE, JUMP_RANGE, LOOKAHEAD_MS_RANGE, MEASUREMENT_NOISE_RANGE, OUTLIER_RANGE, PROCESS_NOISE_RANGE,
    SPEED_RANGE, TURN_RANGE,
};

use super::super::devices::paint_icon;
use super::targets::Entry;
use super::PageCtx;
use crate::devicon;

/// Side of the box around a device's picture, in points.
const PICTURE: f32 = 32.0;

pub(super) fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>, filters: &mut FilterConfig, list: &[Entry<'_>]) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::SLIDERS_HORIZONTAL, "Smooth tracking", None, |_| {});
        devices(ui, ctx, list);
        ui.add_space(6.0);
        let Some(entry) = list.iter().find(|entry| entry.target == ctx.state.tracking.target) else { return };
        ui.separator();
        settings(ui, filters, entry);
    });
}

/// Everybody to choose from, in two columns.
fn devices(ui: &mut Ui, ctx: &mut PageCtx<'_>, list: &[Entry<'_>]) {
    let gap = 8.0;
    let width = (ui.available_width() - gap) / 2.0;
    let single = list.iter().position(|entry| matches!(entry.target, FilterTarget::Device(_))).unwrap_or(list.len());
    let (groups, devices) = list.split_at(single);
    for (part, start) in [(groups, 0), (devices, single)] {
        for (line, row) in part.chunks(2).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (column, entry) in row.iter().enumerate() {
                    choice(ui, ctx, entry, start + line * 2 + column, width);
                }
            });
        }
        if start == 0 {
            ui.add_space(2.0);
            let what = if devices.is_empty() { "Single devices show here once they were on" } else { "Single devices" };
            ui.label(RichText::new(what).font(font::semibold(12.0)).color(palette().text_faint));
        }
    }
}

/// One of them: its picture, its name, and how it is filtered.
fn choice(ui: &mut Ui, ctx: &mut PageCtx<'_>, entry: &Entry<'_>, slot: usize, width: f32) {
    let p = palette();
    let chosen = ctx.state.tracking.target == entry.target;
    let (rect, response) = ui.allocate_exact_size(vec2(width, metrics::height(50.0)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, chosen, &entry.name));
    let hover = motion::bool(ui.ctx(), response.id.with("hover"), response.hovered(), motion::FAST);
    let on = motion::bool(ui.ctx(), response.id.with("on"), chosen, motion::NORMAL);
    ui.painter().rect_filled(rect, metrics::corner(10), mix(mix(p.surface, p.surface_hi, 0.4 + 0.6 * hover), p.surface_hi, on));
    ui.painter().rect_stroke(rect, metrics::corner(10), Stroke::new(1.0, mix(p.stroke, p.accent, on * 0.8)), StrokeKind::Inside);
    let picture = Rect::from_center_size(rect.left_center() + vec2(24.0, 0.0), vec2(PICTURE, PICTURE));
    match entry.device {
        Some(device) => paint_icon(ui, ctx, device, picture, slot, devicon::time(ctx.now)),
        None => {
            ui.painter().text(picture.center(), Align2::CENTER_CENTER, entry.glyph(), font::icon(20.0), p.text_dim);
        }
    }
    let left = rect.left_center() + vec2(48.0, 0.0);
    let room = rect.right() - 10.0 - left.x;
    let name = widgets::elided(ui, &entry.name, font::semibold(13.5), p.text_strong, room);
    ui.painter().galley(left - vec2(0.0, name.size().y - 1.0), name, p.text_strong);
    let (dot, ink) = if entry.filtered() { (p.accent, p.text) } else { (p.text_faint, p.text_dim) };
    let below = left + vec2(3.0, font::grown(10.0));
    ui.painter().circle_filled(below, 3.0, dot);
    let line = widgets::elided(ui, &entry.line(), font::regular(12.0), ink, room - 12.0);
    ui.painter().galley(below + vec2(9.0, -line.size().y * 0.5), line, ink);
    if response.clicked() {
        ctx.state.tracking.target = entry.target.clone();
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if let FilterTarget::Device(serial) = &entry.target {
        response.on_hover_text(serial);
    }
}

/// The settings of the one that is chosen.
pub(super) fn settings(ui: &mut Ui, filters: &mut FilterConfig, entry: &Entry<'_>) {
    let before = entry.filter.settings;
    let mut settings = before;
    let mut preset = settings.preset;
    if entry.simulated {
        widgets::callout(ui, icons::INFO, Tone::Info, "This device is simulated and isn't filtered.");
    }
    widgets::setting_row(ui, "Strength", "", |ui| {
        widgets::segmented(ui, "filter-preset", &mut preset, &FilterPreset::ALL.map(|preset| (preset, preset.name())));
    });
    widgets::note(ui, format!("{}: {}", entry.name, preset.explain()));
    if preset != settings.preset {
        settings.choose(preset);
    }
    let headset = entry.kind == Some(FilterKind::Headset);
    let light = FilterPreset::Light.numbers();
    let more_than_light = settings.numbers().is_some_and(|numbers| Some(numbers) != light);
    if entry.target == FilterTarget::All && more_than_light && !filters.kinds.contains_key(&FilterKind::Headset) {
        widgets::note(ui, HEADSET_NOTE);
    }
    if entry.has_own() && headset && more_than_light {
        widgets::callout(ui, icons::WARNING, Tone::Warn, HEADSET_WARNING);
    }
    if entry.has_own() {
        let whom = match (&entry.target, entry.kind) {
            (FilterTarget::Device(_), Some(kind)) if filters.kinds.contains_key(&kind) => match kind {
                FilterKind::Headset => "Use the settings for the headset",
                FilterKind::Controllers => "Use the settings for controllers",
                FilterKind::Trackers => "Use the settings for trackers",
            },
            _ => "Use the settings for all devices",
        };
        if ui.add(Btn::secondary(whom).icon(icons::ARROW_COUNTER_CLOCKWISE).small()).clicked() {
            match &entry.target {
                FilterTarget::Device(serial) => filters.forget_device(serial),
                FilterTarget::Kind(kind) => filters.set_kind(*kind, None),
                FilterTarget::All => {}
            }
            return;
        }
    } else if entry.target != FilterTarget::All {
        widgets::note(ui, "What you change here is only for this one");
    }
    if settings.preset == FilterPreset::Custom {
        // A copy is changed: only what the user moves is written.
        let mut numbers = settings.custom.unwrap_or_else(FilterNumbers::nothing);
        custom(ui, &mut numbers);
        if settings.custom != Some(numbers) {
            settings.custom = Some(numbers);
        }
    }
    if settings != before {
        store(filters, entry, settings);
    }
}

/// Keep changed settings for the one that is chosen.
fn store(filters: &mut FilterConfig, entry: &Entry<'_>, settings: FilterSettings) {
    match (&entry.target, entry.kind) {
        (FilterTarget::Device(serial), Some(kind)) => {
            // As it is called without what tells it apart in this list.
            let name = entry.device.map(crate::model::display_name).or_else(|| filters.devices.get(serial).map(|own| own.name.clone()));
            filters.set_device(serial, &name.unwrap_or_default(), kind, settings);
        }
        (FilterTarget::Kind(kind), _) => filters.set_kind(*kind, Some(settings)),
        _ => filters.all = settings,
    }
}

/// Everything there is, for the user's own filter.
fn custom(ui: &mut Ui, n: &mut FilterNumbers) {
    widgets::section(ui, "Smoothing", "");
    if n.by_hand {
        widgets::note(ui, "The numbers under Advanced are used.");
    } else {
        percent(ui, "Position", "Less shaking, but small moves come later", &mut n.position);
        percent(ui, "Rotation", "Steadier aim, but small turns come later", &mut n.rotation);
    }
    let hint = "Takes out shaking of 8 to 12 times a second. Throws stay as they are. Slow moves come up to 16 ms later";
    switch(ui, "Reduce tremor", "For shaky hands", hint, &mut n.reduce_tremor);
    switch(ui, "Hold still", "Ignores tiny moves of a device at rest", "", &mut n.hold_still);
    if n.hold_still {
        number(ui, "Moves less than", "", &mut n.hold_mm, HOLD_MM_RANGE, " mm", 1);
        number(ui, "Turns less than", "", &mut n.hold_degrees, HOLD_DEGREES_RANGE, "°", 2);
    }
    widgets::section(ui, "When tracking has gaps", "");
    number(ui, "Bridge short losses", "Keeps a device moving while nothing sees it", &mut n.bridge_ms, BRIDGE_MS_RANGE, " ms", 0);
    switch(ui, "Ignore jumps", "Such as those from mirrors and windows", "", &mut n.ignore_jumps);
    if n.ignore_jumps {
        number(ui, "Farther than", "", &mut n.jump_metres, JUMP_RANGE, " m", 2);
    }
    switch(ui, "Steadier when tracking is weak", "Adds a little delay just then", "", &mut n.steady_when_weak);
    widgets::section(ui, "Delay", "");
    number(ui, "Extra prediction", "Hides delay, but overshoots when you stop", &mut n.lookahead_ms, LOOKAHEAD_MS_RANGE, " ms", 1);
    widgets::fold(ui, "filter-numbers", ["Show advanced", "Hide advanced"], |ui| raw(ui, n));
}

/// The numbers of the filters themselves.
fn raw(ui: &mut Ui, n: &mut FilterNumbers) {
    let mut by_hand = n.by_hand;
    switch(ui, "Set the numbers yourself", "In place of the strengths above", "", &mut by_hand);
    match (n.by_hand, by_hand) {
        (false, true) => n.take_over_by_hand(),
        _ => n.by_hand = by_hand,
    }
    if !n.by_hand {
        return;
    }
    let raw = &mut n.raw;
    let hint = "1€ smooths less the faster it goes. Kalman weighs every position against the driver's velocity.";
    widgets::setting_row_hint(ui, "Position filter", "", hint, |ui| {
        widgets::segmented(ui, "position-filter", &mut raw.position_filter, &[(PositionFilter::LowPass, "1€"), (PositionFilter::Kalman, "Kalman")]);
    });
    if raw.position_filter == PositionFilter::LowPass {
        number(ui, "Position cutoff", "Lower is smoother at rest", &mut raw.position_cutoff, CUTOFF_RANGE, " Hz", 2);
        number(ui, "Position speed coefficient", "Higher follows motion faster, in Hz per mm/s", &mut raw.position_speed, SPEED_RANGE, "", 3);
    }
    number(ui, "Rotation cutoff", "Lower is smoother at rest. 0 leaves rotation as it is", &mut raw.rotation_cutoff, CUTOFF_RANGE, " Hz", 2);
    number(ui, "Rotation speed coefficient", "Higher follows turns faster, in Hz per mrad/s", &mut raw.rotation_speed, SPEED_RANGE, "", 3);
    if raw.position_filter == PositionFilter::Kalman || n.ignore_jumps {
        power(ui, "Process noise", "How much the filter expects motion to change (m²/s³)", &mut raw.process_noise, PROCESS_NOISE_RANGE, 4);
        power(ui, "Measurement noise", "Variance of a single measured position (m²)", &mut raw.measurement_noise, MEASUREMENT_NOISE_RANGE, 8);
    }
    if n.ignore_jumps {
        number(ui, "Largest turn", "Larger turns between two poses are left out", &mut raw.max_turn_degrees, TURN_RANGE, "°", 0);
        let about = "Poses more standard deviations from where they were expected are left out";
        number(ui, "Outlier threshold", about, &mut raw.outlier_threshold, OUTLIER_RANGE, "", 1);
    }
}

fn switch(ui: &mut Ui, title: &str, about: &str, hint: &str, on: &mut bool) {
    widgets::setting_row_hint(ui, title, about, hint, |ui| widgets::toggle(ui, on));
}

fn percent(ui: &mut Ui, title: &str, about: &str, value: &mut f32) {
    widgets::setting_row(ui, title, about, |ui| ui.add(widgets::slider(value, 0.0..=1.0).percent()));
}

fn number(ui: &mut Ui, title: &str, about: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, unit: &str, decimals: usize) {
    widgets::setting_row(ui, title, about, |ui| ui.add(widgets::slider(value, range).suffix(unit).decimals(decimals)));
}

fn power(ui: &mut Ui, title: &str, about: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, decimals: usize) {
    widgets::setting_row(ui, title, about, |ui| ui.add(widgets::slider(value, range).decimals(decimals).logarithmic()));
}
