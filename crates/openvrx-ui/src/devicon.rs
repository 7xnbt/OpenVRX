//! Device status icons.
//!
//! Each device shows the status icon its SteamVR driver ships (loaded at
//! run time from the user's SteamVR install, never bundled), at the size
//! chosen in Personalize.  Icons can be recolored: to the palette, to the
//! color of the device's role, to one color, or to a gradient that can move
//! ([`openvrx_assets::tint`]).  The Devices page shows them in the same
//! colors.  Single icons can have a color, a size and a movement of their
//! own, or be a picture of the user's ([`IconSkin::own`]).  A device whose
//! driver has no icon gets SteamVR's generic one for its kind, as in SteamVR;
//! OpenVRX draws none of its own.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use egui::{vec2, Color32, TextureHandle, TextureOptions, Ui, Vec2};
use openvrx_assets::devices::request_for;
pub use openvrx_assets::devices::{kind_of, state_of};
use openvrx_assets::tint::{DeviceIcon, IconArt, IconColors, IconMotion, IconSkin};
use openvrx_assets::{AssetLibrary, IconRequest, IconState, Slot};
use openvrx_brand::gradient::Rgba8;
use openvrx_brand::motion;
use openvrx_core::DeviceSnapshot;

/// Icons that move are drawn again this often.
const FRAME: Duration = Duration::from_millis(33);

// ---------------------------------------------------------------------------
// Icons

struct Icon {
    art: IconArt,
    texture: TextureHandle,
    /// How the texture is painted ([`openvrx_assets::tint::Coat::key`]).
    painted: u64,
}

/// A device icon ready to paint.
pub struct IconTexture {
    pub texture: TextureHandle,
    /// Size in points.
    pub size: Vec2,
}

impl IconTexture {
    /// Paint it into `rect`, moved as `movement` says.
    pub fn paint(&self, ui: &Ui, rect: egui::Rect, movement: IconMotion) {
        let size = rect.size() * movement.scale;
        let shown = egui::Rect::from_center_size(rect.center() - vec2(0.0, movement.lift * rect.height()), size);
        let texture = egui::load::SizedTexture::new(self.texture.id(), size);
        let faded = Color32::WHITE.gamma_multiply(movement.alpha);
        egui::Image::from_texture(texture).tint(faded).rotate(movement.angle, Vec2::splat(0.5)).paint_at(ui, shown);
    }
}

/// The time for icons that move, in seconds; `None`, at which they and their
/// colors stand still, while the user wants less motion.
pub fn time(now: f64) -> Option<f64> {
    (!motion::reduce_motion()).then_some(now)
}

/// What a device's icon has for itself.
pub fn own(skin: &IconSkin, dev: &DeviceSnapshot) -> DeviceIcon {
    skin.own(kind_of(dev), &dev.descriptor.serial)
}

/// Where a device's icon is in its movement at the time `now` (see
/// [`time`]), and another frame when there is one: icons blink while their
/// device searches, and those of connected devices move the way the user
/// chose.  `slot` is the icon's place among the others, 0 for the first.
pub fn movement(ui: &Ui, dev: &DeviceSnapshot, skin: &IconSkin, slot: f32, now: Option<f64>) -> IconMotion {
    let Some(now) = now else { return IconMotion::STILL };
    let searching = matches!(state_of(dev), IconState::Searching | IconState::SearchingAlert);
    // Only devices that are there move; a searching one blinks instead.
    let own = own(skin, dev);
    let animation = own.animation.unwrap_or(skin.animation);
    let moved = if searching && skin.blink {
        let phase = (now * 1.6).fract() as f32 * std::f32::consts::TAU;
        IconMotion { alpha: 0.35 + 0.65 * (0.5 + 0.5 * phase.cos()), ..IconMotion::STILL }
    } else if skin.moves(animation) && dev.connected && !searching {
        skin.motion_of(animation, now, slot)
    } else {
        return IconMotion::STILL;
    };
    ui.ctx().request_repaint_after(FRAME);
    moved
}

/// A device's icon, or why there is none.
pub enum DevicePicture {
    /// It is being read.
    Loading,
    /// Neither its driver nor SteamVR has one: a glyph stands in.
    Missing,
    /// Here it is.
    Icon(IconTexture),
}

impl DevicePicture {
    /// Paint it into `rect`, as large as fits.  Where there is no icon, the
    /// `glyph` of [`openvrx_brand::icons`] stands in, in `color`; nothing is
    /// painted while the icon loads.
    pub fn paint(&self, ui: &Ui, rect: egui::Rect, glyph: &str, glyph_size: f32, color: Color32, movement: IconMotion) {
        match self {
            DevicePicture::Loading => {}
            DevicePicture::Missing => {
                let place = rect.center() - vec2(0.0, movement.lift * rect.height());
                let font = openvrx_brand::theme::font::icon(glyph_size * movement.scale);
                ui.painter().text(place, egui::Align2::CENTER_CENTER, glyph, font, color.gamma_multiply(movement.alpha));
            }
            DevicePicture::Icon(icon) => {
                let scale = (rect.width() / icon.size.x).min(rect.height() / icon.size.y);
                icon.paint(ui, egui::Rect::from_center_size(rect.center(), icon.size * scale), movement);
            }
        }
    }
}

/// How [`DeviceIcons::paint`] shows an icon.
pub struct Shown<'a> {
    /// The height its texture is made for, in points: the largest at which it
    /// is shown, so that one texture serves for all.
    pub height: f32,
    /// Its place among the others, for what moves one after another.
    pub slot: f32,
    /// The time for what moves ([`time`]).
    pub now: Option<f64>,
    /// What stands in where there is no icon, and its size.
    pub glyph: &'a str,
    pub glyph_size: f32,
}

/// The device icons and their textures.
pub struct DeviceIcons {
    library: Arc<AssetLibrary>,
    /// By what is shown, its height in pixels, and its own colors.
    icons: HashMap<(IconRequest, u32, (Option<Rgba8>, bool)), Icon>,
    generation: u64,
}

impl DeviceIcons {
    pub fn new(library: Arc<AssetLibrary>) -> Self {
        DeviceIcons { generation: library.generation(), library, icons: HashMap::new() }
    }

    /// Paint a device's icon into `place`, as large as fits, with what it has
    /// for itself and as it moves.  `role` is the color of the device's role.
    pub fn paint(&mut self, ui: &Ui, dev: &DeviceSnapshot, place: egui::Rect, colors: &IconColors<'_>, role: Color32, shown: Shown<'_>) {
        let skin = colors.skin();
        let own = own(skin, dev);
        let picture = self.get(ui.ctx(), dev, shown.height, colors, role, &own);
        let state = state_of(dev);
        let moving = matches!(picture, DevicePicture::Icon(_)) && colors.coat(state, role, &own, own.picture.is_some()).is_moving();
        if let Some(wait) = colors.repaint_after().filter(|_| moving) {
            ui.ctx().request_repaint_after(wait);
        }
        let shift = movement(ui, dev, skin, shown.slot, shown.now);
        picture.paint(ui, place, shown.glyph, shown.glyph_size, colors.glyph(state, role, &own), shift);
    }

    /// The icon of a device at `height` points in these colors, with what it
    /// has for itself in `own`.  `role` is the color of the device's role.
    /// SteamVR's generic icon for its kind stands in for a driver that has
    /// none, as in SteamVR.
    ///
    /// The colors of an icon depend on nothing but its request, or devices
    /// that share a texture would paint it over again and again.
    pub fn get(&mut self, ctx: &egui::Context, dev: &DeviceSnapshot, height: f32, colors: &IconColors<'_>, role: Color32, own: &DeviceIcon) -> DevicePicture {
        if self.library.generation() != self.generation {
            self.generation = self.library.generation();
            self.icons.clear();
        }
        let ppp = ctx.pixels_per_point();
        let height_px = (height * ppp).round().clamp(8.0, 512.0) as u32;

        let request = own.request(request_for(dev));
        let image = match self.library.icon(&request, height_px) {
            Slot::Loading => return DevicePicture::Loading,
            Slot::Missing(why) => {
                tracing::debug!("no status icon for {}: {why}", dev.descriptor.model);
                return DevicePicture::Missing;
            }
            Slot::Ready(icon) => icon,
        };

        let coat = colors.coat(request.state, role, own, image.own);

        // Keep the cache bounded: state changes and new sizes add icons.
        // Two devices can have the same picture and colors of their own.
        let key = (request, height_px, own.paint_key());
        if self.icons.len() > 128 && !self.icons.contains_key(&key) {
            self.icons.clear();
        }
        let wanted = coat.key();
        let icon = self.icons.entry(key).or_insert_with(|| {
            let art = IconArt::new(&image.image);
            let texture = ctx.load_texture("device-icon", art.coated(&coat), TextureOptions::LINEAR);
            Icon { art, texture, painted: wanted }
        });
        if icon.painted != wanted {
            icon.texture.set(icon.art.coated(&coat), TextureOptions::LINEAR);
            icon.painted = wanted;
        }
        let [width, height] = icon.art.size().map(|side| side as f32);
        DevicePicture::Icon(IconTexture { texture: icon.texture.clone(), size: vec2(width, height) / ppp })
    }
}

#[cfg(test)]
mod tests {
    use openvrx_assets::tint::Ground;
    use openvrx_brand::theme::Palette;
    use openvrx_core::device::DeviceClass;

    use super::*;
    use crate::skin::IconTint;

    /// Wait for the icon of a device.
    fn picture(icons: &mut DeviceIcons, ctx: &egui::Context, dev: &DeviceSnapshot) -> DevicePicture {
        let palette = Palette::default();
        let skin = IconSkin { tint: IconTint::Original, ..IconSkin::default() };
        let colors = IconColors::new(&palette, &skin, Ground::of(Color32::WHITE), None);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match icons.get(ctx, dev, 32.0, &colors, palette.hmd, &own(&skin, dev)) {
                DevicePicture::Loading if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(5)),
                other => return other,
            }
        }
    }

    #[test]
    fn lists_show_the_drivers_icon_then_steamvrs_then_a_glyph() {
        use openvrx_assets::SteamVrInstall;
        use openvrx_core::device::DeviceAppearance;

        let folder = std::env::temp_dir().join(format!("openvrx-ui-devicon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let runtime = folder.join("SteamVR");
        let png = openvrx_assets::Rgba { width: 4, height: 8, pixels: vec![200; 4 * 8 * 4] }.to_png().unwrap();
        let mine = runtime.join("drivers").join("mine").join("resources").join("icons");
        let generic = runtime.join("resources").join("icons");
        for folder in [&mine, &generic] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let manifest = runtime.join("drivers").join("mine").join("driver.vrdrivermanifest");
        std::fs::write(manifest, r#"{ "name": "mine" }"#).unwrap();
        // Made-up pictures; the real ones are read where SteamVR keeps them.
        std::fs::write(mine.join("controller_status_ready.png"), &png).unwrap();
        std::fs::write(generic.join("tracker_status_ready.png"), &png).unwrap();
        let library = Arc::new(AssetLibrary::new(SteamVrInstall::from_locations(Some(runtime), &[])));
        let mut icons = DeviceIcons::new(library);
        let ctx = egui::Context::default();
        let device = |id, class, driver: &str| {
            let mut dev = crate::model::test_device(id, class);
            dev.descriptor.appearance = DeviceAppearance { icon_driver: Some(driver.into()), ..DeviceAppearance::default() };
            dev
        };

        let DevicePicture::Icon(icon) = picture(&mut icons, &ctx, &device(1, DeviceClass::Controller, "mine")) else {
            panic!("the driver's own icon")
        };
        assert_eq!(icon.size, vec2(16.0, 32.0), "as high as asked, in its own shape");
        assert!(matches!(picture(&mut icons, &ctx, &device(2, DeviceClass::GenericTracker, "other")), DevicePicture::Icon(_)), "SteamVR's for a driver without one");
        assert!(matches!(picture(&mut icons, &ctx, &device(3, DeviceClass::TrackingReference, "other")), DevicePicture::Missing), "a glyph where nobody has one");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
