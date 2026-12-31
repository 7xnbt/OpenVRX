//! Every element on its own: a list per area, each element with its own
//! settings, a preview and a reset.
//!
//! What can be changed about an element is what its drawing code follows
//! (`openvrx_brand::elements`), so every control here changes something
//! that can be seen.  Without the advanced settings only the common ones
//! are shown; a line says how many more there are.

use egui::{vec2, Align, Layout, RichText, Sense, Ui};
use openvrx_brand::elements::{Area, Element, Paint, Place, Prop, Role, Source, Style, Weight};
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics, styled};

use super::PageCtx;
use crate::prefs::Prefs;
use crate::skin::BackgroundCache;

mod preview;

/// What the element list remembers.
pub struct State {
    /// The element whose settings are open.
    pub(super) open: Option<Element>,
    /// The status window's background behind the example of a menu.
    background: BackgroundCache,
}

impl Default for State {
    fn default() -> Self {
        State { open: None, background: BackgroundCache::small() }
    }
}

impl State {
    /// Open the element a search finds, when it finds only one.
    pub fn open_only(&mut self, query: &str) {
        let mut found = Element::ALL.iter().copied().filter(|e| !query.is_empty() && matches(*e, query));
        if let (Some(element), None) = (found.next(), found.next()) {
            self.open = Some(element);
        }
    }
}

/// Properties shown without the advanced settings.
const COMMON: [Prop; 8] = [Prop::Hidden, Prop::Fill, Prop::Text, Prop::Accent, Prop::Corner, Prop::TextSize, Prop::Size, Prop::Motion];

/// Whether every word of a search in lowercase is found in an element.
pub fn matches(element: Element, query: &str) -> bool {
    let info = element.info();
    let text = [info.name, info.detail, info.group, info.words, info.area.label(), info.key].join(" ").to_lowercase();
    query.split_whitespace().all(|word| text.contains(word))
}

/// Give every element of an area the look's style.
pub fn reset_area(prefs: &mut Prefs, area: Area) {
    prefs.look.elements.reset(|e| e.info().area == area);
}

/// Give the elements of the settings and controls the look's style.
pub fn reset_app(prefs: &mut Prefs) {
    reset_area(prefs, Area::App);
}

/// Give the elements of the other windows the look's style.
pub fn reset_windows(prefs: &mut Prefs) {
    reset_area(prefs, Area::Windows);
}

/// Give the dashboard's elements the look's style.
pub fn reset_dashboard(prefs: &mut Prefs) {
    reset_area(prefs, Area::Dashboard);
}

/// The group of the settings' elements.
pub fn show_app(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    show_area(ui, ctx, Area::App);
}

/// The group of the other windows' elements.
pub fn show_windows(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    show_area(ui, ctx, Area::Windows);
    elsewhere(ui, &["Colors, background, border and logo of the status window: “Status window”", "Place, time and sound: “Notifications”"]);
}

/// The group of the dashboard's elements.
pub fn show_dashboard(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let text = "The dashboard reads these when it opens and whenever they change. The pictures here are sketches in its colors.";
    ui.label(RichText::new(text).font(font::regular(12.5)).color(palette().text_dim));
    ui.add_space(4.0);
    show_area(ui, ctx, Area::Dashboard);
    elsewhere(ui, &["Light, dark or black, the buttons, the bar, the library, distance, size, opacity and beam length: Settings › Dashboard"]);
}

/// Where the settings of an area are that aren't single elements.
fn elsewhere(ui: &mut Ui, places: &[&str]) {
    let p = palette();
    ui.add_space(6.0);
    for place in places {
        ui.horizontal_top(|ui| {
            widgets::line_icon(ui, icons::ARROW_SQUARE_OUT, 14.0, p.text_faint);
            ui.add(egui::Label::new(RichText::new(*place).font(font::regular(12.5)).color(p.text_dim)).wrap());
        });
    }
}

/// The elements of an area, under their headings.
fn show_area(ui: &mut Ui, ctx: &mut PageCtx<'_>, area: Area) {
    let mut group = "";
    for element in Element::ALL.iter().copied().filter(|e| e.info().area == area) {
        let info = element.info();
        if info.group != group {
            group = info.group;
            ui.add_space(6.0);
            ui.label(RichText::new(group).font(font::semibold(12.0)).color(palette().text_faint));
        }
        entry(ui, ctx, element);
    }
}

/// Elements that match a search, wherever they are.
pub fn show_found(ui: &mut Ui, ctx: &mut PageCtx<'_>, query: &str) {
    for element in Element::ALL.iter().copied().filter(|e| matches(*e, query)) {
        entry(ui, ctx, element);
    }
}

/// Whether any element matches a search.
pub fn any_found(query: &str) -> bool {
    Element::ALL.iter().any(|e| matches(*e, query))
}

/// One element: its line, and its settings when it is open.
fn entry(ui: &mut Ui, ctx: &mut PageCtx<'_>, element: Element) {
    let p = palette();
    let info = element.info();
    let changed = !ctx.prefs.look.elements.get(element).is_stock();
    let open = ctx.state.personalize.elements.open == Some(element);
    let height = metrics::height(34.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    if ui.is_rect_visible(rect) {
        let hover = response.hovered() || open;
        if hover {
            ui.painter().rect_filled(rect, metrics::corner(8), p.surface_hi);
        }
        let caret = if open { icons::CARET_DOWN } else { icons::CARET_RIGHT };
        let left = rect.left() + 8.0;
        ui.painter().text(egui::pos2(left + 6.0, rect.center().y), egui::Align2::CENTER_CENTER, caret, font::icon(13.0), p.text_dim);
        let name = widgets::elided(ui, info.name, font::regular(14.0), p.text_strong, rect.width() - 120.0);
        ui.painter().galley(egui::pos2(left + 20.0, rect.center().y - name.size().y * 0.5), name, p.text_strong);
        if changed {
            let dot = egui::pos2(rect.right() - 12.0, rect.center().y);
            ui.painter().circle_filled(dot, 3.5, p.accent);
        }
    }
    let response = response.on_hover_text(info.detail).on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        ctx.state.personalize.elements.open = if open { None } else { Some(element) };
    }
    if open {
        ui.indent(("element", info.key), |ui| editor(ui, ctx, element));
        ui.add_space(6.0);
    }
}

/// The settings of one element.
fn editor(ui: &mut Ui, ctx: &mut PageCtx<'_>, element: Element) {
    let p = palette();
    let info = element.info();
    ui.label(RichText::new(info.detail).font(font::regular(12.5)).color(p.text_dim));
    ui.add_space(4.0);
    // Without a runtime to ask, the dashboard's colors are the stock choice.
    let colors = ctx.config().map(|config| config.dashboard.colors).unwrap_or_default();
    preview::show(ui, element, ctx.prefs, colors, &mut ctx.state.personalize.elements.background, ctx.now);
    ui.add_space(4.0);

    let mut style = ctx.prefs.look.elements.get(element);
    let advanced = ctx.prefs.advanced;
    let shown: Vec<Prop> = info.props.iter().copied().filter(|prop| advanced || COMMON.contains(prop)).collect();
    for prop in &shown {
        ui.push_id(prop.label(), |ui| prop_row(ui, &mut style, element, *prop));
    }
    let hidden = info.props.len() - shown.len();
    ui.horizontal_wrapped(|ui| {
        if hidden > 0 {
            let more = if hidden == 1 { "1 more setting".to_owned() } else { format!("{hidden} more settings") };
            ui.label(RichText::new(format!("{more} with the advanced settings.")).font(font::regular(12.5)).color(p.text_dim));
            if ui.add(Btn::ghost("Show them").small()).on_hover_text("Turns on “Advanced settings” at the bottom of the sidebar").clicked() {
                ctx.prefs.advanced = true;
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let reset = ui.add_enabled(!style.is_stock(), Btn::secondary("Reset this element").icon(icons::ARROW_COUNTER_CLOCKWISE).small());
            if reset.on_hover_text("Everything about it as the theme has it").clicked() {
                style = Style::default();
            }
        });
    });
    if style != ctx.prefs.look.elements.get(element) {
        ctx.prefs.look.elements.set(element, style);
    }
}

/// The line of one property: its control, and a button that gives it back
/// to the theme.
fn prop_row(ui: &mut Ui, style: &mut Style, element: Element, prop: Prop) {
    let info = element.info();
    let set = style.has(prop);
    let detail = if set { "" } else { "From the theme" };
    // The beam and the cursor are nothing but their color.
    let title = match (element, prop) {
        (Element::DashBeam | Element::DashCursor, Prop::Accent) => "Color",
        _ => prop.label(),
    };
    widgets::setting_row(ui, title, detail, |ui| {
        widgets::control_line(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let reset = ui.add_enabled(set, Btn::ghost("").icon(icons::ARROW_COUNTER_CLOCKWISE).small());
            if reset.on_hover_text("As the theme has it").clicked() {
                style.clear(prop);
                return;
            }
            match prop {
                Prop::Hidden => {
                    let mut visible = style.hidden != Some(true);
                    if widgets::toggle(ui, &mut visible).changed() {
                        style.hidden = (!visible).then_some(true);
                    }
                }
                Prop::Font => {
                    let mut weight = style.font.unwrap_or(Weight::Regular);
                    let options = Weight::ALL.map(|w| (w, w.label()));
                    if widgets::segmented(ui, ("weight", info.key), &mut weight, &options).changed() {
                        style.font = Some(weight);
                    }
                }
                Prop::Place => {
                    let mut place = style.place.unwrap_or(Place::Start);
                    // A sidebar can only be at one of the ends.
                    let options: &[(Place, &str)] = if element == Element::Sidebar {
                        &[(Place::Start, "Left"), (Place::End, "Right")]
                    } else {
                        &[(Place::Start, "Left"), (Place::Middle, "Middle"), (Place::End, "Right")]
                    };
                    if widgets::segmented(ui, ("place", info.key), &mut place, options).changed() {
                        style.place = Some(place);
                    }
                }
                color if color.is_color() => {
                    if let Some(slot) = style.paint_mut(color) {
                        paint_control(ui, (info.key, color.label()), slot);
                    }
                }
                number => number_control(ui, style, element, number),
            }
        });
    });
}

/// A slider for a number, starting from the theme's value.
fn number_control(ui: &mut Ui, style: &mut Style, element: Element, prop: Prop) {
    let Some(range) = prop.range() else { return };
    let stock = match prop {
        // The theme's corners setting makes the stock radius what it is now.
        Prop::Corner => f32::from(metrics::corner_points(element.info().stock(prop).round() as u8)),
        _ => element.info().stock(prop),
    };
    let Some(slot) = style.number_mut(prop) else { return };
    let mut value = slot.unwrap_or(stock).clamp(*range.start(), *range.end());
    let slider = widgets::slider(&mut value, range);
    let slider = match prop {
        Prop::Size | Prop::Padding | Prop::Spacing | Prop::Opacity | Prop::Motion => slider.percent(),
        _ => slider.suffix(" pt").decimals(1),
    };
    if ui.add(slider).changed() {
        *slot = Some(value);
    }
    if prop == Prop::Motion && slot.is_some_and(|v| v <= 0.0) {
        ui.label(RichText::new("Off").font(font::regular(12.0)).color(palette().text_dim));
    }
}

/// A color in one line: one of the theme's colors or a fixed one, chosen
/// from a list, then its opacity or the fixed color itself.
fn paint_control(ui: &mut Ui, id: (&str, &str), slot: &mut Option<Paint>) {
    let p = palette();
    let current = *slot;
    let shown = current.map(|paint| styled::color(&p, paint));
    let selected = match current.map(|paint| paint.source) {
        None => "As the theme has it".to_owned(),
        Some(Source::Role(role)) => role.label().to_owned(),
        Some(Source::Fixed(_)) => "A color of its own".to_owned(),
    };
    let mut chosen = current;
    egui::ComboBox::from_id_salt(("paint", id)).selected_text(selected).width(font::grown(150.0)).show_ui(ui, |ui| {
        let alpha = current.map_or(255, |paint| paint.alpha);
        for role in Role::ALL {
            let paint = Paint { source: Source::Role(role), alpha };
            let line = ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                ui.painter().rect_filled(dot, metrics::corner(3), styled::role_color(&p, role));
                ui.selectable_label(current.map(|c| c.source) == Some(Source::Role(role)), role.label())
            });
            if line.inner.clicked() {
                chosen = Some(paint);
            }
        }
        let own = matches!(current.map(|c| c.source), Some(Source::Fixed(_)));
        if ui.selectable_label(own, "A color of its own…").clicked() && !own {
            let rgb = openvrx_brand::theme::rgb(shown.unwrap_or(p.accent));
            chosen = Some(Paint { source: Source::Fixed(rgb), alpha: 255 });
        }
    });
    match chosen {
        Some(Paint { source: Source::Fixed(rgb), alpha }) => {
            let mut color = egui::Color32::from_rgba_unmultiplied(rgb.0, rgb.1, rgb.2, alpha);
            if egui::color_picker::color_edit_button_srgba(ui, &mut color, egui::color_picker::Alpha::OnlyBlend).changed() {
                let [r, g, b, a] = color.to_srgba_unmultiplied();
                chosen = Some(Paint { source: Source::Fixed(openvrx_brand::color::Rgb(r, g, b)), alpha: a });
            }
        }
        Some(paint) => {
            let mut percent = (f32::from(paint.alpha) / 2.55).round();
            let drag = egui::DragValue::new(&mut percent).range(0.0..=100.0).speed(1.0).suffix(" %");
            if ui.add(drag).on_hover_text("Opacity").changed() {
                chosen = Some(paint.with_opacity(percent / 100.0));
            }
        }
        None => {}
    }
    if chosen != current {
        *slot = chosen;
    }
}
