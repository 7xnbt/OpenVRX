//! The status window with its menus, notes and hints as they lie over each
//! other and over a window with text, for looks with different backgrounds.

use egui::{pos2, vec2, Align2, Color32, Context, FontId, LayerId, Pos2};
use image::{Rgb, RgbImage, RgbaImage};
use openvrx_brand::color::Mode;
use openvrx_brand::look::Look;
use openvrx_core::device::{BatteryStatus, DeviceClass};

use super::*;
use crate::devicon::DeviceIcons;
use crate::menu::{MenuEnv, MenuKind, Menus};
use crate::model::test_device;
use crate::skin::{Background, Basis, FillKind};
use crate::status::{StatusCtx, StatusWindow};

/// The room for a menu's shadow, which is part of its window.
const SHADOW: f32 = 14.0;

/// Draw something for two seconds, with the pointer resting there.  It is
/// see-through where nothing is.
pub(super) fn shot(gpu: &Gpu, prefs: &Prefs, size: Vec2, pointer: Option<Pos2>, mut draw: impl FnMut(&Context, f64)) -> RgbaImage {
    let ctx = Context::default();
    theme::install_look(&ctx, &prefs.appearance());
    let mut painter = Painter::new(gpu).unwrap();
    let pixels = (size * SCALE).round();
    let canvas = Canvas::new(gpu, pixels.x as u32, pixels.y as u32).unwrap();
    for pass in 0..20 {
        let now = 10.0 + f64::from(pass) * 0.1;
        let info = ViewportInfo { native_pixels_per_point: Some(SCALE), focused: Some(true), ..Default::default() };
        let input = RawInput {
            viewports: std::iter::once((egui::ViewportId::ROOT, info)).collect(),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(now),
            focused: true,
            events: pointer.filter(|_| pass == 3).map(egui::Event::PointerMoved).into_iter().collect(),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| draw(ctx, now));
        painter.update(gpu, &output.textures_delta).unwrap();
        let shapes = ctx.tessellate(output.shapes, output.pixels_per_point);
        painter.paint(gpu, &canvas, &shapes, output.pixels_per_point).unwrap();
        painter.forget(&output.textures_delta.free);
        std::thread::sleep(Duration::from_millis(25));
    }
    RgbaImage::from_raw(pixels.x as u32, pixels.y as u32, canvas.read(gpu).unwrap()).unwrap()
}

/// Lay `window` over what is there, as the desktop does.
fn lay(desktop: &mut RgbImage, window: &RgbaImage, at: Pos2) {
    let at = (at.to_vec2() * SCALE).round();
    for (x, y, over) in window.enumerate_pixels() {
        let (x, y) = (x as f32 + at.x, y as f32 + at.y);
        if let Some(under) = desktop.get_pixel_mut_checked(x as u32, y as u32).filter(|_| x >= 0.0 && y >= 0.0) {
            let through = 255 - u16::from(over[3]);
            under.0 = std::array::from_fn(|i| over[i].saturating_add((u16::from(under[i]) * through / 255) as u8));
        }
    }
}

#[test]
#[ignore = "only makes pictures"]
fn menu_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    // Dark water, a bright sky, and a sun between them.
    let own = folder.join("own-background.png");
    let pixel = |x: u32, y: u32| match (x as f32 - 420.0).hypot(y as f32 - 150.0) {
        r if r < 60.0 => Rgb([255, 250, 220]),
        _ if y > 200 + (x / 9) % 24 => Rgb([8, 26 + (y / 12) as u8, 40 + ((x + y * 3) / 7 % 30) as u8]),
        _ => Rgb([250 - (y / 4) as u8, 190 - (y / 3) as u8, 120 + (y / 4) as u8]),
    };
    RgbImage::from_fn(640, 400, pixel).save(&own).unwrap();

    let mut looks: Vec<(String, Prefs)> = Vec::new();
    for theme in built_in(&Skin::default()) {
        let mut prefs = Prefs::default();
        theme.apply(&mut prefs);
        looks.push((theme.name, prefs));
    }
    for (mode, name) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
        let look = Look { mode, ..Look::default() };
        let mut prefs = Prefs::default();
        prefs.set_look(look.clone());
        for (preset, skin) in Skin::presets(&Basis::of(&look)).into_iter().filter(|(preset, _)| ["Sandbar", "Lagoon", "Glass"].contains(preset)) {
            looks.push((format!("style {preset} {name}"), Prefs { skin, ..prefs.clone() }));
        }
        prefs.skin.background = Background { kind: FillKind::Image, image: Some(own.clone()), dim: 0.15, ..Background::default() };
        looks.push((format!("picture {name}"), prefs));
    }

    let classes = [DeviceClass::HeadMountedDisplay, DeviceClass::Controller, DeviceClass::Controller, DeviceClass::TrackingReference];
    let mut model = Model::default();
    model.conn = Conn::Connected;
    model.devices = classes.into_iter().enumerate().map(|(i, class)| test_device(i as u32, class)).collect();
    model.devices[1].battery = Some(BatteryStatus { level: Some(0.8), charging: false });
    let part = vec2(620.0, 540.0);
    let words = shot(&gpu, &Prefs::default(), part, None, |ctx, _| {
        let words = ctx.layer_painter(LayerId::background());
        words.rect_filled(ctx.screen_rect(), 0.0, Color32::from_gray(232));
        for line in 0..32 {
            let at = pos2(6.0, line as f32 * 17.0);
            words.text(at, Align2::LEFT_TOP, "Words of the window behind it. ".repeat(9), FontId::proportional(13.0), Color32::from_gray(40));
        }
    });
    // The example of a menu in Personalize.
    let (_, mut prefs) = looks.last().cloned().unwrap();
    let example = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        ctx.state.personalize.search("status window's menus");
        crate::pages::personalize::show(ui, ctx);
    };
    picture(&gpu, &mut prefs, &model, Of::Window(example), &folder.join("pc-personalize-menus.png"));

    let library = library();
    for (name, prefs) in looks {
        // The window with `menu` open, over the text.
        let desktop = |menu: Option<(MenuKind, Option<&'static str>, Pos2)>| {
            let (mut window, mut menus, mut icons) = (StatusWindow::default(), Menus::default(), DeviceIcons::new(library.clone()));
            window.skip_boot();
            if let Some((kind, _, _)) = menu {
                menus.open(kind, Rect::ZERO);
            }
            // Without a menu, the pointer is on the button that minimizes it.
            let margin = if prefs.skin.shadow { SHADOW } else { 0.0 };
            let pointer = if menu.is_none() { Some(pos2(221.0, 15.0) + Vec2::splat(margin)) } else { None };
            let mut anchor = Rect::ZERO;
            let status = shot(&gpu, &prefs, vec2(400.0, 300.0), pointer, |ctx, now| {
                let mut sc = StatusCtx {
                    model: &model,
                    config: None,
                    prefs: &prefs,
                    view: RuntimeView::Running,
                    icons: &mut icons,
                    menus: &mut menus,
                    now,
                    actions: &mut Vec::new(),
                    detail: None,
                };
                window.show(ctx, &mut sc);
                anchor = window.menu_anchor(ctx, menu.map_or(MenuKind::Main, |(kind, _, _)| kind));
            });
            let mut desktop = RgbImage::new(words.width(), words.height());
            lay(&mut desktop, &words, Pos2::ZERO);
            lay(&mut desktop, &status, Pos2::ZERO);
            if let Some((kind, sub, pointer)) = menu {
                let mut menus = Menus::default();
                menus.open(kind, Rect::ZERO);
                sub.into_iter().for_each(|sub| menus.open_sub(sub));
                let env = MenuEnv { view: RuntimeView::Running, connected: true, devices: &model.devices, dashboard: true, prefs: &prefs };
                let menu = shot(&gpu, &prefs, part, Some(pointer), |ctx, now| _ = menus.show(ctx, &env, None, now));
                lay(&mut desktop, &menu, anchor.left_bottom() - Vec2::splat(SHADOW));
            }
            desktop
        };
        // The second pointer is on what OpenVRX can't do yet.
        let device = MenuKind::Device(model.devices[0].descriptor.id.0);
        let parts = [desktop(Some((MenuKind::Main, Some("Help"), Pos2::ZERO))), desktop(Some((device, None, pos2(60.0, 28.0)))), desktop(None)];
        let mut all = RgbImage::new(parts.iter().map(|part| part.width()).sum(), words.height());
        let mut x = 0;
        for part in &parts {
            image::imageops::replace(&mut all, part, x, 0);
            x += i64::from(part.width());
        }
        all.save(folder.join(format!("pc-menus-{}.png", name.to_lowercase().replace(' ', "-")))).unwrap();
    }
}
