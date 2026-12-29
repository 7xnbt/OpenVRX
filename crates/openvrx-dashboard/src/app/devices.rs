//! The devices in the dashboard: their drivers' own icons, in the colors the
//! user chose for them in the app (Personalize), turning controllers and
//! trackers off, and the headset's IPD in view for a moment after its knob or
//! slider was moved, as SteamVR shows it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Color32, TextureOptions};
use openvrx_assets::tint::{DeviceIcon, IconArt, IconColors, IconSkin};
use openvrx_assets::{AssetLibrary, IconRequest, Slot};
use openvrx_brand::gradient::Rgba8;
use openvrx_brand::icons;
use openvrx_brand::theme::{palette, Tone};

use super::App;
use crate::state::{IpdView, Page, Picture, Role, Section};

/// How long the IPD stays in view after the knob came to rest.
pub(super) const IPD_SECONDS: Duration = Duration::from_secs(3);
/// Height the icons are read at, in pixels: sharp at the size the list of
/// devices shows them.
const ICON_PIXELS: u32 = 72;

/// The drivers' icons of the devices, read where SteamVR's drivers are kept
/// (OpenVRX's copy of them, or SteamVR itself), never copied anywhere.
#[derive(Default)]
pub(super) struct DeviceArt {
    /// Made when the icons are first wanted: it looks through the drivers.
    library: Option<Arc<AssetLibrary>>,
    /// Of the library, when the textures were made.
    generation: u64,
    /// Icons that were read, or that nobody has, and how they are painted
    /// ([`openvrx_assets::tint::Coat::key`]), by what is shown and its own
    /// colors.
    textures: HashMap<(IconRequest, (Option<Rgba8>, bool)), (u64, Picture)>,
}

/// How the device icons look, from the app's settings (`ui.toml`).  A value
/// that can't be read has its stock look, and the others count.
fn icon_skin(text: &str) -> IconSkin {
    let icons = || toml::from_str::<toml::Table>(text).ok()?.remove("skin")?.as_table_mut()?.remove("icons");
    let Some(toml::Value::Table(icons)) = icons() else { return IconSkin::default() };
    let mut skin: IconSkin = icons.clone().try_into().unwrap_or_else(|_| {
        let mut good = toml::Table::try_from(IconSkin::default()).unwrap_or_default();
        for (key, value) in icons {
            match (value, good.get(&key)) {
                // The values of a group, such as the gradient's, one by one.
                (toml::Value::Table(values), Some(toml::Value::Table(_))) => {
                    for (name, value) in values {
                        keep_if_good(&mut good, &[&key, &name], value);
                    }
                }
                (value, _) => keep_if_good(&mut good, &[&key], value),
            }
        }
        good.try_into().unwrap_or_default()
    });
    skin.gradient.sanitize();
    skin.tidy();
    skin
}

/// Put a value into these settings of the icons, unless they can't be read
/// with it.
fn keep_if_good(good: &mut toml::Table, path: &[&str], value: toml::Value) {
    let mut with = good.clone();
    let place = match path {
        [group, name] => with.get_mut(*group).and_then(toml::Value::as_table_mut).map(|group| (group, *name)),
        [name] => Some((&mut with, *name)),
        _ => None,
    };
    let Some((table, name)) = place else { return };
    table.insert(name.to_owned(), value);
    match with.clone().try_into::<IconSkin>() {
        Ok(_) => *good = with,
        Err(error) => tracing::warn!(key = path.join("."), %error, "a setting of the device icons can't be read; it keeps its stock value"),
    }
}

/// The same from a file.  When there is no reading it, [`super::news`] says
/// why.
pub(super) fn read_icon_skin(file: &Path) -> IconSkin {
    icon_skin(&std::fs::read_to_string(file).unwrap_or_default())
}

impl DeviceArt {
    /// The textures belong to a context that is gone.
    pub(super) fn forget(&mut self) {
        self.textures.clear();
    }

    /// The picture for an icon in these colors, as far as it is known now.
    /// `role` is the color of the device's role, and `own` what its icon has
    /// for itself.
    fn picture(&mut self, ctx: &egui::Context, request: &IconRequest, colors: &IconColors<'_>, role: Color32, own: &DeviceIcon) -> Picture {
        let library = self.library.get_or_insert_with(|| {
            let art = openvrx_assets::source::installed_art(&openvrx_core::logging::runtime_dir(), None);
            Arc::new(AssetLibrary::new(art))
        });
        if library.generation() != self.generation {
            self.generation = library.generation();
            self.textures.clear();
        }
        let request = own.request(request.clone());
        let key = (request, own.paint_key());
        let request = &key.0;
        let known = self.textures.get(&key);
        if let Some((_, picture @ Picture::Missing)) = known {
            return picture.clone();
        }
        let mut wanted = 0;
        let picture = match library.icon(request, ICON_PIXELS) {
            // Asked again in the next frame.
            Slot::Loading => return known.map_or(Picture::Loading, |(_, old)| old.clone()),
            Slot::Missing(why) => {
                tracing::debug!(?request, "no icon for a device: {why}");
                Picture::Missing
            }
            Slot::Ready(icon) => {
                let coat = colors.coat(request.state, role, own, icon.own);
                wanted = coat.key();
                if let Some((_, picture)) = known.filter(|(painted, _)| *painted == wanted) {
                    return picture.clone();
                }
                let image = IconArt::new(&icon.image).coated(&coat);
                let texture = ctx.load_texture("device-icon", image, TextureOptions::LINEAR);
                Picture::Ready { texture, average: Color32::TRANSPARENT }
            }
        };
        self.textures.insert(key, (wanted, picture.clone()));
        picture
    }
}

impl App {
    /// Have the icons of the devices ready while their list is shown.
    pub(super) fn load_device_icons(&mut self, ctx: &egui::Context) {
        if !self.view.open || self.state.page != Page::Settings(Section::Devices) {
            return;
        }
        if self.state.icon_skin != *self.look.icons() {
            self.state.icon_skin = self.look.icons().clone();
            self.view.dirty = true;
        }
        let palette = palette();
        let colors = self.state.icon_colors(&palette);
        for device in &self.state.devices {
            let own = self.state.icon_skin.own(device.icon.kind, &device.serial);
            let picture = self.device_art.picture(ctx, &device.icon, &colors, device.role.color(&palette), &own);
            let changed = match (&picture, self.state.device_icons.get(&device.id)) {
                (Picture::Ready { texture, .. }, Some(Picture::Ready { texture: old, .. })) => texture.id() != old.id(),
                (Picture::Missing, Some(Picture::Missing)) | (Picture::Loading, Some(Picture::Loading)) => false,
                _ => true,
            };
            if changed {
                self.state.device_icons.insert(device.id, picture);
                self.view.dirty = true;
            }
        }
        let ids: Vec<u32> = self.state.devices.iter().map(|d| d.id).collect();
        self.state.device_icons.retain(|id, _| ids.contains(id));
    }

    /// The textures of the icons are gone with the context.
    pub(super) fn forget_device_icons(&mut self) {
        self.device_art.forget();
        self.state.device_icons.clear();
    }

    /// The headset's own IPD knob or slider was moved to `metres`: show the
    /// distance in front of the user for a moment.
    pub(super) fn headset_ipd_moved(&mut self, metres: f32) {
        if !(metres.is_finite() && metres > 0.0) {
            return;
        }
        if self.state.ipd.is_none() {
            // It appears straight ahead, not where an earlier message was.
            self.view.follower = None;
        }
        let drawn_at = self.state.config.ipd.override_metres().map(|metres| metres * 1000.0);
        self.state.ipd = Some(IpdView { millimetres: metres * 1000.0, drawn_at });
        self.ipd_since = Some(Instant::now());
        for headset in self.state.devices.iter_mut().filter(|d| d.role == Role::Headset) {
            headset.ipd = Some(metres);
        }
        self.view.dirty = true;
    }

    /// Hide the IPD once the knob has rested for a while.
    pub(super) fn pass_ipd(&mut self) {
        if self.ipd_since.is_some_and(|since| since.elapsed() >= IPD_SECONDS) {
            self.ipd_since = None;
            self.state.ipd = None;
            self.view.dirty = true;
        }
    }

    /// Devices that were asked to turn off and are still on after a while:
    /// their drivers didn't do it, and the user hears so.
    pub(super) fn check_turning_off(&mut self) {
        let on = self.state.devices.iter().map(|d| (d.id, d.connected));
        for id in self.state.turning_off.check(on, Instant::now()) {
            let name = self.state.devices.iter().find(|d| d.id == id).map_or("Device", |d| d.role.name()).to_owned();
            self.notices.add(icons::POWER, Tone::Warn, &name, "It is still on: its driver didn't turn it off. Turn it off on the device.");
        }
    }
}

#[cfg(test)]
mod tests {
    use openvrx_assets::{IconKind, IconState, Rgba, SteamVrInstall};
    use openvrx_brand::color::{Mode, Swatches};
    use openvrx_brand::theme::Palette;

    use super::*;
    use crate::state::State;
    use openvrx_assets::tint::IconTint;

    #[test]
    fn the_icons_look_as_the_app_says() {
        let skin = icon_skin(
            "mode = \"dark\"\n[skin]\nopacity = 0.8\n[skin.icons]\ntint = \"gradient\"\nsize = \"big\"\n\
             from_the_future = 3\n[skin.icons.gradient]\nstops = [\"#FF0000\", \"#0000FF\"]\nangle = 725.0\nanimate = true\n",
        );
        assert_eq!((skin.tint, skin.size), (IconTint::Gradient, IconSkin::default().size), "one broken value costs only itself");
        assert_eq!((skin.gradient.stops.len(), skin.gradient.angle), (2, 5.0));
        let skin = icon_skin(
            "[skin.icons]\ntint = \"gradient\"\n[skin.icons.gradient]\nstops = [\"#FF0000\", \"#0000FF\"]\nspeed = \"fast\"\nangle = 90.0\n",
        );
        let red_to_blue = [Rgba8([255, 0, 0, 255]), Rgba8([0, 0, 255, 255])];
        assert_eq!((skin.tint, &skin.gradient.stops[..], skin.gradient.angle), (IconTint::Gradient, &red_to_blue[..], 90.0), "inside the gradient as well");
        assert_eq!(skin.gradient.speed, IconSkin::default().gradient.speed);
        for nothing in ["", "skin = 3", "[skin]\nicons = 1", "not toml"] {
            assert_eq!(icon_skin(nothing), IconSkin::default(), "{nothing}");
        }
    }

    /// Wait for the picture of an icon.
    fn wait(art: &mut DeviceArt, ctx: &egui::Context, request: &IconRequest, state: &State, palette: &Palette) -> egui::TextureHandle {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match art.picture(ctx, request, &state.icon_colors(palette), palette.hmd, &DeviceIcon::default()) {
                Picture::Ready { texture, .. } => return texture,
                _ if Instant::now() > deadline => panic!("no picture"),
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    /// What was given to a texture since the last look.
    fn painted(ctx: &egui::Context, texture: egui::TextureId) -> Option<Vec<Color32>> {
        let mut delta = ctx.tex_manager().write().take_delta();
        let index = delta.set.iter().rposition(|(id, _)| *id == texture)?;
        match delta.set.swap_remove(index).1.image {
            egui::ImageData::Color(image) => Some(image.pixels.clone()),
            egui::ImageData::Font(_) => None,
        }
    }

    #[test]
    fn icons_are_painted_once_in_the_users_colors() {
        let folder = std::env::temp_dir().join(format!("openvrx-dash-icons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let icons = folder.join("resources").join("icons");
        std::fs::create_dir_all(&icons).unwrap();
        // A made-up picture; the real ones are read where SteamVR keeps them.
        let png = Rgba { width: 8, height: 8, pixels: [0, 200, 0, 255].repeat(64) }.to_png().unwrap();
        std::fs::write(icons.join("headset_status_ready.png"), &png).unwrap();
        let library = Arc::new(AssetLibrary::new(SteamVrInstall::from_locations(Some(folder.clone()), &[])));
        let mut art = DeviceArt { generation: library.generation(), library: Some(library), ..DeviceArt::default() };
        let ctx = egui::Context::default();
        let request = IconRequest { driver: None, key: None, kind: IconKind::Headset, state: IconState::Ready, named: Vec::new(), own: None };
        let palette = Palette::new(Swatches::COASTAL, Mode::Dark);

        let mut state = State { icon_skin: IconSkin { tint: IconTint::Original, ..IconSkin::default() }, ..State::default() };
        let original = wait(&mut art, &ctx, &request, &state, &palette);
        assert!(painted(&ctx, original.id()).unwrap().iter().all(|p| p.g() == 200 && p.r() == 0), "as its driver drew it");

        state.icon_skin = icon_skin("[skin.icons]\ntint = \"gradient\"\n[skin.icons.gradient]\nstops = [\"#FF9900\", \"#00DDFF\"]\nangle = 0.0\nanimate = true\n");
        let gradient = wait(&mut art, &ctx, &request, &state, &palette);
        assert_ne!(gradient.id(), original.id(), "the choice shows at once");
        let pixels = painted(&ctx, gradient.id()).unwrap();
        assert!(pixels[0].r() > pixels[0].b() && pixels[71].b() > pixels[71].r(), "from one end to the other: {:?} {:?}", pixels[0], pixels[71]);

        // A gradient that moves in the app costs nothing here.
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(wait(&mut art, &ctx, &request, &state, &palette).id(), gradient.id());
        assert!(painted(&ctx, gradient.id()).is_none(), "painted once");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_picture_of_the_users_stands_in_for_the_drivers_icon() {
        let folder = std::env::temp_dir().join(format!("openvrx-dash-own-icon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let icons = folder.join("resources").join("icons");
        std::fs::create_dir_all(&icons).unwrap();
        let png = |color: [u8; 4]| Rgba { width: 8, height: 8, pixels: color.repeat(64) }.to_png().unwrap();
        std::fs::write(icons.join("headset_status_ready.png"), png([0, 200, 0, 255])).unwrap();
        let own = folder.join("own.png");
        std::fs::write(&own, png([200, 40, 90, 255])).unwrap();
        let text = format!(
            "[skin.icons]\ntint = \"original\"\n[skin.icons.kinds.headset]\npicture = '{}'\n[skin.icons.kinds.toaster]\nscale = 2.0\n\
             [skin.icons.devices.LHR-00000002]\npicture = 'C:/gone/picture.png'\n",
            own.display()
        );
        let mut state = State { icon_skin: icon_skin(&text), ..State::default() };
        assert_eq!(state.icon_skin.kinds.len(), 1, "a kind of a newer version costs only itself");
        let library = Arc::new(AssetLibrary::new(SteamVrInstall::from_locations(Some(folder.clone()), &[])));
        let mut art = DeviceArt { generation: library.generation(), library: Some(library), ..DeviceArt::default() };
        let (ctx, palette) = (egui::Context::default(), Palette::new(Swatches::COASTAL, Mode::Dark));
        let mut device = crate::sample::devices().remove(0);
        device.icon = IconRequest { driver: None, key: None, kind: IconKind::Headset, state: IconState::Ready, named: Vec::new(), own: None };
        let mut other = device.clone();
        (other.id, other.serial) = (9, "LHR-00000002".into());
        let ids = [device.id, other.id];
        state.devices = vec![device, other];
        let mut shown = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while shown.len() < 2 {
            assert!(Instant::now() < deadline, "no pictures");
            shown.clear();
            for device in &state.devices {
                let own = state.icon_skin.own(device.icon.kind, &device.serial);
                if let Picture::Ready { texture, .. } = art.picture(&ctx, &device.icon, &state.icon_colors(&palette), palette.hmd, &own) {
                    shown.push(texture);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut delta = ctx.tex_manager().write().take_delta();
        let mut middle = |id| {
            let index = delta.set.iter().rposition(|(texture, _)| *texture == id).unwrap();
            let egui::ImageData::Color(image) = delta.set.swap_remove(index).1.image else { panic!() };
            image.pixels[image.pixels.len() / 2 + image.size[0] / 2]
        };
        assert_eq!(middle(shown[0].id()), Color32::from_rgb(200, 40, 90), "device {}", ids[0]);
        assert_eq!(middle(shown[1].id()), Color32::from_rgb(0, 200, 0), "a picture that is gone: device {} has its driver's", ids[1]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Saves pictures of the devices' settings with the icons of the SteamVR
    /// on this PC, to look at them:
    /// `OVX_ICON_PICTURES=<folder> cargo test -p openvrx-dashboard --lib icon_pictures -- --ignored`
    #[test]
    #[ignore = "only makes pictures"]
    fn icon_pictures() {
        use crate::easel::{Easel, Panel};
        use crate::gpu::{Adapter, Canvas, Gpu};
        use openvrx_brand::look::Appearance;

        let folder = std::path::PathBuf::from(std::env::var_os("OVX_ICON_PICTURES").expect("OVX_ICON_PICTURES names a folder"));
        let gpu = Gpu::new(Adapter::Software).unwrap();
        let gradient = "tint = \"gradient\"\n[skin.icons.gradient]\nstops = [\"#FF5E62\", \"#FFC85A\", \"#8C5AFF\"]\nangle = 35.0\nanimate = true\n";
        for (mode, light) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
            for (tint, name) in [("tint = \"original\"", "original"), ("tint = \"role\"", "role"), (gradient, "gradient")] {
                let mut look = Appearance::default();
                (look.look.mode, look.look.night) = (mode, mode == Mode::Dark);
                let mut easel = Easel::new(&gpu, &look).unwrap();
                let mut state = crate::sample::state(easel.context());
                state.page = Page::Settings(Section::Devices);
                state.icon_skin = icon_skin(&format!("[skin.icons]\n{tint}\n"));
                let drivers = ["indexhmd", "indexcontroller", "indexcontroller", "htc", "tundra_labs", "nobody"];
                let kinds = [IconKind::Headset, IconKind::LeftController, IconKind::RightController, IconKind::Tracker, IconKind::Tracker, IconKind::Other];
                let states = [IconState::Ready, IconState::Ready, IconState::ReadyLow, IconState::Ready, IconState::Off, IconState::Ready];
                let library = AssetLibrary::new(SteamVrInstall::discover(None));
                let mut art = DeviceArt { generation: library.generation(), library: Some(Arc::new(library)), ..DeviceArt::default() };
                let palette = palette();
                for (index, device) in state.devices.iter_mut().enumerate() {
                    device.icon = IconRequest { driver: Some(drivers[index].into()), key: None, kind: kinds[index], state: states[index], named: Vec::new(), own: None };
                }
                let [width, height] = Panel::Main.pixels();
                let canvas = Canvas::new(&gpu, width, height).unwrap();
                for pass in 0..40 {
                    let colors = state.icon_colors(&palette);
                    let pictures = state.devices.iter().map(|d| (d.id, art.picture(easel.context(), &d.icon, &colors, d.role.color(&palette), &DeviceIcon::default())));
                    state.device_icons = pictures.collect();
                    easel.draw(&gpu, &canvas, Panel::Main, 1.0 + f64::from(pass) * 0.1, Vec::new(), &state, &mut Vec::new()).unwrap();
                    std::thread::sleep(Duration::from_millis(20));
                }
                let pixels: Vec<u8> = canvas.read(&gpu).unwrap().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
                let file = folder.join(format!("vr-devices-{light}-{name}.png"));
                image::save_buffer(file, &pixels, width, height, image::ExtendedColorType::Rgb8).unwrap();
            }
        }
    }
}
