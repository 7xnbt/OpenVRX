//! The About and General pages in every state of an update, and the status
//! window that says "Outdated".

use std::time::SystemTime;

use egui::pos2;
use openvrx_core::device::DeviceClass;
use openvrx_ipc::protocol::{ProviderSummary, RuntimeInfo};
use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::status::SessionSummary;
use openvrx_update::{Activity, Newer, Problem, Version, View};

use super::menus::shot;
use super::*;
use crate::devicon::DeviceIcons;
use crate::menu::Menus;
use crate::model::test_device;
use crate::status::{StatusCtx, StatusWindow};

/// Coastal and Night tide, as people have them.
fn looks() -> Vec<(&'static str, Prefs)> {
    let names = [("Coastal", "light"), ("Night tide", "dark")];
    let themes = built_in(&Skin::default());
    let look = |(theme, name): (&str, &'static str)| {
        let mut prefs = Prefs::default();
        themes.iter().find(|built_in| built_in.name == theme).unwrap().apply(&mut prefs);
        (name, prefs)
    };
    names.into_iter().map(look).collect()
}

#[test]
#[ignore = "only makes pictures"]
fn update_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let size = 56_901_632;
    let newer = Some(Newer { version: Version::parse("0.2.0").unwrap(), size });
    let checked = Some(SystemTime::now() - Duration::from_secs(11 * 60));
    let is = |newer, activity| View { newer, checked, activity };
    let states = [
        ("never-checked", View::default()),
        ("up-to-date", is(None, Activity::Nothing)),
        ("checking", is(None, Activity::Checking)),
        ("check-failed", is(None, Activity::CheckFailed(Problem::Unreachable))),
        ("available", is(newer, Activity::Nothing)),
        ("playing", is(newer, Activity::Nothing)),
        ("downloading", is(newer, Activity::Downloading { done: 23 << 20, total: size })),
        ("downloading-playing", is(newer, Activity::Downloading { done: 23 << 20, total: size })),
        ("waiting-playing", is(newer, Activity::Ready)),
        ("installing", is(newer, Activity::Starting)),
        ("failed", is(newer, Activity::UpdateFailed(Problem::NoRights(r"C:\Program Files\OpenVRX".into())))),
        ("failed-playing", is(newer, Activity::UpdateFailed(Problem::Unreachable))),
        ("undone", is(newer, Activity::UpdateFailed(Problem::Other("The new version didn't open. The version from before was put back.".into())))),
    ];
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    let mut playing = Model::default();
    (playing.conn, playing.config) = (Conn::Connected, Some(Default::default()));
    playing.live.sessions = vec![SessionSummary {
        session: 1,
        api: AppApi::OpenVr,
        kind: AppKind::Scene,
        name: "Sample game".into(),
        app_key: "sample.game".into(),
        pid: 1,
        state: SessionState::Focused,
        fps: 90.0,
        render_size: [0, 0],
    }];
    // Also a room setup in the headset, which an update waits for.
    playing.room_status.set_up_by = Some(openvrx_room_setup::SetupPlace::Headset);
    for (look, mut prefs) in looks() {
        for (name, view) in &states {
            let model = if name.ends_with("playing") { &playing } else { &model };
            for (page, title) in [(Page::About, "about"), (Page::General, "general-updates")] {
                picture(&gpu, &mut prefs, model, Of::Updates(page, view), &folder.join(format!("pc-{title}-{name}-{look}.png")));
            }
        }
    }
}

#[test]
#[ignore = "only makes pictures"]
fn outdated_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let simulation = ProviderSummary { simulation: true, ..ProviderSummary::default() };
    let simulated = RuntimeInfo { providers: vec![simulation], ..RuntimeInfo::default() };
    for theme in built_in(&Skin::default()) {
        // As it opens, with the pointer on the word, with the note, with a
        // title that is too long, and with large text.
        for (name, title, info, text_scale, pointer) in [
            ("plain", "", None, 1.0, None),
            ("hovered", "", None, 1.0, Some(pos2(142.0, 29.0))),
            ("simulated", "", Some(simulated.clone()), 1.0, None),
            ("long", "The computer in the living room", None, 1.0, None),
            ("large", "", Some(simulated.clone()), 1.6, None),
        ] {
            let mut prefs = Prefs::default();
            theme.apply(&mut prefs);
            prefs.text_scale = text_scale;
            prefs.status_layout.title = title.into();
            let mut model = Model::default();
            (model.conn, model.info) = (Conn::Connected, info);
            // Only a headset, or all that the simulated hardware has.
            let count = if model.simulated() { 5 } else { 1 };
            model.devices = (0..count).map(|i| test_device(i, DeviceClass::HeadMountedDisplay)).collect();
            let (mut window, mut menus) = (StatusWindow::default(), Menus::default());
            window.skip_boot();
            window.set_newer(Version::parse("0.2.0"));
            let mut icons = DeviceIcons::new(Arc::new(AssetLibrary::new(SteamVrInstall::default())));
            let shown = shot(&gpu, &prefs, Vec2::new(480.0, 260.0), pointer, |ctx, now| {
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
            });
            shown.save(folder.join(format!("pc-status-outdated-{}-{name}.png", theme.name.to_lowercase().replace(' ', "-")))).unwrap();
        }
    }
}
