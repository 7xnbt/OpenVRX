//! A small drawing of the dashboard: what it has where, in the colours the
//! dashboard itself works out for the theme.  It is a plan and not a picture:
//! rectangles stand for applications, and every part the user can change is
//! there or not, as chosen.

use egui::{vec2, Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use openvrx_brand::elements::Element;
use openvrx_brand::logo::LogoPose;
use openvrx_brand::look::Look;
use openvrx_brand::own_icon::IconPlace;
use openvrx_brand::theme::{self, font, mix, palette, with_alpha, Palette};
use openvrx_brand::styled::{self, Styled};
use openvrx_brand::{icon_paint, icons, mark, metrics};
use openvrx_config::{Covers, DashboardConfig, RailButton, RailSide};

/// Sizes in the dashboard's own points: those its panels have in the headset,
/// with less space between them.
const PANEL: Vec2 = vec2(930.0, 523.0);
const RAIL: f32 = 54.0;
const STEP: f32 = 48.0;
const APART: f32 = 14.0;
const BAR: f32 = 64.0;
const HEADER: f32 = 42.0;
const MARGIN: f32 = 24.0;
const TILES_APART: f32 = 10.0;
const SHELF: f32 = 184.0;
/// All of it: a rail on either side of the panel, so that the panel stays
/// where it is when the rail changes sides, and the bar below.
const WHOLE: Vec2 = vec2(PANEL.x + 2.0 * (APART + RAIL), PANEL.y + 2.0 * APART + BAR);
/// It isn't drawn higher than this.
const HIGHEST: f32 = 300.0;

/// A thing on the bar.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Item {
    /// A button with its icon.
    Icon(IconPlace),
    /// The game.
    Game,
    /// The time above, the small icons below it.
    Info,
}

impl Item {
    fn width(self) -> f32 {
        match self {
            Item::Icon(_) => 62.0,
            // As wide as in the headset.
            Item::Game => 122.0,
            Item::Info => 110.0,
        }
    }
}

/// What the bar has to the right of the way home: tabs, then tools.  It is
/// drawn as while a game runs, which is in the menu behind the plus when it
/// has no place of its own.
fn bar_items(config: &DashboardConfig) -> (Vec<Item>, Vec<Item>) {
    let layout = &config.layout;
    let some = |list: &[(bool, Item)]| list.iter().filter(|(on, _)| *on).map(|(_, item)| *item).collect::<Vec<_>>();
    let tabs = some(&[
        (layout.monitors, Item::Icon(IconPlace::DashMonitors)),
        (layout.game, Item::Game),
        (layout.programs, Item::Icon(IconPlace::DashPrograms)),
        (layout.monitors || layout.programs || !layout.game, Item::Icon(IconPlace::DashMore)),
    ]);
    let tools = some(&[
        (layout.recenter, Item::Icon(IconPlace::DashRecenter)),
        (layout.camera, Item::Icon(IconPlace::DashCamera)),
        (true, Item::Info),
    ]);
    (tabs, tools)
}

/// The icons below the time.  Without any there is the one of the quick
/// settings, as in the headset.
fn small_icons(config: &DashboardConfig) -> Vec<&'static str> {
    let mut all = Vec::new();
    if config.batteries {
        all.extend([icons::BATTERY_FULL, icons::BATTERY_HIGH]);
    }
    if config.layout.sound {
        all.push(icons::SPEAKER_HIGH);
    }
    if all.is_empty() {
        all.push(icons::SLIDERS_HORIZONTAL);
    }
    all
}

/// Draws in the dashboard's points.
struct Drawing<'a> {
    painter: &'a egui::Painter,
    origin: egui::Pos2,
    scale: f32,
    /// The dashboard's look, its colours, and its bar's style.
    look: &'a Look,
    p: Palette,
    bar: Styled,
}

impl Drawing<'_> {
    /// An element as the dashboard has it, which leaves out picked colours
    /// that can't be read there.
    fn style(&self, element: Element) -> Styled {
        styled::in_look(element, self.look, &self.p)
    }

    fn place(&self, x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect::from_min_size(self.origin + vec2(x, y) * self.scale, vec2(width, height) * self.scale)
    }

    fn corner(&self, points: u8) -> CornerRadius {
        CornerRadius::same((f32::from(points) * self.scale).round() as u8)
    }

    fn plate(&self, rect: Rect) {
        let edge = Stroke::new(self.bar.border_width(0.0), self.bar.border(self.p.stroke));
        self.painter.rect(rect, self.corner(self.bar.corner_points(6)), self.bar.fill(self.p.bg0), edge, StrokeKind::Inside);
    }

    fn icon(&self, at: egui::Pos2, icon: &str, size: f32, color: Color32) {
        self.painter.text(at, Align2::CENTER_CENTER, icon, font::icon(size * self.scale), color);
    }

    /// The icon of a button, as the user has it.  `shade` is what is over the
    /// plate below it.
    fn button(&self, at: egui::Pos2, place: IconPlace, shade: Color32, on: bool) {
        let ink = if on { self.p.text_strong } else { self.style(Element::DashBarButton).text(self.p.text_dim) };
        let back = self.p.bg0.blend(self.bar.fill(self.p.bg0)).blend(shade);
        let button = icon_paint::Button { ink, back, lit: if on { 1.0 } else { 0.0 } };
        let own = self.look.icons.get(place).cloned().unwrap_or_default();
        icon_paint::paint_as(self.painter, &own, at, icon_paint::glyph(place), 26.0 * self.scale, button);
    }

    /// A line that stands for words.
    fn words(&self, rect: Rect, color: Color32) {
        self.painter.rect_filled(rect, metrics::corners().pill(rect.height()), color);
    }
}

/// Show it.
pub fn show(ui: &mut Ui, look: &Look, config: &DashboardConfig) {
    let app = palette();
    let own = look.in_headset(config.colors);
    let p = theme::palette_of(&own);
    let scale = ((ui.available_width() - 32.0) / WHOLE.x).clamp(0.1, HIGHEST / WHOLE.y);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), WHOLE.y * scale + 28.0), Sense::hover());
    let side = match config.layout.rail_side {
        RailSide::Left => "left",
        RailSide::Right => "right",
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, format!("Preview of the dashboard, its buttons on the {side}")));
    if !ui.is_rect_visible(rect) {
        return;
    }
    // In front of something neither light nor dark, which a dashboard of
    // either kind stands out from.
    ui.painter().rect_filled(rect, metrics::corner(8), mix(app.bg0, app.text_dim, 0.35));
    let drawing = Drawing {
        painter: &ui.painter_at(rect),
        origin: rect.center() - WHOLE * scale / 2.0,
        scale,
        look: &own,
        p,
        bar: styled::in_look(Element::DashBar, &own, &p),
    };
    panel(&drawing, config);
    rail(&drawing, config);
    bar(&drawing, config);
}

fn panel(d: &Drawing<'_>, config: &DashboardConfig) {
    let p = &d.p;
    let layout = &config.layout;
    let left = RAIL + APART;
    let s = d.style(Element::DashPanel);
    let whole = d.place(left, 0.0, PANEL.x, PANEL.y);
    let edge = Stroke::new(s.border_width(1.0), s.border(p.stroke));
    d.painter.rect(whole, d.corner(s.corner_points(6)), s.fill(p.bg0), edge, StrokeKind::Inside);
    d.icon(d.place(left + 48.0, HEADER / 2.0, 0.0, 0.0).min, icons::CARET_LEFT, 20.0, p.text_dim);
    d.words(d.place(left + 96.0, HEADER / 2.0 - 5.0, 110.0, 10.0), p.text_strong);

    let inside = d.painter.with_clip_rect(whole.shrink(1.0));
    let tile = |rect: Rect, first: bool| {
        inside.rect_filled(rect, d.corner(4), mix(p.surface_top, p.accent, if first { 0.55 } else { 0.22 }));
    };
    let (x, right) = (left + MARGIN, left + PANEL.x - MARGIN);
    let mut y = HEADER + 16.0;
    if layout.shelf {
        let (wide, upright) = (SHELF * 460.0 / 215.0, SHELF * 600.0 / 900.0);
        tile(d.place(x, y, wide, SHELF), true);
        for index in 0..4 {
            let at = x + wide + 6.0 + index as f32 * (upright + 6.0);
            tile(d.place(at, y, upright.min(right - at), SHELF), false);
        }
        d.words(d.place(x, y + SHELF + 14.0, 150.0, 9.0), p.text_dim);
        y += SHELF + 48.0;
    }
    let columns = layout.tiles.columns(layout.covers);
    let width = (right - x - TILES_APART * (columns - 1) as f32) / columns as f32;
    let picture = width / if layout.covers == Covers::Upright { 600.0 / 900.0 } else { 460.0 / 215.0 };
    let back = d.style(Element::DashTile).fill(p.surface_hi);
    let mut first = !layout.shelf;
    while y < PANEL.y {
        for column in 0..columns {
            let at = x + column as f32 * (width + TILES_APART);
            inside.rect_filled(d.place(at, y, width, picture + 44.0), d.corner(4), back);
            tile(d.place(at, y, width, picture), std::mem::take(&mut first));
            inside.rect_filled(d.place(at + 10.0, y + picture + 18.0, width * 0.55, 8.0), d.corner(4), p.text_dim);
        }
        y += picture + 44.0 + TILES_APART;
    }
}

fn rail(d: &Drawing<'_>, config: &DashboardConfig) {
    let p = &d.p;
    let button = d.style(Element::DashBarButton);
    let (left, mark) = match config.layout.rail_side {
        RailSide::Left => (0.0, 0.0),
        RailSide::Right => (RAIL + 2.0 * APART + PANEL.x, RAIL - 5.0),
    };
    let buttons = &config.layout.rail;
    let height = buttons.len() as f32 * STEP + 12.0;
    // In the middle of the panel's height, the power button below.
    let top = (PANEL.y - height) / 2.0;
    d.plate(d.place(left, top, RAIL, height));
    for (index, one) in buttons.iter().enumerate() {
        let y = top + 6.0 + (index as f32 + 0.5) * STEP;
        let on = *one == RailButton::Library;
        d.button(d.place(left + RAIL / 2.0, y, 0.0, 0.0).min, one.icon_place(), Color32::TRANSPARENT, on);
        if on {
            d.painter.rect_filled(d.place(left + mark, y - 12.0, 5.0, 24.0), 0, button.accent(p.accent));
        }
    }
    let power = d.place(left, top + height + 6.0, RAIL, STEP);
    d.plate(power);
    d.button(power.center(), IconPlace::DashPower, Color32::TRANSPARENT, false);
}

fn bar(d: &Drawing<'_>, config: &DashboardConfig) {
    let p = &d.p;
    let (tabs, tools) = bar_items(config);
    let width = |items: &[Item]| items.iter().map(|item| item.width()).sum::<f32>();
    let long = width(&tabs) + width(&tools);
    let y = PANEL.y + 2.0 * APART;
    let mut x = (WHOLE.x - BAR - 6.0 - long) / 2.0;
    let home = d.place(x, y, BAR, BAR);
    d.plate(home);
    let logo = Rect::from_center_size(home.center(), Vec2::splat(38.0 * d.scale));
    mark::paint_logo_flat(d.painter, logo, &LogoPose::REST, p.text, p.text, Color32::TRANSPARENT);
    x += BAR + 6.0;
    let main = d.place(x, y, long, BAR);
    d.plate(main);
    // The part with the tools is a little darker, as in the headset.
    let darker = main.with_min_x(main.left() + width(&tabs) * d.scale);
    let corner = d.corner(d.bar.corner_points(6));
    let corner = if tabs.is_empty() { corner } else { CornerRadius { nw: 0, sw: 0, ..corner } };
    let shade = with_alpha(p.well, 0.55);
    d.painter.rect_filled(darker, corner, shade);
    let tabs = tabs.into_iter().map(|item| (item, Color32::TRANSPARENT));
    for (item, shade) in tabs.chain(tools.into_iter().map(|item| (item, shade))) {
        let place = d.place(x, y, item.width(), BAR);
        match item {
            Item::Icon(icon) => d.button(place.center(), icon, shade, false),
            Item::Game => {
                let picture = d.place(x + 13.0, y + (BAR - 45.0) / 2.0, 96.0, 45.0);
                d.painter.rect_filled(picture, d.corner(4), mix(p.surface_top, p.accent, 0.55));
            }
            Item::Info => {
                let small = small_icons(config);
                let middle = x + item.width() / 2.0;
                let mut below = y + BAR / 2.0;
                if config.clock {
                    let at = d.place(middle, y + 21.0, 0.0, 0.0).min;
                    d.painter.text(at, Align2::CENTER_CENTER, "12:00", font::semibold(20.0 * d.scale), p.text);
                    below += 13.0;
                }
                for (index, icon) in small.iter().enumerate() {
                    let at = middle + (index as f32 - (small.len() - 1) as f32 / 2.0) * 25.0;
                    d.icon(d.place(at, below, 0.0, 0.0).min, icon, 21.0, p.text_dim);
                }
            }
        }
        x += item.width();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn the_panel_has_the_size_of_the_real_one() {
        assert_eq!(PANEL, openvrx_dashboard::placement::PANEL);
    }

    #[test]
    fn the_preview_has_what_the_dashboard_has() {
        let mut config = DashboardConfig::default();
        let (tabs, tools) = bar_items(&config);
        assert_eq!((tabs.len(), tools.len()), (4, 3));
        assert!(tabs.contains(&Item::Game));
        let widest: f32 = tabs.iter().chain(&tools).map(|item| item.width()).sum();
        assert!(widest + BAR + 6.0 <= WHOLE.x, "the bar fits");
        config.layout.monitors = false;
        assert!(bar_items(&config).0.contains(&Item::Icon(IconPlace::DashMore)), "there are programs behind it");
        (config.layout.programs, config.layout.recenter, config.layout.camera) = (false, false, false);
        (config.clock, config.batteries, config.layout.sound) = (false, false, false);
        assert_eq!(bar_items(&config), (vec![Item::Game], vec![Item::Info]), "the quick settings stay");
        config.layout.game = false;
        assert_eq!(bar_items(&config).0, [Item::Icon(IconPlace::DashMore)], "the game is behind it");
        assert_eq!(small_icons(&config), [icons::SLIDERS_HORIZONTAL]);
        let rail = RailButton::ALL.len() as f32 * STEP + 12.0;
        assert!((PANEL.y - rail) / 2.0 >= 6.0 + STEP, "the power button of the longest rail is beside the panel");
    }
}
