//! OpenVRX's own icons as the user wants them: those of the dashboard's
//! buttons and of the pages in the settings.  Devices have theirs in
//! [`super::device_icons`].

use std::path::PathBuf;

use egui::{vec2, Color32, RichText, Sense, Stroke, StrokeKind, Ui};
use openvrx_brand::elements::Element;
use openvrx_brand::icon_paint::{self, Button};
use openvrx_brand::own_icon::{IconArea, IconPlace, OwnIcon, Shape};
use openvrx_brand::theme::{self, font, mix, palette, rgb, Palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics, styled};

use super::editors::{self, Pick};
use super::PageCtx;
use crate::prefs::Prefs;

/// What the group remembers.
pub struct State {
    /// The icon that is changed.
    pub(super) place: IconPlace,
}

impl Default for State {
    fn default() -> Self {
        State { place: IconPlace::DashLibrary }
    }
}

pub fn reset(prefs: &mut Prefs) {
    prefs.look.icons = Default::default();
}

/// Use a picture that was read for the icon at `place`.
pub fn use_picture(prefs: &mut Prefs, place: IconPlace, picture: PathBuf) {
    let icon = OwnIcon { picture: Some(picture), ..of(prefs, place) };
    prefs.look.icons.set(place, icon);
}

fn of(prefs: &Prefs, place: IconPlace) -> OwnIcon {
    prefs.look.icons.get(place).cloned().unwrap_or_default()
}

/// What the icons of an area stand on: its palette, and the color behind
/// them.
#[derive(Clone, Copy)]
struct Ground {
    p: Palette,
    back: Color32,
    /// An icon at rest, and one the pointer is on.
    ink: [Color32; 2],
}

impl Ground {
    fn of(area: IconArea, ctx: &PageCtx<'_>) -> Ground {
        match area {
            IconArea::Dashboard => {
                let colors = ctx.config().unwrap_or_default().dashboard.colors;
                let look = ctx.prefs.look.in_headset(colors);
                let p = theme::palette_of(&look);
                let back = p.bg0.blend(styled::in_look(Element::DashBar, &look, &p).fill(p.bg0));
                let rest = styled::in_look(Element::DashBarButton, &look, &p).text(p.text_dim);
                Ground { p, back, ink: [rest, p.text_strong] }
            }
            IconArea::Settings => {
                let p = palette();
                Ground { p, back: p.bg1.blend(styled::of(Element::Sidebar).fill(p.bg1)), ink: [p.text_dim, p.text] }
            }
        }
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let text = "Give a button or a page an icon of its own: any picture, another color or another size.";
    ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
    let dashboard = Ground::of(IconArea::Dashboard, ctx);
    for (area, title) in [(IconArea::Dashboard, "Dashboard in the headset"), (IconArea::Settings, "Pages of these settings")] {
        ui.add_space(2.0);
        ui.label(RichText::new(title).font(font::semibold(12.0)).color(p.text_faint));
        let ground = if area == IconArea::Dashboard { dashboard } else { Ground::of(area, ctx) };
        tiles(ui, ctx, area, &ground);
    }
    ui.separator();
    let place = ctx.state.personalize.button_icons.place;
    let whose = if place.area() == IconArea::Dashboard { "in the dashboard" } else { "in the settings" };
    ui.label(RichText::new(format!("{} {whose}", place.label())).font(font::semibold(14.0)).color(p.text_strong));
    let automatic = if place.area() == IconArea::Dashboard { dashboard } else { Ground::of(place.area(), ctx) }.ink[0];
    editor(ui, ctx, place, automatic);
}

/// The icons of an area to choose from, as they look there.  Those the user
/// changed have a dot.
fn tiles(ui: &mut Ui, ctx: &mut PageCtx<'_>, area: IconArea, ground: &Ground) {
    let accent = palette().accent;
    let gap = 8.0;
    let columns = ((ui.available_width() + gap) / (font::grown(88.0) + gap)).floor().max(1.0);
    let width = ((ui.available_width() + gap) / columns - gap).floor();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for place in IconPlace::ALL.iter().copied().filter(|place| place.area() == area) {
            let selected = ctx.state.personalize.button_icons.place == place;
            let (rect, response) = ui.allocate_exact_size(vec2(width, 46.0 + font::grown(18.0)), Sense::click());
            let response = response.on_hover_text(place.label()).on_hover_cursor(egui::CursorIcon::PointingHand);
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, place.label()));
            if response.clicked() {
                ctx.state.personalize.button_icons.place = place;
            }
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let lit = if response.hovered() { 1.0 } else { 0.0 };
            let back = mix(ground.back, ground.p.accent, if selected { 0.14 } else { 0.05 * lit });
            let edge = if selected || response.has_focus() { Stroke::new(1.5, accent) } else { Stroke::new(1.0, palette().stroke) };
            ui.painter().rect(rect, metrics::corner(10), back, edge, StrokeKind::Inside);
            let ink = mix(ground.ink[0], ground.ink[1], lit);
            let own = of(ctx.prefs, place);
            let at = rect.center_top() + vec2(0.0, 26.0);
            icon_paint::paint_as(ui.painter(), &own, at, icon_paint::glyph(place), 25.0, Button { ink, back, lit });
            let color = if selected { ground.p.text_strong } else { ground.p.text };
            let name = widgets::elided(ui, place.label(), font::regular(12.0), color, rect.width() - 10.0);
            let at = rect.center_bottom() - vec2(name.size().x / 2.0, 6.0 + name.size().y);
            ui.painter().galley(at, name, color);
            if !own.is_stock() {
                ui.painter().circle_filled(rect.right_top() + vec2(-10.0, 10.0), 3.5, ground.p.accent);
            }
        }
    });
}

/// `automatic` is the color the icon has when it has none of its own.
fn editor(ui: &mut Ui, ctx: &mut PageCtx<'_>, place: IconPlace, automatic: Color32) {
    let mut icon = of(ctx.prefs, place);
    let before = icon.clone();
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        let label = if icon.picture.is_some() { "Change picture…" } else { "Choose a picture…" };
        editors::pick_button(ui, ctx, label, icons::IMAGE, Pick::ButtonIcon(place));
        let stock = Btn::ghost("Use OpenVRX's icon").icon(icons::ARROW_COUNTER_CLOCKWISE).small();
        if ui.add_enabled(!icon.is_stock(), stock).on_hover_text("Without a picture, in its usual color and size").clicked() {
            icon = OwnIcon::default();
        }
    });
    if let Some(picture) = icon.picture.clone() {
        if editors::chosen_file(ui, &picture, "Remove the picture") {
            (icon.picture, icon.shape, icon.recolor) = (None, Shape::default(), false);
        } else if let Some(why) = icon_paint::problem(ui.ctx(), &picture) {
            let text = format!("This picture can't be shown: {why}. OpenVRX's icon stands in for it.");
            widgets::callout(ui, icons::WARNING, Tone::Warn, &text);
        }
    }
    if icon.picture.is_some() {
        widgets::setting_row(ui, "Shape", "", |ui| {
            widgets::segmented(ui, "button-icon-shape", &mut icon.shape, &Shape::ALL.map(|shape| (shape, shape.label())));
        });
        widgets::setting_row(ui, "Colors", "Pictures of one color can have the icon's", |ui| {
            widgets::segmented(ui, "button-icon-colors", &mut icon.recolor, &[(false, "Keep its colors"), (true, "Icon color")]);
        });
    }
    if icon.picture.is_none() || icon.recolor {
        editors::optional_color(ui, "Color", "Made lighter or darker where it couldn't be seen", &mut icon.color, rgb(automatic));
    }
    widgets::setting_row(ui, "Size", "", |ui| {
        ui.add(widgets::slider(&mut icon.scale, OwnIcon::SCALE).percent().step_by(0.05));
    });
    if icon != before {
        ctx.prefs.look.icons.set(place, icon);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_changes_one_icon_and_keeps_the_rest_of_it() {
        let mut prefs = Prefs::default();
        prefs.look.icons.set(IconPlace::DashRoom, OwnIcon { scale: 1.25, shape: Shape::Circle, ..OwnIcon::default() });
        use_picture(&mut prefs, IconPlace::DashRoom, "C:/pictures/room.png".into());
        let icon = of(&prefs, IconPlace::DashRoom);
        assert_eq!((icon.picture, icon.scale, icon.shape), (Some("C:/pictures/room.png".into()), 1.25, Shape::Circle));
        assert!(of(&prefs, IconPlace::PageRoom).is_stock(), "the page of that name is another icon");
        reset(&mut prefs);
        assert_eq!(prefs, Prefs::default());
    }
}
