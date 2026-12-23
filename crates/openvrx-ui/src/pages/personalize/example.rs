//! Pictures of a look: a small one for a theme, and devices for the status
//! window's preview.  They say "example" where somebody could take them for
//! real hardware.

use egui::{pos2, vec2, Align2, Color32, CornerRadius, Painter, Rect, Stroke, StrokeKind, Ui};
use openvrx_brand::color::Rgb;
use openvrx_brand::icons;
use openvrx_brand::logo::LogoPose;
use openvrx_brand::look::Look;
use openvrx_brand::theme::{c, font, with_alpha, Palette};
use openvrx_core::device::{BatteryStatus, DeviceClass, DeviceDescriptor, DeviceId, DeviceSnapshot, Handedness};
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::time::Timestamp;

use crate::prefs::Prefs;
use crate::skin::{self, BackgroundCache, Border, IconTint, Ink, Skin};

/// A window in these colors with a small status window on it.
pub fn tile(ui: &Ui, rect: Rect, prefs: &Prefs, background: &mut BackgroundCache, now: f64) {
    let look = &prefs.look;
    let p = Palette::of(look);
    let painter = ui.painter_at(rect.expand(1.0));
    // The theme's own corners, whatever they are now.
    let corner = |points: f32| look.corners.radius(points);
    painter.rect_filled(rect, corner(9.0), p.bg0);

    // Right: a card with two lines of text and a button.
    let card = Rect::from_min_max(pos2(rect.right() - rect.width() * 0.36, rect.top() + 9.0), rect.max - vec2(9.0, 9.0));
    painter.rect(card, corner(5.0), p.surface, Stroke::new(1.0, p.stroke), StrokeKind::Inside);
    let inner = card.shrink(7.0);
    for (line, (width, color)) in [(0.9, p.text_strong), (0.65, p.text_dim)].into_iter().enumerate() {
        let top = inner.top() + line as f32 * 8.0;
        painter.rect_filled(Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width() * width, 3.0)), corner(1.5), color);
    }
    let button = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 12.0), inner.max);
    painter.rect_filled(button, corner(4.0), p.accent);
    painter.rect_filled(Rect::from_center_size(button.center(), vec2(button.width() * 0.4, 3.0)), corner(1.5), p.accent_ink);

    let window = Rect::from_min_max(rect.min + vec2(9.0, 9.0), pos2(card.left() - 9.0, rect.bottom() - 9.0));
    status_window(&painter, window, &prefs.skin, look, background, now);
}

/// A small status window with the logo, a line for the title and four
/// devices.  Returns its corners.
pub fn status_window(painter: &Painter, window: Rect, skin: &Skin, look: &Look, background: &mut BackgroundCache, now: f64) -> CornerRadius {
    let p = Palette::of(look);
    // Everything is half as large as in the real one.
    let radius = CornerRadius::same((skin.corner_radius * 0.5).min(window.height() * 0.5).round() as u8);
    if skin.shadow {
        painter.rect_filled(window.translate(vec2(0.0, 2.0)).expand(1.0), radius, Color32::from_black_alpha(40));
    }
    skin::paint_background(painter, window, radius, &skin.background, background, now, !p.is_light());
    skin::paint_border(painter, window, radius, &Border { width: skin.border.width.min(2.0), ..skin.border.clone() });
    let ink = Ink::new(skin, background, look);
    let logo = Rect::from_min_size(window.min + vec2(7.0, 6.0), vec2(18.0, 18.0));
    skin::paint_logo(painter, logo, &skin.logo, &LogoPose::REST, now, 1.0);
    let title = Rect::from_min_size(pos2(logo.right() + 4.0, logo.center().y - 1.5), vec2(26.0, 3.0));
    painter.rect_filled(title, look.corners.radius(1.5), ink.text);

    const ICON: f32 = 13.0;
    let y = window.bottom() - 13.0;
    painter.hline(window.shrink(7.0).x_range(), y - 11.0, Stroke::new(1.0, with_alpha(ink.text, 0.2)));
    let devices = [(icons::VIRTUAL_REALITY, p.hmd), (icons::GAME_CONTROLLER, p.left), (icons::GAME_CONTROLLER, p.right), (icons::CUBE, p.station)];
    for (i, (glyph, role)) in devices.into_iter().enumerate() {
        let color = match skin.icons.tint {
            IconTint::Role => ink.readable(role),
            IconTint::Custom => skin.icons.color.color32(),
            IconTint::Gradient => {
                let [r, g, b, _] = skin.icons.gradient.average();
                c(Rgb::from_linear([r, g, b]))
            }
            IconTint::Theme => c(if ink.on_dark { look.swatches.sky } else { look.swatches.slate }),
            // SteamVR's own art isn't shown here.
            IconTint::Original => ink.text,
        };
        let at = pos2(window.left() + 14.0 + i as f32 * (ICON + 5.0), y);
        painter.text(at, Align2::CENTER_CENTER, glyph, font::icon(ICON / font::scale()), color);
    }
    radius
}

/// Devices to show the status window with: one of every kind, with full and
/// empty batteries.  They look like the `real` ones of the same kind and hand,
/// so the window is shown with the icons it will have.
pub fn devices(real: &[DeviceSnapshot]) -> Vec<DeviceSnapshot> {
    let looks = |class: DeviceClass, handedness: Option<Handedness>| {
        let same_kind = || real.iter().map(|d| &d.descriptor).filter(|d| d.class == class);
        let like = same_kind().find(|d| d.handedness == handedness).or_else(|| same_kind().next());
        let look = |d: &DeviceDescriptor| {
            let mut appearance = d.appearance.clone();
            if d.handedness != handedness {
                // Those show the other hand's.
                appearance.status_icons.clear();
            }
            (appearance, d.model.clone())
        };
        like.map(look).unwrap_or_else(|| (Default::default(), "Example".to_owned()))
    };
    let device = |id: u32, class: DeviceClass, handedness: Option<Handedness>, battery: Option<(f32, bool)>| DeviceSnapshot {
        descriptor: DeviceDescriptor {
            id: DeviceId(id),
            class,
            serial: format!("EXAMPLE-{id}"),
            model: looks(class, handedness).1,
            manufacturer: String::new(),
            tracking_system: String::new(),
            provider: "example".to_owned(),
            firmware: String::new(),
            interfaces: Vec::new(),
            autospawn: false,
            handedness,
            appearance: looks(class, handedness).0,
        },
        connected: true,
        pose: Pose { result: TrackingResult::Valid, ..Default::default() },
        input: Default::default(),
        battery: battery.map(|(level, charging)| BatteryStatus { level: Some(level), charging }),
        first_seen: Timestamp::ZERO,
        last_update: Timestamp::ZERO,
        activated: true,
        pose_updates: 0,
        display_modes: Vec::new(),
        quality: None,
        can_power_off: false,
        ipd: None,
    };
    vec![
        device(0, DeviceClass::HeadMountedDisplay, None, None),
        device(1, DeviceClass::Controller, Some(Handedness::Left), Some((0.82, false))),
        device(2, DeviceClass::Controller, Some(Handedness::Right), Some((0.11, false))),
        device(3, DeviceClass::TrackingReference, None, None),
        device(4, DeviceClass::TrackingReference, None, None),
        device(5, DeviceClass::GenericTracker, None, Some((0.46, true))),
    ]
}
