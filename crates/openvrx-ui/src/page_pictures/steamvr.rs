//! Taking over what is in SteamVR, with made-up files of it.

use egui::Ui;
use openvrx_core::device::DeviceClass;
use openvrx_core::pose::Pose;
use openvrx_room_setup::RoomSetup;

use super::*;
use crate::pages::steamvr;

fn made_up() -> PathBuf {
    std::env::temp_dir().join(format!("openvrx-steamvr-pictures-{}", std::process::id()))
}

/// The page or the window, with the made-up files instead of this PC's.
fn framed(ui: &mut Ui, ctx: &mut PageCtx<'_>, title: &str, picked: Option<u64>, show: impl Fn(&mut Ui, &mut PageCtx<'_>, f32)) {
    if !ctx.state.steamvr.is_in(&made_up()) {
        ctx.state.steamvr = steamvr::State::in_folder(&made_up());
        if let Some(picked) = picked {
            ctx.state.steamvr.boundary.pick(picked);
        }
    }
    egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 24, top: 18, bottom: 12 }).show(ui, |ui| {
        ui.label(egui::RichText::new(title).text_style(theme::text::title()).color(theme::palette().text_strong));
        ui.add_space(10.0);
        let height = ui.available_height();
        show(ui, ctx, height);
    });
}

#[test]
#[ignore = "only makes pictures"]
fn steamvr_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    steamvr::tests::made_up(&made_up());
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut model = Model::default();
    (model.conn, model.config, model.room) = (Conn::Connected, Some(Default::default()), Some(RoomSetup::default()));
    model.room_status.space = Some("lighthouse:1a".into());
    let mut headset = crate::model::test_device(0, DeviceClass::HeadMountedDisplay);
    headset.descriptor.tracking_system = "lighthouse".into();
    headset.pose = Pose { position: glam::Vec3::new(0.2, 0.5, -0.1), ..Pose::identity_valid() };
    model.devices = vec![headset];
    let mut prefs = Prefs::default();
    type Show = fn(&mut Ui, &mut PageCtx<'_>);
    let mut save = |model: &Model, show: Of<'_>, name: &str| picture(&gpu, &mut prefs, model, show, &folder.join(format!("pc-steamvr-{name}.png")));

    let page: Show = |ui, ctx| framed(ui, ctx, "SteamVR", None, |ui, ctx, _| steamvr::show(ui, ctx));
    let other: Show = |ui, ctx| framed(ui, ctx, "SteamVR", Some(2), |ui, ctx, _| steamvr::show(ui, ctx));
    save(&model, Of::Tall(page), "first");
    let room = RoomSetup { floor_height: Some(0.02), play_area_size: glam::Vec2::new(2.0, 1.5), ..RoomSetup::default() };
    let mut config = openvrx_config::RuntimeConfig::default();
    let profile = config.applications.entry("steam.app.1".into()).or_default();
    profile.bindings.insert("knuckles".into(), made_up().join("mine.json"));
    (model.room, model.config) = (Some(room), Some(config));
    save(&model, Of::Tall(page), "replaces");
    save(&model, Of::Tall(other), "other-space");

    // The room page and its window.
    save(&model, Of::Page(Page::Room, 0.0), "room-page");
    let window: Show = |ui, ctx| framed(ui, ctx, "Room setup", None, crate::pages::room::show);
    let importing: Show = |ui, ctx| {
        ctx.state.room.importing = true;
        framed(ui, ctx, "Room setup", None, crate::pages::room::show);
    };
    save(&model, Of::Window(importing), "room-importing");
    model.room = Some(RoomSetup::default());
    save(&model, Of::Window(window), "room-window");
    (model.conn, model.room, model.config) = (Conn::Down("it isn't there".into()), None, None);
    save(&model, Of::Tall(page), "no-runtime");
    std::fs::remove_dir_all(made_up()).unwrap();
}
