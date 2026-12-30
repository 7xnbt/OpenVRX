//! The app's pictures of the README, light and dark, with games that are made
//! up.  `OVX_README_ART` names the folder with their covers, the same as for
//! the example `pictures` of openvrx-dashboard:
//!
//! ```text
//! OVX_README_ART=<covers> OVX_PAGE_PICTURES=<folder> OPENVRX_HOME=<empty folder> cargo test -p openvrx-ui --lib readme_light -- --ignored
//! ```
//!
//! Without a home of its own the pictures would show the themes of whoever
//! makes them.  Light and dark are two tests, because the palette is the whole
//! program's: run them one after the other, or in two programs.

use std::path::{Path, PathBuf};

use openvrx_config::MotionSmoothing;
use openvrx_core::device::{DeviceClass, DeviceSnapshot, DisplayMode};
use openvrx_dashboard::gpu::{Adapter, Gpu};
use openvrx_ipc::status::CompositorStatus;

use super::{entry, picture, Of};
use crate::backend::Conn;
use crate::model::{test_device, Model};
use crate::page::Page;
use crate::prefs::Prefs;
use crate::skin::Skin;
use crate::themes::built_in;

const GAMES: [(&str, &str); 8] = [
    ("lantern", "Lantern Keepers"),
    ("skyreach", "Skyreach"),
    ("deep", "Deep Current"),
    ("market", "Night Market"),
    ("roofs", "Rooftops"),
    ("painter", "Cloud Painter"),
    ("clay", "Clay"),
    ("workshop", "Workshop 7"),
];

/// A headset with several refresh rates.
fn headset() -> DeviceSnapshot {
    let mut headset = test_device(0, DeviceClass::HeadMountedDisplay);
    headset.descriptor.model = "Headset".into();
    headset.display_modes = [80, 90, 120, 144].map(|hz| DisplayMode::new(1440, 1600, hz)).into();
    headset
}

fn model(covers: &Path) -> Model {
    let games = GAMES.iter().enumerate().map(|(i, (file, name))| {
        let cover = |shape: &str| Some(covers.join(format!("{file}-{shape}.png")).to_string_lossy().into_owned());
        let mut game = entry(i as u32 + 1, name, None);
        (game.image, game.poster, game.hero) = (cover("wide"), cover("tall"), cover("hero"));
        game
    });
    let mut config = openvrx_config::RuntimeConfig::default();
    config.applications.entry("steam.app.1".into()).or_default().set_smoothing(Some(MotionSmoothing::WhenLate));
    let mut model = Model::default();
    model.live.applications = Some(Ok(games.collect()));
    model.live.compositor = Some(CompositorStatus { presenting: true, output: "Headset".into(), refresh_hz: 120.0, ..Default::default() });
    (model.conn, model.config, model.devices) = (Conn::Connected, Some(config), vec![headset()]);
    model
}

fn pictures(theme: &str, name: &str) {
    let folder = |variable| PathBuf::from(std::env::var_os(variable).unwrap_or_else(|| panic!("{variable} names a folder")));
    let (folder, covers) = (folder("OVX_PAGE_PICTURES"), folder("OVX_README_ART"));
    let mut prefs = Prefs::default();
    built_in(&Skin::default()).iter().find(|t| t.name == theme).unwrap().apply(&mut prefs);
    let shots = [
        ("library", Of::Page(Page::Apps, 238.0)),
        ("game", Of::App("steam.app.1")),
        ("dashboard", Of::Page(Page::Dashboard, 0.0)),
        ("themes", Of::Page(Page::Personalize, 0.0)),
        ("video", Of::Page(Page::Video, 0.0)),
        ("tracker", Of::Tracker("working")),
    ];
    std::thread::scope(|scope| {
        for (shot, of) in shots {
            let (mut prefs, model) = (prefs.clone(), model(&covers));
            let file = folder.join(format!("{name}-{shot}.png"));
            // The headset's tracker is an advanced setting.
            prefs.advanced = matches!(of, Of::Tracker(_));
            scope.spawn(move || picture(&Gpu::new(Adapter::Software).unwrap(), &mut prefs, &model, of, &file));
        }
    });
}

#[test]
#[ignore = "only makes pictures"]
fn readme_light() {
    pictures("Coastal", "light");
}

#[test]
#[ignore = "only makes pictures"]
fn readme_dark() {
    pictures("Night tide", "dark");
}
