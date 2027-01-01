//! What the panels look like.
//!
//! Every panel is a function of an egui context and a [`State`].  It draws
//! itself and notes down what the user wants as [`Action`]s; nothing in here
//! knows about headsets or the runtime, so the same panels can be shown in a
//! window.
//!
//! Sizes are points.  At the normal size and distance about 14 points are
//! one degree of the user's view, which is what the sizes of text and
//! buttons were chosen by: nothing that has to be read is smaller than 13
//! points, and nothing that has to be hit is smaller than 36.

mod bar;
mod controls;
mod desktop;
mod header;
mod keyboard;
#[cfg(test)]
mod layout_tests;
mod library;
mod notice;
mod playing;
mod popover;
mod rail;
mod room;
mod rows;
mod settings;
mod strip;
mod widgets;

use std::collections::HashMap;

use egui::{pos2, CornerRadius, Frame, Id, Rect, ViewportId};
use openvrx_brand::elements::Element;
use openvrx_brand::styled;
use openvrx_brand::theme::{self, palette};

pub use bar::{bar, HANDLE, INLINE_PAGES};
pub use controls::{controls, has_controls};
pub use keyboard::keyboard;
pub use library::SHELF;
pub use notice::notice;
pub use popover::popover;
pub use rail::rail;
pub use strip::{strip, STRIP_HANDLE, STRIP_PLACE};

use crate::placement::PANEL;
use crate::state::{Action, Page, State};

/// Space between a panel's edge and what is on it.
pub(crate) const MARGIN: f32 = 24.0;
/// Height of the line at the top of the main panel.
pub(crate) const HEADER: f32 = 42.0;
/// The part of the main panel that the desktop and the pages of other
/// programs fill: all of it.
pub const PAGE_AREA: Rect = Rect { min: pos2(0.0, 0.0), max: pos2(PANEL.x, PANEL.y) };

/// Name under which the used part of a menu's panel is marked.  The rest of
/// it is empty, and a pointer goes through it.
pub const POPOVER_PLACE: &str = "popover";
/// The same for the pages on the rail.
pub const RAIL_PLACE: &str = "rail";
/// The same for the plates of the bar, down to its handle.
pub const BAR_PLACE: &str = "bar";
/// The same for the buttons below the main panel.
pub const CONTROLS_PLACE: &str = "controls";
/// The same for the keyboard.
pub const KEYBOARD_PLACE: &str = "keyboard";

/// Things the user can touch, and where they are.
#[derive(Debug, Clone, Default)]
pub struct Marks {
    /// By name, in points.  Only the part that can be seen.
    pub places: HashMap<String, Rect>,
    /// The one the pointer is on.
    pub hovered: Option<String>,
    /// Where something can be clicked now, for [`crate::snap`].
    pub buttons: Vec<Rect>,
    /// What the user has just switched a switch to.
    pub switched: Option<bool>,
}

#[derive(Clone, Default)]
struct AllMarks(HashMap<ViewportId, Marks>);

fn marks_id() -> Id {
    Id::new("openvrx dashboard marks")
}

/// Forget what was where, before a panel is drawn.
fn begin(ctx: &egui::Context) {
    let view = ctx.viewport_id();
    ctx.data_mut(|d| d.get_temp_mut_or_default::<AllMarks>(marks_id()).0.insert(view, Marks::default()));
}

pub(crate) fn mark(ctx: &egui::Context, name: &str, rect: Rect, hovered: bool) {
    let view = ctx.viewport_id();
    ctx.data_mut(|d| {
        let marks = d.get_temp_mut_or_default::<AllMarks>(marks_id()).0.entry(view).or_default();
        marks.places.insert(name.to_owned(), rect);
        if hovered {
            marks.hovered = Some(name.to_owned());
        }
    });
}

/// Note down a place that can be clicked.
pub(crate) fn mark_button(ctx: &egui::Context, rect: Rect) {
    let view = ctx.viewport_id();
    ctx.data_mut(|d| d.get_temp_mut_or_default::<AllMarks>(marks_id()).0.entry(view).or_default().buttons.push(rect));
}

/// Note down that the user switched something.
pub(crate) fn mark_switched(ctx: &egui::Context, on: bool) {
    let view = ctx.viewport_id();
    ctx.data_mut(|d| d.get_temp_mut_or_default::<AllMarks>(marks_id()).0.entry(view).or_default().switched = Some(on));
}

/// What was switched on the panel that is being drawn.
pub(crate) fn switched(ctx: &egui::Context) -> Option<bool> {
    let view = ctx.viewport_id();
    ctx.data_mut(|d| d.get_temp_mut_or_default::<AllMarks>(marks_id()).0.get(&view)?.switched)
}

/// Where the things on a panel were when it was drawn last.
pub fn marks(ctx: &egui::Context, view: ViewportId) -> Marks {
    ctx.data(|d| d.get_temp::<AllMarks>(marks_id())).and_then(|all| all.0.get(&view).cloned()).unwrap_or_default()
}

/// Set up a context for the dashboard: the look, and what only matters for
/// hands that point from afar.
pub fn prepare(ctx: &egui::Context, appearance: &openvrx_brand::look::Appearance, fonts: bool) {
    if fonts {
        let report = theme::install_look(ctx, appearance);
        tracing::debug!(?report, "fonts loaded");
    } else {
        theme::apply_look(ctx, appearance);
    }
    ctx.options_mut(|o| {
        // Hands tremble: a click may wander farther than with a mouse, and
        // take longer.
        o.input_options.max_click_dist = 22.0;
        o.input_options.max_click_duration = 10.0;
    });
    ctx.all_styles_mut(|style| {
        style.spacing.scroll.bar_width = 12.0;
        style.spacing.scroll.floating_width = 5.0;
        style.spacing.scroll.dormant_handle_opacity = 0.5;
        style.spacing.scroll.floating_allocated_width = 0.0;
        style.interaction.interact_radius = 4.0;
    });
}

/// A panel's background.
fn backdrop(ctx: &egui::Context) -> CornerRadius {
    let p = palette();
    let s = styled::of(Element::DashPanel);
    let rect = ctx.screen_rect();
    let corner = s.corner(8);
    let painter = ctx.layer_painter(egui::LayerId::background());
    let edge = egui::Stroke::new(s.border_width(1.0), s.border(p.stroke));
    painter.rect(rect.shrink(1.0), corner, s.fill(p.bg0), edge, egui::StrokeKind::Inside);
    corner
}

/// Run `add` on the whole of a panel, without any margins.
fn whole<R>(ctx: &egui::Context, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::CentralPanel::default().frame(Frame::NONE).show(ctx, add).inner
}

/// The main panel.
pub fn panel(ctx: &egui::Context, state: &State, act: &mut Vec<Action>) {
    begin(ctx);
    backdrop(ctx);
    whole(ctx, |ui| {
        let pictured = matches!(state.page, Page::Desktop | Page::Other(_));
        if !pictured {
            header::header(ui, state, act);
        }
        let body = Rect::from_min_max(pos2(0.0, if pictured { 0.0 } else { HEADER }), PANEL.to_pos2());
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt(page_salt(state.page)));
        ui.set_clip_rect(body.shrink2(egui::vec2(2.0, 2.0)));
        match state.page {
            Page::Library => library::library(&mut ui, state, act),
            Page::Playing => playing::playing(&mut ui, state, act),
            Page::Desktop => desktop::desktop(&mut ui, state, act),
            Page::Room => room::room(&mut ui, state, act),
            Page::Settings(section) => settings::settings(&mut ui, state, section, act),
            Page::Other(_) => desktop::other(&mut ui, state),
        }
        if let Some(problem) = &state.problem {
            notice::problem(&ui, problem, act);
        }
    });
}

/// Each page keeps its own scroll position.
fn page_salt(page: Page) -> &'static str {
    match page {
        Page::Library => "library",
        Page::Playing => "playing",
        Page::Desktop => "desktop",
        Page::Room => "room",
        Page::Settings(_) => "settings",
        Page::Other(_) => "other",
    }
}
