//! Icons of the user's for their devices: for every kind of device, and for
//! single ones.  What isn't chosen here is as "All device icons" says.

use std::path::PathBuf;

use egui::{vec2, Rect, RichText, Sense, Stroke, StrokeKind, Ui};
use openvrx_assets::own_picture::Shape;
use openvrx_assets::tint::{DeviceIcon, Ground, IconAnimation, IconColors, IconSkin, IconTint};
use openvrx_assets::IconKind;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};
use openvrx_core::device::BatteryStatus;
use openvrx_core::{DeviceSnapshot, TrackingResult};

use super::editors::{self, Pick};
use super::{example, PageCtx};
use crate::devicon::{self, DeviceIcons};
use crate::model::{device_color, device_icon, display_name};
use crate::prefs::Prefs;

/// Whose icon it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// All devices of a kind.
    Kind(IconKind),
    /// One device, by its serial number.
    Device(String),
}

impl Default for Target {
    fn default() -> Self {
        Target::Kind(IconKind::Headset)
    }
}

impl Target {
    /// What it has for itself.
    fn of(&self, skin: &IconSkin) -> DeviceIcon {
        let own = match self {
            Target::Kind(kind) => skin.kinds.get(kind),
            Target::Device(serial) => skin.devices.get(serial),
        };
        own.cloned().unwrap_or_default()
    }

    fn put(&self, skin: &mut IconSkin, icon: DeviceIcon) {
        match self {
            _ if icon.is_empty() => match self {
                Target::Kind(kind) => drop(skin.kinds.remove(kind)),
                Target::Device(serial) => drop(skin.devices.remove(serial)),
            },
            Target::Kind(kind) => drop(skin.kinds.insert(*kind, icon)),
            Target::Device(serial) => drop(skin.devices.insert(serial.clone(), icon)),
        }
    }
}

/// What the group remembers.
#[derive(Default)]
pub struct State {
    pub(super) target: Target,
    icons: Option<DeviceIcons>,
}

pub fn reset(prefs: &mut Prefs) {
    prefs.skin.icons.kinds.clear();
    prefs.skin.icons.devices.clear();
}

/// Use a picture that was read for `target`.
pub fn use_picture(prefs: &mut Prefs, target: &Target, picture: PathBuf) {
    let icon = DeviceIcon { picture: Some(picture), ..target.of(&prefs.skin.icons) };
    target.put(&mut prefs.skin.icons, icon);
}

const fn kind_label(kind: IconKind) -> &'static str {
    match kind {
        IconKind::Headset => "Headset",
        IconKind::LeftController => "Left controller",
        IconKind::RightController => "Right controller",
        IconKind::Controller => "Other controllers",
        IconKind::Tracker => "Trackers",
        IconKind::BaseStation | IconKind::BaseStation2 => "Base stations",
        IconKind::Other => "Other devices",
    }
}

/// An icon that can be chosen, and a device that shows it.
struct Entry {
    target: Target,
    name: String,
    device: DeviceSnapshot,
}

/// All that can be chosen: the kinds, then the devices that are known, then
/// those that aren't here but have an icon of their own.
fn entries(real: &[DeviceSnapshot], skin: &IconSkin) -> (Vec<Entry>, Vec<Entry>) {
    let examples = example::devices(real);
    let kinds = IconKind::CUSTOM.into_iter().filter_map(|kind| {
        let like = if kind == IconKind::Controller { IconKind::LeftController } else { kind };
        let mut device = examples.iter().find(|d| devicon::kind_of(d).custom() == like)?.clone();
        if kind == IconKind::Controller {
            device.descriptor.handedness = None;
        }
        device.battery = None;
        Some(Entry { target: Target::Kind(kind), name: kind_label(kind).to_owned(), device })
    });
    let present = real.iter().filter(|d| !d.descriptor.serial.is_empty()).map(|d| {
        let end: String = d.descriptor.serial.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
        Entry { target: Target::Device(d.descriptor.serial.clone()), name: format!("{} …{end}", display_name(d)), device: d.clone() }
    });
    let elsewhere = skin.devices.keys().filter(|serial| real.iter().all(|d| d.descriptor.serial != **serial)).filter_map(|serial| {
        let mut device = examples.last()?.clone();
        device.descriptor.serial.clone_from(serial);
        Some(Entry { target: Target::Device(serial.clone()), name: serial.clone(), device })
    });
    (kinds.collect(), present.chain(elsewhere).collect())
}

/// `device` as it would be shown while all is well, and in other states.
fn states(device: &DeviceSnapshot) -> [(&'static str, DeviceSnapshot); 5] {
    let mut on = device.clone();
    (on.connected, on.activated, on.pose.result, on.battery) = (true, true, TrackingResult::Valid, None);
    let low = DeviceSnapshot { battery: Some(BatteryStatus { level: Some(0.08), charging: false }), ..on.clone() };
    let hidden = DeviceSnapshot { activated: false, ..on.clone() };
    let off = DeviceSnapshot { connected: false, ..on.clone() };
    let mut error = on.clone();
    error.pose.result = TrackingResult::Error;
    [("Tracked", on), ("Low battery", low), ("Hidden from apps", hidden), ("Off", off), ("Error", error)]
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let (kinds, devices) = entries(&ctx.model.devices, &ctx.prefs.skin.icons);
    // A device that was chosen can be gone.
    let known = |target: &Target| kinds.iter().chain(&devices).any(|entry| entry.target == *target);
    if !known(&ctx.state.personalize.device_icons.target) {
        ctx.state.personalize.device_icons.target = Target::default();
    }
    let text = "Give a kind of device, or one single device, an icon of its own: any picture, another color or another size.";
    ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
    tiles(ui, ctx, &kinds);
    if !devices.is_empty() {
        ui.add_space(2.0);
        ui.label(RichText::new("Only one device").font(font::semibold(12.0)).color(p.text_faint));
        tiles(ui, ctx, &devices);
    }

    let target = ctx.state.personalize.device_icons.target.clone();
    let Some(entry) = kinds.iter().chain(&devices).find(|entry| entry.target == target) else { return };
    ui.separator();
    ui.label(RichText::new(&entry.name).font(font::semibold(14.0)).color(p.text_strong));
    preview(ui, ctx, entry);
    editor(ui, ctx, &target);
}

/// The icons to choose from.  Those that are different from the others have
/// a dot.
fn tiles(ui: &mut Ui, ctx: &mut PageCtx<'_>, entries: &[Entry]) {
    let p = palette();
    let gap = 8.0;
    let columns = ((ui.available_width() + gap) / (font::grown(96.0) + gap)).floor().max(1.0);
    let width = ((ui.available_width() + gap) / columns - gap).floor();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for entry in entries {
            let selected = ctx.state.personalize.device_icons.target == entry.target;
            let (rect, response) = ui.allocate_exact_size(vec2(width, 56.0 + font::grown(18.0)), Sense::click());
            let response = response.on_hover_text(&entry.name).on_hover_cursor(egui::CursorIcon::PointingHand);
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, &entry.name));
            if response.clicked() {
                ctx.state.personalize.device_icons.target = entry.target.clone();
            }
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let fill = match () {
                _ if selected => p.tint(p.accent, 0.12),
                _ if response.hovered() => p.tint(p.accent, 0.05),
                _ => p.well,
            };
            let edge = if selected || response.has_focus() { Stroke::new(1.5, p.accent) } else { Stroke::new(1.0, p.stroke) };
            ui.painter().rect(rect, metrics::corner(10), fill, edge, StrokeKind::Inside);
            let place = Rect::from_center_size(rect.center_top() + vec2(0.0, 30.0), vec2(36.0, 36.0));
            paint(ui, ctx, &entry.device, place, fill);
            let color = if selected { p.text_strong } else { p.text };
            let name = widgets::elided(ui, &entry.name, font::regular(12.0), color, rect.width() - 10.0);
            let at = rect.center_bottom() - vec2(name.size().x / 2.0, 6.0 + name.size().y);
            ui.painter().galley(at, name, color);
            if !entry.target.of(&ctx.prefs.skin.icons).is_empty() {
                ui.painter().circle_filled(rect.right_top() + vec2(-10.0, 10.0), 3.5, p.accent);
            }
        }
    });
}

/// The icon in every state that looks different.
fn preview(ui: &mut Ui, ctx: &mut PageCtx<'_>, entry: &Entry) {
    let p = palette();
    let states = states(&entry.device);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0 + font::grown(18.0)), Sense::hover());
    ui.painter().rect(rect, metrics::corner(10), p.well, Stroke::new(1.0, p.stroke), StrokeKind::Inside);
    let step = rect.width() / states.len() as f32;
    for (i, (name, device)) in states.iter().enumerate() {
        let x = rect.left() + (i as f32 + 0.5) * step;
        paint(ui, ctx, device, Rect::from_center_size(egui::pos2(x, rect.top() + 30.0), vec2(36.0, 36.0)), p.well);
        let label = widgets::elided(ui, name, font::regular(11.5), p.text_dim, step - 6.0);
        ui.painter().galley(egui::pos2(x - label.size().x / 2.0, rect.bottom() - 6.0 - label.size().y), label, p.text_dim);
    }
}

/// Paint the icon of a device on something that is filled with `back`.
fn paint(ui: &Ui, ctx: &mut PageCtx<'_>, device: &DeviceSnapshot, place: Rect, back: egui::Color32) {
    let icons = ctx.state.personalize.device_icons.icons.get_or_insert_with(|| DeviceIcons::new(ctx.library.clone()));
    let (p, now) = (palette(), devicon::time(ctx.now));
    let colors = IconColors::adapted(&p, &ctx.prefs.skin.icons, Ground::of(back), now);
    let shown = devicon::Shown { height: 36.0, slot: 0.0, now, glyph: device_icon(device), glyph_size: 26.0 };
    icons.paint(ui, device, place, &colors, device_color(&p, device), shown);
}

fn editor(ui: &mut Ui, ctx: &mut PageCtx<'_>, target: &Target) {
    let p = palette();
    let mut icon = target.of(&ctx.prefs.skin.icons);
    let before = icon.clone();
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        let label = if icon.picture.is_some() { "Change picture…" } else { "Choose a picture…" };
        editors::pick_button(ui, ctx, label, icons::IMAGE, Pick::DeviceIcon(target.clone()));
        if ui.add_enabled(!icon.is_empty(), Btn::ghost("Like the others").icon(icons::ARROW_COUNTER_CLOCKWISE).small()).clicked() {
            icon = DeviceIcon::default();
        }
    });
    if let Some(picture) = icon.picture.clone() {
        if editors::chosen_file(ui, &picture, "Use the driver's icon") {
            (icon.picture, icon.shape, icon.recolor) = (None, None, None);
        } else if !picture.is_file() {
            widgets::callout(ui, icons::WARNING, Tone::Warn, "This picture is gone. The driver's icon stands in for it.");
        }
    }
    if icon.picture.is_some() {
        let mut shape = icon.shape.unwrap_or_default();
        widgets::setting_row(ui, "Shape", "", |ui| {
            if widgets::segmented(ui, "device-icon-shape", &mut shape, &Shape::ALL.map(|shape| (shape, shape.label()))).changed() {
                icon.shape = Some(shape).filter(|shape| *shape != Shape::default());
            }
        });
        let mut recolor = icon.recolor.unwrap_or(false);
        widgets::setting_row(ui, "Recolor it", "Like the drivers' icons. Good for pictures of one color.", |ui| {
            if widgets::toggle(ui, &mut recolor).changed() {
                icon.recolor = Some(true).filter(|_| recolor);
            }
        });
    }
    if icon.picture.is_none() || icon.recolor == Some(true) {
        let mut color = icon.color.map(|color| color.rgb_part());
        let style = &ctx.prefs.skin.icons;
        let automatic = if style.tint == IconTint::Custom { style.color.rgb_part() } else { ctx.prefs.look.swatches.slate };
        editors::optional_color(ui, "Color", "Warnings and errors keep their own", &mut color, automatic);
        if color != icon.color.map(|color| color.rgb_part()) {
            icon.color = color.map(crate::skin::Rgba8::rgb);
        }
    } else {
        let text = "A picture keeps its colors. It turns gray while the device is off, and gets a dot for warnings and errors.";
        ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
    }
    let mut scale = icon.scale();
    widgets::setting_row(ui, "Size", "In the status window, next to the others", |ui| {
        let slider = widgets::slider(&mut scale, DeviceIcon::SCALE).percent().step_by(0.05);
        if ui.add(slider).changed() {
            icon.scale = Some(scale).filter(|scale| (*scale - 1.0).abs() > 0.001);
        }
    });
    ui.label(RichText::new("Animation").font(font::regular(14.0)).color(p.text_strong));
    let mut moves = icon.animation;
    let mut options = vec![(None, "Like the others")];
    options.extend(IconAnimation::ALL.map(|animation| (Some(animation), animation.label())));
    if widgets::chips(ui, "device-icon-animation", &mut moves, &options).changed() {
        icon.animation = moves;
    }
    if icon != before {
        target.put(&mut ctx.prefs.skin.icons, icon);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_counts_more_than_its_kind_and_empty_ones_arent_kept() {
        let mut prefs = Prefs::default();
        let (kind, one) = (Target::Kind(IconKind::Tracker), Target::Device("LHR-00000001".into()));
        use_picture(&mut prefs, &kind, "C:/pictures/all.png".into());
        use_picture(&mut prefs, &one, "C:/pictures/one.png".into());
        let icons = &prefs.skin.icons;
        assert_eq!(icons.own(IconKind::Tracker, "LHR-00000001").picture, Some("C:/pictures/one.png".into()));
        assert_eq!(icons.own(IconKind::Tracker, "LHR-00000002").picture, Some("C:/pictures/all.png".into()));
        assert!(icons.own(IconKind::Headset, "LHR-00000003").is_empty());
        for target in [kind, one] {
            target.put(&mut prefs.skin.icons, DeviceIcon::default());
        }
        assert_eq!(prefs, Prefs::default());
    }

    #[test]
    fn all_kinds_and_devices_that_are_gone_can_be_chosen() {
        let mut skin = IconSkin::default();
        Target::Device("LHR-00000009".into()).put(&mut skin, DeviceIcon { scale: Some(1.5), ..Default::default() });
        let mut real = example::devices(&[]);
        real.truncate(2);
        let (kinds, devices) = entries(&real, &skin);
        assert_eq!(kinds.iter().map(|entry| entry.target.clone()).collect::<Vec<_>>(), IconKind::CUSTOM.map(Target::Kind));
        for entry in &kinds {
            let Target::Kind(kind) = entry.target else { panic!() };
            assert_eq!(devicon::kind_of(&entry.device).custom(), kind, "the tile shows its own icon");
        }
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[2].target, Target::Device("LHR-00000009".into()));
        assert_eq!(devices[2].device.descriptor.serial, "LHR-00000009");
    }
}
