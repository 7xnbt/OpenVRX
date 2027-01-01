//! The groups about colors.

use egui::{Layout, RichText, Ui};
use openvrx_brand::color::{Mode, Swatches};
use openvrx_brand::look::{Look, RoleColors, StatusColors};
use openvrx_brand::theme::{font, palette, Palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};

use super::{editors, PageCtx};
use crate::platform;
use crate::prefs::{AutoMode, Follow, Prefs, TimeOfDay};

// ---------------------------------------------------------------------------
// Light and dark

pub fn reset_mode(prefs: &mut Prefs) {
    prefs.auto_mode = AutoMode::default();
    prefs.set_look(Look { mode: Look::default().mode, ..prefs.look.clone() });
}

pub fn show_mode(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    widgets::setting_row(ui, "Appearance", "", |ui| {
        let mut mode = ctx.prefs.look.mode;
        if widgets::segmented(ui, "mode", &mut mode, &[(Mode::Light, "Light"), (Mode::Dark, "Dark")]).changed() {
            ctx.prefs.choose_mode(mode);
        }
    });
    let auto = &mut ctx.prefs.auto_mode;
    widgets::setting_row(ui, "Change by itself", "", |ui| {
        ui.add_enabled_ui(platform::AUTO_MODE_SUPPORTED, |ui| {
            let options = Follow::ALL.map(|follow| (follow, follow.label()));
            widgets::dropdown(ui, "follow", &mut auto.follow, &options);
        });
    });
    match auto.follow {
        Follow::Off => {}
        Follow::Windows => {
            if platform::system_mode().is_none() {
                let system = if cfg!(windows) { "Windows" } else { "The desktop" };
                let text = format!("{system} doesn't say whether apps should be light or dark, so nothing changes.");
                widgets::callout(ui, icons::WARNING, Tone::Warn, &text);
            }
        }
        Follow::Schedule => {
            time_row(ui, "Light from", &mut auto.light_from);
            time_row(ui, "Dark from", &mut auto.dark_from);
            if auto.light_from == auto.dark_from {
                widgets::callout(ui, icons::INFO, Tone::Info, "Both are the same time, so nothing changes.");
            }
        }
    }
}

/// The same in one line, for another page: light, dark, or what
/// [`AutoMode`] decides.
pub fn mode_line(ui: &mut Ui, prefs: &mut Prefs) {
    let auto = &prefs.auto_mode;
    let help = match auto.follow {
        Follow::Off => String::new(),
        Follow::Windows => Follow::Windows.label().to_owned(),
        Follow::Schedule => format!("Light from {}, dark from {}", auto.light_from, auto.dark_from),
    };
    let choices = [(Some(Mode::Light), "Light"), (Some(Mode::Dark), "Dark"), (None, "Automatic")];
    let choices = if platform::AUTO_MODE_SUPPORTED { &choices[..] } else { &choices[..2] };
    let mut choice = Some(prefs.look.mode).filter(|_| auto.follow == Follow::Off);
    widgets::setting_row(ui, "Light or dark", &help, |ui| {
        if widgets::segmented(ui, "mode-line", &mut choice, choices).changed() {
            match choice {
                Some(mode) => prefs.choose_mode(mode),
                // Not every desktop says what it uses.
                None if platform::system_mode().is_none() => prefs.auto_mode.follow = Follow::Schedule,
                None => prefs.auto_mode.follow = Follow::Windows,
            }
        }
    });
}

/// A time of day in steps of a quarter of an hour.
fn time_row(ui: &mut Ui, title: &str, time: &mut TimeOfDay) {
    const STEP: i32 = 15;
    widgets::setting_row(ui, title, "", |ui| {
        widgets::control_line(ui, |ui| {
            if widgets::icon_button(ui, icons::PLUS, "Later").clicked() {
                *time = time.moved(STEP);
            }
            ui.label(RichText::new(time.to_string()).font(font::semibold(14.0)).color(palette().text_strong));
            if widgets::icon_button(ui, icons::MINUS, "Earlier").clicked() {
                *time = time.moved(-STEP);
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Accent

pub fn reset_accent(prefs: &mut Prefs) {
    prefs.look.accent = None;
}

pub fn show_accent(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let look = &mut ctx.prefs.look;
    let automatic = match look.mode {
        Mode::Light => look.swatches.slate,
        Mode::Dark => look.swatches.sky,
    };
    let detail = "For buttons, links and what is selected";
    editors::optional_color(ui, "Accent", detail, &mut look.accent, automatic);
    // What it looks like in use; neither can be clicked.
    let p = Palette::of(look);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Looks like").font(font::regular(12.5)).color(p.text_dim));
        example_button(ui, &p, "Button");
        ui.label(RichText::new("a link").color(p.accent_text));
    });
}

/// The shape of a button in a palette's accent.
fn example_button(ui: &mut Ui, p: &Palette, text: &str) {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font::semibold(13.0), p.accent_ink);
    let (rect, _) = ui.allocate_exact_size(galley.size() + egui::vec2(24.0, 10.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, metrics::corner(8), p.accent);
    ui.painter().galley(rect.center() - galley.size() * 0.5, galley, p.accent_ink);
}

/// A color at the right end of a line and its words before it.  The color has
/// the room it needs, whatever the size of the text.
fn color_line<R>(ui: &mut Ui, field: impl FnOnce(&mut Ui) -> R, words: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            field(ui);
            ui.with_layout(Layout::left_to_right(egui::Align::Center), words);
        });
    });
}

/// What a color is for, cut short where there is no room.
fn meaning(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(font::regular(12.5)).color(palette().text_dim)).truncate());
}

// ---------------------------------------------------------------------------
// Palette

pub fn reset_palette(prefs: &mut Prefs) {
    prefs.set_look(Look { swatches: Swatches::COASTAL, ..prefs.look.clone() });
}

pub fn show_palette(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    const ROLES: [&str; 6] = ["warm highlights", "neutral surfaces", "soft accents", "backgrounds", "bright accents", "main accent and text"];
    let p = palette();
    let mut swatches = ctx.prefs.look.swatches;
    for ((name, color), role) in swatches.named_mut().into_iter().zip(ROLES) {
        color_line(ui, |ui| editors::color_field(ui, name, color), |ui| {
            ui.label(RichText::new(name).font(font::semibold(13.0)).color(p.text_strong));
            meaning(ui, role);
        });
    }
    if swatches != ctx.prefs.look.swatches {
        // The status window's stock colors come from these.
        ctx.prefs.set_look(Look { swatches, ..ctx.prefs.look.clone() });
    }
}

// ---------------------------------------------------------------------------
// Status

pub fn reset_status(prefs: &mut Prefs) {
    prefs.look.status_colors = StatusColors::STANDARD;
}

pub fn show_status(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let colors = &mut ctx.prefs.look.status_colors;
    ui.horizontal_wrapped(|ui| {
        for (name, set, hint) in [
            ("Standard", StatusColors::STANDARD, "Green, amber, coral and blue"),
            (
                "Safe for color-blind people",
                StatusColors::COLOR_BLIND_SAFE,
                "Turquoise, yellow, dark red and violet, which also differ in brightness",
            ),
        ] {
            let used = *colors == set;
            let button = if used { Btn::secondary(name).icon(icons::CHECK) } else { Btn::secondary(name) };
            if ui.add(button.small()).on_hover_text(hint).clicked() {
                *colors = set;
            }
        }
    });
    ui.add_space(4.0);
    for (name, what, color, shown) in [
        ("Good", "connected, tracking", &mut colors.ok, p.ok),
        ("Attention", "low battery, tracking lost", &mut colors.warn, p.warn),
        ("Wrong", "errors", &mut colors.bad, p.bad),
        ("Information", "anything else to know", &mut colors.info, p.info),
    ] {
        color_line(ui, |ui| editors::color_field(ui, name, color), |ui| {
            // As it is used, which can be a little darker or lighter.
            ui.label(RichText::new(icons::CIRCLE).font(font::icon(12.0)).color(shown));
            ui.label(RichText::new(name).font(font::semibold(13.0)).color(shown));
            meaning(ui, what);
        });
    }
}

// ---------------------------------------------------------------------------
// Devices

pub fn reset_devices(prefs: &mut Prefs) {
    prefs.look.role_colors = RoleColors::default();
}

pub fn show_devices(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let look = &mut ctx.prefs.look;
    let stock = Palette::of(&Look { role_colors: RoleColors::default(), ..look.clone() });
    let roles = &mut look.role_colors;
    for (name, color, automatic) in [
        ("Headset", &mut roles.headset, stock.hmd),
        ("Left controller", &mut roles.left, stock.left),
        ("Right controller", &mut roles.right, stock.right),
        ("Trackers", &mut roles.tracker, stock.tracker),
        ("Base stations", &mut roles.station, stock.station),
    ] {
        editors::optional_color(ui, name, "", color, openvrx_brand::theme::rgb(automatic));
    }
    ui.label(
        RichText::new("The device icons can have these colors too: Icons → All device icons → By device.")
            .font(font::regular(12.5))
            .color(palette().text_dim),
    );
}

#[cfg(test)]
mod tests {
    use egui::{pos2, vec2, CentralPanel, Pos2, RawInput, Rect, Sense};

    use super::*;

    #[test]
    fn long_words_leave_the_color_its_room() {
        const FIELD: f32 = 90.0;
        let ctx = egui::Context::default();
        openvrx_brand::theme::install_fonts(&ctx);
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(260.0, 200.0)));
        let (mut field, mut words) = (Rect::NOTHING, Rect::NOTHING);
        for _ in 0..2 {
            let input = RawInput { screen_rect, ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    color_line(
                        ui,
                        |ui| field = ui.allocate_exact_size(vec2(FIELD, 20.0), Sense::hover()).0,
                        |ui| {
                            meaning(ui, "far more words than there is room for beside this color");
                            words = ui.min_rect();
                        },
                    );
                });
            });
        }
        assert_eq!(field.width(), FIELD);
        assert!(words.width() > 50.0 && words.right() <= field.left(), "{words} beside {field}");
        assert!(Rect::from_min_max(pos2(0.0, 0.0), pos2(260.0, 200.0)).contains_rect(field), "{field}");
    }
}
