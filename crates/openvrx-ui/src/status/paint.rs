//! The status window without what can be clicked: where its parts are and
//! how they are painted.  Its preview in Settings uses the same code.

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{pos2, vec2, Align2, Painter, Pos2, Rect, Ui, Vec2};
use openvrx_assets::tint::IconColors;
use openvrx_brand::logo::{sequence, LogoPose};
use openvrx_brand::theme::{font, palette, with_alpha};
use openvrx_brand::{icons, metrics, motion, widgets};
use openvrx_core::DeviceSnapshot;

use super::graph;
use crate::app::RuntimeView;
use crate::devicon::{self, Clock, DeviceIcons, DevicePicture, IconTexture};
use crate::model::{device_color, device_order};
use crate::prefs::{DeviceKind, Prefs, StatusLayout};
use crate::skin::{self, BackgroundCache, GearSpin, Ink, Skin};

// Measurements of SteamVR's status window, in points.  The parts that hold
// text grow along with large text.

/// Height of the title row.
const TITLE_H: f32 = 30.0;
/// Height of the message area, between the title row and the divider.
const MESSAGE_H: f32 = 66.0;
/// From the message area to the icons, with the divider at its top.
const ABOVE_ICONS: f32 = 12.0;
const BELOW_ICONS: f32 = 10.0;
/// The battery bars: from the icon to the bar, and the bar's height.  They
/// fit into the room below the icons, so the window keeps its size.
const BATTERY_GAP: f32 = 3.0;
const BATTERY_H: f32 = 3.0;
/// Room left and right of the content.
pub const SIDE: f32 = 11.0;
/// Smallest width of the window.
pub const MIN_W: f32 = 262.0;
const DIVIDER: f32 = 2.0;
/// From one window button to the next.
pub const BUTTON_STEP: f32 = 24.0;
/// Between the title and the word behind it.
const WORD_GAP: f32 = 8.0;
/// The docked performance graph: from the bottom of the window without it to
/// the divider and the graph, and the graph's height.
const GRAPH_DIVIDER: f32 = 12.0;
const GRAPH_TOP: f32 = 32.0;
const GRAPH_H: f32 = 60.0;
/// Height of the line of text below the graph.
const GRAPH_TEXT_H: f32 = 30.0;

/// Space around the panel for the drop shadow.
const SHADOW_MARGIN: f32 = 14.0;

/// The margin around the panel for a skin.
pub fn margin(skin: &Skin) -> f32 {
    if skin.shadow {
        SHADOW_MARGIN
    } else {
        0.0
    }
}

/// Where the parts of the window are, inside it.
pub struct Layout {
    pub size: Vec2,
    pub title: Rect,
    pub message: Rect,
    /// Top edge of the divider above the icons.
    divider: f32,
    pub icons: Vec<Rect>,
    pub graph: Option<GraphLayout>,
}

pub struct GraphLayout {
    divider: f32,
    pub plot: Rect,
    pub text: Rect,
}

impl Layout {
    /// The layout for icons of these sizes, where `icon_h` is that of an
    /// ordinary one.  Larger ones make the row higher, and smaller ones stand
    /// in its middle.
    fn new(icons: &[Vec2], icon_h: f32, spacing: f32, graph: bool) -> Layout {
        let row: f32 = icons.iter().map(|s| s.x).sum::<f32>() + spacing * icons.len().saturating_sub(1) as f32;
        let w = (row + SIDE * 2.0).max(font::grown(MIN_W)).ceil();
        let band = |top: f32, h: f32| Rect::from_min_size(pos2(SIDE, top), vec2(w - SIDE * 2.0, h));
        let title = Rect::from_min_size(Pos2::ZERO, vec2(w, font::grown(TITLE_H)));
        let message = band(title.bottom(), font::grown(MESSAGE_H));
        let icons_top = message.bottom() + ABOVE_ICONS;
        let icon_h = icons.iter().map(|size| size.y).fold(icon_h, f32::max);
        let mut x = SIDE;
        let icons = icons
            .iter()
            .map(|size| {
                let rect = Rect::from_min_size(pos2(x, icons_top + (icon_h - size.y) / 2.0), *size);
                x += size.x + spacing;
                rect
            })
            .collect();
        let end = icons_top + icon_h + BELOW_ICONS;
        let graph = graph.then(|| {
            let plot = band(end + GRAPH_TOP, GRAPH_H);
            GraphLayout { divider: end + GRAPH_DIVIDER, plot, text: band(plot.bottom(), font::grown(GRAPH_TEXT_H)) }
        });
        let h = graph.as_ref().map_or(end, |g| g.text.bottom());
        Layout { size: vec2(w, h.ceil()), title, message, divider: message.bottom(), icons, graph }
    }
}

/// The devices of a status window with their icons, and its colors and
/// layout.
pub struct Arranged<'a> {
    pub devices: Vec<&'a DeviceSnapshot>,
    pub icons: Vec<Option<IconTexture>>,
    pub layout: Layout,
    pub ink: Ink,
}

impl<'a> Arranged<'a> {
    /// `clock` says where colors that move are.
    pub fn new(
        ctx: &egui::Context,
        devices: &'a [DeviceSnapshot],
        prefs: &Prefs,
        icons: &mut DeviceIcons,
        background: &BackgroundCache,
        clock: &Clock,
    ) -> Arranged<'a> {
        let (p, skin) = (palette(), &prefs.skin);
        let ink = Ink::new(skin, background, &prefs.look);
        let devices = shown_devices(devices, &prefs.status_layout);
        let colors = IconColors::new(&p, &skin.icons, ink.ground(), clock.colors());
        let mut moving = false;
        let (icons, sizes): (Vec<Option<IconTexture>>, Vec<Vec2>) = devices
            .iter()
            .map(|d| {
                let own = devicon::own(&skin.icons, d);
                let height = skin.icons.size * own.scale();
                let role = device_color(&p, d);
                moving |= colors.coat(devicon::state_of(d), role, &own, own.picture.is_some()).is_moving();
                match icons.get(ctx, d, height, &colors, role, &own) {
                    DevicePicture::Icon(icon) => (icon.size, Some(icon)),
                    DevicePicture::Loading | DevicePicture::Missing => (Vec2::splat(height), None),
                }
            })
            .map(|(size, icon)| (icon, size))
            .unzip();
        if moving {
            clock.color_again(ctx);
        }
        let layout = Layout::new(&sizes, skin.icons.size, skin.icons.spacing, prefs.status_graph);
        Arranged { devices, icons, layout, ink }
    }

    /// Paint the window's background into `panel`, and the dividers.
    pub fn paint_panel(&self, painter: &Painter, panel: Rect, skin: &Skin, background: &mut BackgroundCache, now: f64) {
        skin::paint_shadow(painter, panel, skin.radius(), skin);
        skin::paint_background(painter, panel, skin.radius(), &skin.background, background, now, !palette().is_light());
        skin::paint_border(painter, panel, skin.radius(), &skin.border);
        for top in std::iter::once(self.layout.divider).chain(self.layout.graph.iter().map(|g| g.divider)) {
            let line = Rect::from_min_size(pos2(panel.left() + SIDE, panel.top() + top), vec2(panel.width() - SIDE * 2.0, DIVIDER));
            painter.rect_filled(line, metrics::corner(1), with_alpha(self.ink.text, 0.14));
        }
    }
}

/// The devices that have an icon, from left to right.
fn shown_devices<'a>(devices: &'a [DeviceSnapshot], layout: &StatusLayout) -> Vec<&'a DeviceSnapshot> {
    let kind = |d: &DeviceSnapshot| DeviceKind::of(d.descriptor.class);
    let mut shown: Vec<&DeviceSnapshot> = devices.iter().filter(|d| layout.shows(kind(d))).collect();
    shown.sort_by_key(|d| (layout.position(kind(d)), device_order(d)));
    shown
}

/// Centers of the glyphs at the ends of the title row: they line up with the
/// edges of the content below them.
pub fn title_ends(row: Rect) -> (Pos2, Pos2) {
    let y = row.center().y;
    (pos2(row.left() + SIDE + 5.5, y), pos2(row.right() - SIDE - 5.5, y))
}

/// Paint the logo and the title, between the menu button and the window
/// buttons.  `note` stands behind the title.  Behind both there is room for a
/// word that is `word` wide.  Returns where that begins, on the baseline.
#[allow(clippy::too_many_arguments)]
pub fn paint_title(ui: &Ui, row: Rect, prefs: &Prefs, ink: Ink, note: Option<&str>, word: Option<f32>, pose: &LogoPose, opacity: f32, now: f64) -> Pos2 {
    let skin = &prefs.skin;
    let (first, last) = title_ends(row);
    let size = skin.logo.size;
    let logo = Rect::from_min_size(pos2(first.x + 11.5, (first.y - size * 0.5).round()), Vec2::splat(size));
    skin::paint_logo(ui.painter(), logo, &skin.logo, pose, now, opacity);

    // The title and the note are one line of text, so they share its
    // baseline.
    let style = openvrx_brand::styled::of(openvrx_brand::elements::Element::StatusTitle);
    let text_size = style.text_size(12.0);
    let mut title = LayoutJob::default();
    if skin.show_title {
        title.append(prefs.status_layout.title(), 0.0, TextFormat::simple(style.font(openvrx_brand::elements::Weight::Semibold, 12.0), ink.text));
    }
    if let Some(note) = note {
        let gap = if skin.show_title { 7.0 } else { 0.0 };
        title.append(note, gap, TextFormat::simple(font::regular(text_size), ink.dim));
    }
    // Capitals are 0.7 high in the interface font: center those.
    let baseline = first.y + text_size * font::scale() * 0.35;
    let left = logo.right() + 5.0;
    if title.is_empty() {
        return pos2(left, baseline);
    }
    // A title of the user's can be wider than the window.
    let room = title_right(last) - left - word.map_or(0.0, |width| WORD_GAP + width);
    title.wrap = TextWrapping::truncate_at_width(room.max(0.0));
    let galley = ui.fonts(|f| f.layout_job(title));
    let end = pos2(left + galley.size().x + WORD_GAP, baseline);
    ui.painter().galley(pos2(left, baseline - widgets::baseline(&galley)), galley, ink.text);
    end
}

/// Where the text of the title row ends at the latest, before the window
/// buttons.  `last` is the center of the last one.
pub fn title_right(last: Pos2) -> f32 {
    last.x - BUTTON_STEP * 1.5
}

/// Paint the glyphs of the title row's buttons: the menu, minimize and exit.
pub fn paint_title_buttons(painter: &Painter, row: Rect, ink: Ink) {
    let (first, last) = title_ends(row);
    for (center, glyph, size, color) in
        [(first, icons::LIST, 16.0, ink.text), (last, icons::X, 14.0, ink.dim), (last - vec2(BUTTON_STEP, 0.0), icons::MINUS, 14.0, ink.dim)]
    {
        painter.text(center, Align2::CENTER_CENTER, glyph, font::icon(size), color);
    }
}

/// Paint a device's icon and, below it, its battery.  `clock` says where icons
/// that move are.
pub fn paint_device(ui: &Ui, dev: &DeviceSnapshot, icon: Option<&IconTexture>, rect: Rect, prefs: &Prefs, ink: Ink, clock: &Clock) {
    if let Some(icon) = icon {
        let style = &prefs.skin.icons;
        // The place in the row, from where the icon is.
        let slot = rect.left() / (style.size + style.spacing).max(1.0);
        icon.paint(ui, rect, devicon::movement_at(ui, dev, style, slot, clock));
    }
    if prefs.status_layout.batteries {
        paint_battery(ui.painter(), dev, rect, ink);
    }
}

/// How full a device's battery is, as a bar below its icon.  Devices without
/// a battery, or that don't report its level, have none.
fn paint_battery(painter: &Painter, dev: &DeviceSnapshot, icon: Rect, ink: Ink) {
    let Some((level, charging)) = dev.battery.filter(|_| dev.connected).and_then(|b| Some((b.level?, b.charging))) else { return };
    let p = palette();
    let bar = Rect::from_min_size(pos2(icon.left() + 2.0, icon.bottom() + BATTERY_GAP), vec2(icon.width() - 4.0, BATTERY_H));
    let color = match level {
        _ if charging => ink.readable(p.info),
        l if l < 0.15 => ink.readable(p.bad),
        l if l < 0.3 => ink.readable(p.warn),
        _ => ink.dim,
    };
    let radius = metrics::pill(BATTERY_H);
    painter.rect_filled(bar, radius, with_alpha(ink.text, 0.16));
    painter.rect_filled(bar.with_max_x(bar.left() + bar.width() * level.clamp(0.0, 1.0)), radius, color);
}

/// Logo pose and opacity for a runtime state.
pub fn logo_pose(view: RuntimeView, spin: GearSpin, t: f32, reduce: bool) -> (LogoPose, f32) {
    if reduce {
        return (if view == RuntimeView::Running { LogoPose::LIT } else { LogoPose::REST }, 1.0);
    }
    if t < sequence::BOOT_SECS {
        return (sequence::boot(t), sequence::boot_opacity(t));
    }
    let mut pose = match view {
        RuntimeView::Running => sequence::running(t),
        RuntimeView::Starting | RuntimeView::Stopping => sequence::busy(t),
        RuntimeView::Stopped => sequence::stopped(),
    };
    match spin {
        GearSpin::Off => pose.gear_angle = 0.0,
        GearSpin::Busy => {}
        GearSpin::Always => {
            if view == RuntimeView::Running {
                pose.gear_angle = t * std::f32::consts::TAU * 0.08;
            }
        }
    }
    (pose, if view == RuntimeView::Stopped { 0.75 } else { 1.0 })
}

/// The status window as a picture: it looks like the real one for these
/// preferences and devices, and nothing in it can be clicked.
#[derive(Default)]
pub struct Preview {
    background: BackgroundCache,
}

impl Preview {
    /// Draw it, as large as the window would be.
    pub fn show(&mut self, ui: &mut Ui, prefs: &Prefs, devices: &[DeviceSnapshot], icons: &mut DeviceIcons, now: f64) {
        let (skin, clock) = (&prefs.skin, Clock::new(now));
        let arranged = Arranged::new(ui.ctx(), devices, prefs, icons, &self.background, &clock);
        let m = margin(skin);
        let (whole, _) = ui.allocate_exact_size(arranged.layout.size + Vec2::splat(m * 2.0), egui::Sense::hover());
        let panel = Rect::from_min_size(whole.min + Vec2::splat(m), arranged.layout.size);
        let at = |rect: Rect| rect.translate(panel.min.to_vec2());
        ui.scope(|ui| {
            ui.multiply_opacity(skin.opacity);
            arranged.paint_panel(ui.painter(), panel, skin, &mut self.background, now);
            let title = at(arranged.layout.title);
            let reduce = motion::reduce_motion();
            let (pose, opacity) = logo_pose(RuntimeView::Running, skin.logo.spin, now as f32 + sequence::BOOT_SECS, reduce);
            paint_title(ui, title, prefs, arranged.ink, None, None, &pose, opacity, now);
            paint_title_buttons(ui.painter(), title, arranged.ink);
            for ((dev, icon), rect) in arranged.devices.iter().zip(&arranged.icons).zip(&arranged.layout.icons) {
                paint_device(ui, dev, icon.as_ref(), at(*rect), prefs, arranged.ink, &clock);
            }
            if let Some(graph) = &arranged.layout.graph {
                graph::paint_empty(ui.painter(), at(graph.plot), arranged.ink);
            }
            if !reduce && skin.logo.spin != GearSpin::Off {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use openvrx_core::device::DeviceClass;

    use super::*;

    /// The layout for this many devices: a headset, whose icon is 50 points
    /// wide in SteamVR, and others with square icons.
    fn layout(devices: usize, graph: bool) -> Layout {
        let skin = Skin::default();
        let h = skin.icons.size;
        let icons: Vec<Vec2> = (0..devices).map(|i| if i == 0 { vec2(50.0, h) } else { Vec2::splat(h) }).collect();
        Layout::new(&icons, h, skin.icons.spacing, graph)
    }

    #[test]
    fn the_window_has_the_size_of_steamvrs() {
        assert_eq!(layout(6, false).size, vec2(297.0, 150.0));
        assert_eq!(layout(7, false).size, vec2(342.0, 150.0));
        assert_eq!(layout(0, false).size.x, MIN_W);
        assert_eq!(layout(6, true).size, vec2(297.0, 272.0));
    }

    #[test]
    fn a_larger_icon_makes_room_and_smaller_ones_stand_in_its_middle() {
        let plain = Layout::new(&[Vec2::splat(32.0); 3], 32.0, 13.0, false);
        let layout = Layout::new(&[Vec2::splat(64.0), Vec2::splat(32.0), Vec2::splat(16.0)], 32.0, 13.0, false);
        assert_eq!(layout.size.y, plain.size.y + 32.0);
        let middle = layout.icons[0].center().y;
        assert!(layout.icons.iter().all(|icon| (icon.center().y - middle).abs() < 0.01), "{:?}", layout.icons);
        assert_eq!(layout.icons[0].top(), plain.icons[0].top());
    }

    #[test]
    fn icons_stay_inside_and_apart() {
        for devices in 1..12 {
            let layout = layout(devices, true);
            let inside = Rect::from_min_size(Pos2::ZERO, layout.size);
            assert!(layout.icons.iter().all(|r| inside.contains_rect(*r)));
            assert!(layout.icons.windows(2).all(|w| w[0].right() <= w[1].left()));
            assert!(layout.icons.iter().all(|r| r.top() >= layout.divider + DIVIDER));
        }
    }

    #[test]
    fn devices_are_shown_as_the_user_ordered_them() {
        let classes = [DeviceClass::GenericTracker, DeviceClass::TrackingReference, DeviceClass::HeadMountedDisplay, DeviceClass::Controller];
        let devices: Vec<DeviceSnapshot> = classes.into_iter().enumerate().map(|(i, class)| crate::model::test_device(i as u32, class)).collect();
        let shown = |layout: &StatusLayout| shown_devices(&devices, layout).iter().map(|d| d.descriptor.id.0).collect::<Vec<_>>();
        let mut layout = StatusLayout::default();
        assert_eq!(shown(&layout), [2, 3, 1, 0], "SteamVR's order");
        layout.show(DeviceKind::BaseStations, false);
        layout.shift(DeviceKind::Trackers, -1);
        layout.shift(DeviceKind::Trackers, -1);
        assert_eq!(shown(&layout), [2, 0, 3]);
    }

    #[test]
    fn a_gradient_stands_still_while_motion_is_reduced() {
        use std::sync::Arc;

        use openvrx_assets::{AssetLibrary, SteamVrInstall};
        use openvrx_core::device::DeviceClass;

        use crate::skin::IconTint;

        let devices = [crate::model::test_device(0, DeviceClass::HeadMountedDisplay)];
        let mut prefs = Prefs::default();
        prefs.skin.icons.tint = IconTint::Gradient;
        prefs.skin.icons.gradient.animate = true;
        let library = Arc::new(AssetLibrary::new(SteamVrInstall::from_locations(None, &[])));
        let mut icons = DeviceIcons::new(library);
        let ctx = egui::Context::default();
        let mut wait = |clock: Clock| {
            // The first frames of a context ask for others by themselves.
            let frame = |_| {
                let output = ctx.run(egui::RawInput::default(), |ctx| {
                    Arranged::new(ctx, &devices, &prefs, &mut icons, &BackgroundCache::default(), &clock);
                });
                output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
            };
            (0..5).map(frame).last().unwrap()
        };
        assert_eq!(wait(Clock::STILL), std::time::Duration::MAX);
        assert!(wait(Clock::new(1.0)) < std::time::Duration::from_millis(100));
    }

    #[test]
    fn battery_bars_fit_below_the_icons() {
        const { assert!(BATTERY_GAP + BATTERY_H < BELOW_ICONS) };
    }
}
