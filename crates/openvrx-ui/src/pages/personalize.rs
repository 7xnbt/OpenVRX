//! Personalize: how everything looks and what is shown, in groups that can
//! be searched and reset one by one.
//!
//! [`GROUPS`] lists every group once: where it is, the words it is found by,
//! what draws it and what its defaults are.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use egui::{RichText, Ui};
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::{icons, metrics};
use openvrx_brand::widgets::{self, Btn};

use super::{two_columns, PageCtx};
use crate::app::AppAction;
use crate::prefs::Prefs;

mod backgrounds;
mod button_icons;
mod colors;
mod device_icons;
pub(crate) mod device_models;
mod dome;
pub(super) mod editors;
mod elements;
mod example;
mod headset_surroundings;
mod notices;
mod status_window;
mod surroundings;
mod text;
mod themes;

use editors::Pick;

/// The lines about the look that General has too.
pub(super) fn lines(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    colors::mode_line(ui, ctx.prefs);
    themes::line(ui, ctx);
    text::size_line(ui, ctx.prefs);
}

/// A part of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    Themes,
    Colors,
    Text,
    StatusWindow,
    Icons,
    Notifications,
    Surroundings,
    Elements,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Themes,
        Section::Colors,
        Section::Text,
        Section::StatusWindow,
        Section::Icons,
        Section::Notifications,
        Section::Surroundings,
        Section::Elements,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Section::Themes => "Themes",
            Section::Colors => "Colors",
            Section::Text => "Text and layout",
            Section::StatusWindow => "Status window",
            Section::Icons => "Icons",
            Section::Notifications => "Notifications",
            Section::Surroundings => "Surroundings",
            Section::Elements => "Every element",
        }
    }
}

/// Settings that belong together, on a card of their own.
struct Group {
    section: Section,
    icon: &'static str,
    title: &'static str,
    detail: &'static str,
    /// Words it is found by besides its title, its detail and its section.
    words: &'static str,
    show: fn(&mut Ui, &mut PageCtx<'_>),
    /// Gives its settings their defaults; `None` when it has no settings.
    reset: Option<fn(&mut Prefs)>,
}

static GROUPS: &[Group] = &[
    Group {
        section: Section::Themes,
        icon: icons::SWATCHES,
        title: "Themes",
        detail: "Colors, corners, font, the status window and the surroundings in one click",
        words: "look style skin preset dark light high contrast",
        show: themes::show,
        reset: None,
    },
    Group {
        section: Section::Themes,
        icon: icons::FLOPPY_DISK,
        title: "Your themes",
        detail: "Keep the look you have now, or take it to another PC",
        words: "save name library export import share file rename delete",
        show: themes::show_library,
        reset: None,
    },
    Group {
        section: Section::Colors,
        icon: icons::CIRCLE_HALF,
        title: "Light and dark",
        detail: "For every OpenVRX window",
        words: "mode night day automatic schedule time windows",
        show: colors::show_mode,
        reset: Some(colors::reset_mode),
    },
    Group {
        section: Section::Colors,
        icon: icons::PAINT_BRUSH,
        title: "Accent color",
        detail: "Buttons, links and what is selected",
        words: "colour highlight",
        show: colors::show_accent,
        reset: Some(colors::reset_accent),
    },
    Group {
        section: Section::Colors,
        icon: icons::PALETTE,
        title: "Palette",
        detail: "Six colors the whole interface is built from",
        words: "colour swatches base sand taupe sage ice sky slate background",
        show: colors::show_palette,
        reset: Some(colors::reset_palette),
    },
    Group {
        section: Section::Colors,
        icon: icons::TRAFFIC_SIGNAL,
        title: "Status colors",
        detail: "What is fine, what needs attention and what is wrong",
        words: "colour blind blindness deuteranopia protanopia accessibility good ok warning error information green yellow red",
        show: colors::show_status,
        reset: Some(colors::reset_status),
    },
    Group {
        section: Section::Colors,
        icon: icons::GAME_CONTROLLER,
        title: "Device colors",
        detail: "Tell devices apart on maps, graphs and lists",
        words: "colour role headset left right controller tracker base station",
        show: colors::show_devices,
        reset: Some(colors::reset_devices),
    },
    Group {
        section: Section::Text,
        icon: icons::TEXT_AA,
        title: "Text",
        detail: "Size and font of every window",
        words: "typeface family letters large small readable scale",
        show: text::show_text,
        reset: Some(text::reset_text),
    },
    Group {
        section: Section::Text,
        icon: icons::LAYOUT,
        title: "Shape and spacing",
        detail: "How round and how close together things are",
        words: "corners rounded sharp density compact roomy layout",
        show: text::show_shape,
        reset: Some(text::reset_shape),
    },
    Group {
        section: Section::Text,
        icon: icons::MAGNIFYING_GLASS_PLUS,
        title: "Size and motion",
        detail: "For every OpenVRX window",
        words: "zoom scale interface dpi animation reduce accessibility",
        show: text::show_size,
        reset: Some(text::reset_size),
    },
    Group {
        section: Section::StatusWindow,
        icon: icons::LIST_CHECKS,
        title: "What it shows",
        detail: "Its title, its icons and their order",
        words: "name battery bar hide devices order performance graph always on top",
        show: status_window::show_content,
        reset: Some(status_window::reset_content),
    },
    Group {
        section: Section::StatusWindow,
        icon: icons::SWATCHES,
        title: "Ready-made styles",
        detail: "Change only the status window, in the colors of your palette",
        words: "preset glass skin",
        show: status_window::show_styles,
        reset: None,
    },
    Group {
        section: Section::StatusWindow,
        icon: icons::GRADIENT,
        title: "Background",
        detail: "Of the status window, and of more if you like",
        words: "colour gradient picture image wallpaper photo menu menus sidebar animated",
        show: status_window::show_background,
        reset: Some(status_window::reset_background),
    },
    Group {
        section: Section::StatusWindow,
        icon: icons::SQUARE,
        title: "Shape and text",
        detail: "Corners, border, shadow and text color",
        words: "round radius outline opacity transparent see-through colour",
        show: status_window::show_shape,
        reset: Some(status_window::reset_shape),
    },
    Group {
        section: Section::StatusWindow,
        icon: icons::VIRTUAL_REALITY,
        title: "Logo",
        detail: "The headset-and-gear mark",
        words: "gear spin turn gradient colour size lens",
        show: status_window::show_logo,
        reset: Some(status_window::reset_logo),
    },
    Group {
        section: Section::Icons,
        icon: icons::IMAGE,
        title: "Each device icon",
        detail: "Your own pictures, colors and sizes",
        words: "replace custom picture image photo png svg gif logo single one headset controller tracker base station lighthouse serial",
        show: device_icons::show,
        reset: Some(device_icons::reset),
    },
    Group {
        section: Section::Icons,
        icon: icons::SQUARES_FOUR,
        title: "All device icons",
        detail: "Colors, size and movement",
        words: "steamvr colour tint gradient spacing blink green role animate animation move breathe pulse bob sway wave",
        show: status_window::show_icons,
        reset: Some(status_window::reset_icons),
    },
    Group {
        section: Section::Icons,
        icon: icons::CURSOR_CLICK,
        title: "Buttons and pages",
        detail: "The icons of the dashboard and of these settings",
        words: "replace custom own picture image photo png svg gif logo button rail bar sidebar menu colour size library room power camera",
        show: button_icons::show,
        reset: Some(button_icons::reset),
    },
    Group {
        section: Section::Notifications,
        icon: icons::BELL,
        title: "Notifications",
        detail: "Problems and low batteries; with \u{201C}Everything\u{201D}, devices that come and go too",
        words: "toast popup message level errors warnings corner place time duration seconds",
        show: notices::show_notices,
        reset: Some(notices::reset_notices),
    },
    Group {
        section: Section::Notifications,
        icon: icons::SPEAKER_HIGH,
        title: "Sound",
        detail: "What a notification sounds like",
        words: "beep wav audio mute silent quiet",
        show: notices::show_sound,
        reset: Some(notices::reset_sound),
    },
    Group {
        section: Section::Surroundings,
        icon: icons::MOUNTAINS,
        title: "Scene",
        detail: "What is around you in the VR View when no app is running",
        words: "environment background sky brightness panorama picture aurora mountains stars sea coast dunes lake mist plain \
                scale size larger smaller dome distance camera height",
        show: surroundings::show_scene,
        reset: Some(surroundings::reset_scene),
    },
    Group {
        section: Section::Surroundings,
        icon: icons::PALETTE,
        title: "Colors",
        detail: "Of the horizon and the ground",
        words: "environment colour horizon ground black",
        show: surroundings::show_colors,
        reset: Some(surroundings::reset_colors),
    },
    Group {
        section: Section::Surroundings,
        icon: icons::GRID_FOUR,
        title: "Floor and devices",
        detail: "Grid, play area and your hardware",
        words: "environment lines meters spacing boundary models controllers",
        show: surroundings::show_floor,
        reset: Some(surroundings::reset_floor),
    },
    Group {
        section: Section::Surroundings,
        icon: icons::VIRTUAL_REALITY,
        title: "In the headset",
        detail: "Around you when no application runs",
        words: "environment ground horizon grid panorama background brightness same scale size larger smaller dome distance camera height",
        show: headset_surroundings::show,
        reset: None,
    },
    Group {
        section: Section::Surroundings,
        icon: icons::GAME_CONTROLLER,
        title: "Device models in the headset",
        detail: "Which ones show, their opacity, tint and reflections",
        words: "render model controller tracker base station lighthouse transparent see through color tint hide light shiny gloss reflections",
        show: device_models::show,
        reset: None,
    },
    Group {
        section: Section::Elements,
        icon: icons::SLIDERS_HORIZONTAL,
        title: "Settings and controls",
        detail: "Each kind of thing in the settings on its own",
        words: "element single every button card sidebar slider switch text box tooltip scroll focus page title",
        show: elements::show_app,
        reset: Some(elements::reset_app),
    },
    Group {
        section: Section::Elements,
        icon: icons::APP_WINDOW,
        title: "Status window and other windows",
        detail: "Its title and button, menus, notifications, the start-up animation",
        words: "element single every menu toast notification splash start",
        show: elements::show_windows,
        reset: Some(elements::reset_windows),
    },
    Group {
        section: Section::Elements,
        icon: icons::VIRTUAL_REALITY,
        title: "Dashboard in the headset",
        detail: "Panels, bar, keyboard, pointer and notices",
        words: "element single every vr laser beam cursor keyboard key tile library bar popover",
        show: elements::show_dashboard,
        reset: Some(elements::reset_dashboard),
    },
];

impl Group {
    /// Whether every word of a search in lowercase is found here.
    fn matches(&self, query: &str) -> bool {
        let text = [self.title, self.detail, self.section.label(), self.words].join(" ").to_lowercase();
        query.split_whitespace().all(|word| text.contains(word))
    }

    /// Whether one of its settings isn't at its default.
    fn is_changed(&self, prefs: &Prefs) -> bool {
        self.reset.is_some_and(|reset| {
            let mut stock = prefs.clone();
            reset(&mut stock);
            stock != *prefs
        })
    }
}

/// Every group for the search across all settings: its section, its title,
/// and what else it is found by.
pub(super) fn groups() -> impl Iterator<Item = (Section, &'static str, [&'static str; 3])> {
    GROUPS.iter().map(|group| (group.section, group.title, [group.detail, group.section.label(), group.words]))
}

/// What can be taken back.
struct Undo {
    /// What happened.
    text: String,
    /// The preferences before and after it.
    before: Prefs,
    after: Prefs,
    /// A theme was applied, not something reset.
    theme: bool,
}

/// Personalize page state.
#[derive(Default)]
pub struct State {
    section: Section,
    search: String,
    undo: Option<Undo>,
    /// The file dialog that is open, and what for.
    picker: Option<(Pick, Receiver<Option<PathBuf>>)>,
    /// Pictures that are being read, and what for.
    importing: Vec<(Pick, Receiver<Result<PathBuf, String>>)>,
    /// What came of the last file that was chosen or written.
    message: Option<(Tone, String)>,
    themes: themes::State,
    text: text::State,
    status: status_window::State,
    device_icons: device_icons::State,
    button_icons: button_icons::State,
    notices: notices::State,
    surroundings: surroundings::State,
    elements: elements::State,
}

impl State {
    /// Show a section.
    pub fn go(&mut self, section: Section) {
        if section != self.section {
            self.message = None;
        }
        self.section = section;
        self.search.clear();
    }

    /// Show the settings of one device's icon.
    pub fn go_to_icon(&mut self, serial: &str) {
        self.go(Section::Icons);
        self.device_icons.target = device_icons::Target::Device(serial.to_owned());
    }

    /// Search for something (used by the screenshot tour).  When that is
    /// one single element, its settings are opened.
    pub fn search(&mut self, text: &str) {
        text.clone_into(&mut self.search);
        self.elements.open_only(&text.to_lowercase());
    }
}

/// The buttons beside the page's title.
pub fn header(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let mut stock = ctx.prefs.clone();
    stock.personalize_like(&Prefs::default());
    let changed = stock != *ctx.prefs;
    let button = Btn::secondary("Reset everything").icon(icons::ARROW_COUNTER_CLOCKWISE);
    let response = ui.add_enabled(changed, button).on_hover_text("Make OpenVRX look as it did when it was new. Your saved themes stay.");
    if response.on_disabled_hover_text("Nothing is changed.").clicked() {
        change(ctx, "Everything on this page has its defaults again.", false, |prefs| *prefs = stock);
        ctx.actions.push(AppAction::SavePrefs);
    }
}

/// Change the preferences in a way that can be taken back.
fn change(ctx: &mut PageCtx<'_>, text: impl Into<String>, theme: bool, apply: impl FnOnce(&mut Prefs)) {
    let state = &mut ctx.state.personalize;
    // Somebody who looks through the themes wants back what they had before
    // the first of them.
    let before = match state.undo.take() {
        Some(last) if theme && last.theme && last.after == *ctx.prefs => last.before,
        _ => ctx.prefs.clone(),
    };
    apply(ctx.prefs);
    ctx.prefs.sanitize();
    state.undo = Some(Undo { text: text.into(), before, after: ctx.prefs.clone(), theme });
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let before = ctx.prefs.clone();
    editors::poll_picker(ctx);
    editors::keep_awake(ui, &ctx.state.personalize);

    let state = &mut ctx.state.personalize;
    ui.horizontal(|ui| {
        ui.label(RichText::new(icons::MAGNIFYING_GLASS).font(font::icon(16.0)).color(palette().text_dim));
        // Room for the button, whose size depends on the text size.
        let clear = if state.search.is_empty() { 0.0 } else { font::grown(48.0) + ui.spacing().item_spacing.x };
        let width = (ui.available_width() - clear).max(60.0);
        ui.add(widgets::text_field(&mut state.search, "Search these settings").desired_width(width));
        if !state.search.is_empty() && widgets::icon_button(ui, icons::X, "Show all settings again").clicked() {
            state.search.clear();
        }
    });
    let query = state.search.trim().to_lowercase();
    let sections = Section::ALL.map(|section| (section, section.label()));
    if query.is_empty() {
        let mut section = state.section;
        if widgets::chips(ui, "personalize-sections", &mut section, &sections).changed() {
            state.go(section);
        }
    }
    undo_strip(ui, ctx);
    message(ui, ctx);

    let groups: Vec<&Group> = if query.is_empty() {
        let section = ctx.state.personalize.section;
        match section {
            Section::StatusWindow | Section::Icons => status_window::preview(ui, ctx),
            Section::Surroundings => surroundings::preview(ui, ctx),
            _ => {}
        }
        GROUPS.iter().filter(|group| group.section == section).collect()
    } else {
        GROUPS.iter().filter(|group| group.matches(&query)).collect()
    };
    // Single elements are found by their own names too.
    let elements_found = !query.is_empty() && elements::any_found(&query);
    if groups.is_empty() && !elements_found {
        let text = "Try a word like “font”, “battery”, “dark” or “corner”.";
        widgets::empty_state(ui, icons::MAGNIFYING_GLASS, "Nothing here is called that", text);
    }
    if elements_found {
        widgets::card(ui, |ui| {
            let detail = "Every element · what matches your search";
            widgets::card_header(ui, icons::SLIDERS_HORIZONTAL, "Single elements", Some(detail), |_| {});
            ui.add_space(4.0);
            elements::show_found(ui, ctx, &query);
        });
        ui.add_space(metrics::gap(8.0));
    }
    let (left, right) = groups.split_at(groups.len().div_ceil(2));
    let found = !query.is_empty();
    two_columns(
        ui,
        0.5,
        ctx,
        |ui, ctx| left.iter().for_each(|group| card(ui, ctx, group, found)),
        |ui, ctx| right.iter().for_each(|group| card(ui, ctx, group, found)),
    );

    ctx.prefs.sanitize();
    if *ctx.prefs != before {
        ctx.actions.push(AppAction::SavePrefs);
    }
}

/// Draw a group.  One that was `found` says where it is.
fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>, group: &Group, found: bool) {
    widgets::card(ui, |ui| {
        let detail = if found { format!("{} · {}", group.section.label(), group.detail) } else { group.detail.to_owned() };
        let mut reset = false;
        widgets::card_header(ui, group.icon, group.title, Some(&detail), |ui| {
            if group.is_changed(ctx.prefs) {
                let button = Btn::ghost("Reset").icon(icons::ARROW_COUNTER_CLOCKWISE).small();
                reset = ui.add(button).on_hover_text("Back to the defaults of this group").clicked();
            }
        });
        if let Some(to_stock) = group.reset.filter(|_| reset) {
            change(ctx, format!("“{}” has its defaults again.", group.title), false, to_stock);
        }
        ui.add_space(8.0);
        ui.push_id((group.section.label(), group.title), |ui| (group.show)(ui, ctx));
    });
}

/// What was just changed all at once, with a way back.
fn undo_strip(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let Some(undo) = &ctx.state.personalize.undo else { return };
    let p = palette();
    let (mut back, mut close) = (false, false);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(icons::CHECK_CIRCLE).font(font::icon(16.0)).color(p.ok));
        ui.label(RichText::new(&undo.text).color(p.text));
        let (label, hint) = if undo.theme {
            ("Go back", "Everything looks as it did before you tried themes")
        } else {
            ("Undo", "Changes you made since then are undone too")
        };
        back = ui.add(Btn::secondary(label).icon(icons::ARROW_U_UP_LEFT).small()).on_hover_text(hint).clicked();
        close = widgets::icon_button(ui, icons::X, "Keep it this way").clicked();
    });
    if back || close {
        if let Some(undo) = ctx.state.personalize.undo.take().filter(|_| back) {
            ctx.prefs.personalize_like(&undo.before);
        }
    }
}

/// What came of the last file that was chosen or written.
fn message(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let Some((tone, text)) = &ctx.state.personalize.message else { return };
    let icon = match tone {
        Tone::Ok => icons::CHECK_CIRCLE,
        Tone::Warn => icons::WARNING,
        _ => icons::WARNING_CIRCLE,
    };
    widgets::callout(ui, icon, *tone, text);
}

#[cfg(test)]
mod tests;
