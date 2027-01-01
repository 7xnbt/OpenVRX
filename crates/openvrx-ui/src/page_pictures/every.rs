//! Every page as a whole, in a window as high as it takes.
//!
//! `OVX_PAGE_LOOK` chooses how: `light`, `dark`, `black` (the theme "High
//! contrast"), `wide`, `narrow` (as narrow as the window can be), `large` (with
//! larger text), `advanced` or `open`, which opens everything that is folded.
//! `OVX_PAGE_ONLY` names the pages to draw, by their keys.

use openvrx_brand::color::Mode;
use openvrx_core::device::{BatteryStatus, DeviceClass, DisplayMode, Handedness};
use openvrx_ipc::status::CompositorStatus;

use super::*;
use crate::pages::personalize::Section;

/// A runtime with a headset, controllers, a tracker, a base station and games.
fn model() -> Model {
    let device = |id, class, name: &str, hand, battery: Option<f32>| {
        let mut device = crate::model::test_device(id, class);
        (device.descriptor.model, device.descriptor.handedness) = (name.into(), hand);
        device.battery = battery.map(|level| BatteryStatus { level: Some(level), charging: false });
        device
    };
    let mut headset = device(0, DeviceClass::HeadMountedDisplay, "Headset", None, None);
    headset.display_modes = [80, 90, 120, 144].map(|hz| DisplayMode::new(1440, 1600, hz)).into();
    let mut model = Model::default();
    (model.conn, model.config, model.room) = (Conn::Connected, Some(Default::default()), Some(general::room()));
    model.info = Some(Default::default());
    model.devices = vec![
        headset,
        device(1, DeviceClass::Controller, "Controller", Some(Handedness::Left), Some(0.8)),
        device(2, DeviceClass::Controller, "Controller", Some(Handedness::Right), Some(0.09)),
        device(3, DeviceClass::GenericTracker, "Tracker", None, Some(0.6)),
        device(4, DeviceClass::TrackingReference, "Base station", None, None),
    ];
    model.live.compositor = Some(CompositorStatus { presenting: true, refresh_hz: 120.0, render_size: [2016, 2240], ..CompositorStatus::default() });
    model.live.applications = Some(Ok(vec![entry(1, "Sample game", None), entry(2, "Clay", None), entry(3, "Workshop 7", None)]));
    model
}

#[test]
#[ignore = "only makes pictures"]
fn every_page_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let look = std::env::var("OVX_PAGE_LOOK").unwrap_or_else(|_| "light".to_owned());
    let only = std::env::var("OVX_PAGE_ONLY").unwrap_or_default();
    let wanted = |key: &str| only.is_empty() || only.split(',').any(|wanted| wanted == key);
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let model = model();
    let prefs = || {
        let mut prefs = Prefs::default();
        prefs.choose_mode(if look == "dark" { Mode::Dark } else { Mode::Light });
        prefs.advanced = matches!(look.as_str(), "advanced" | "open");
        if look == "black" {
            let themes = built_in(&Skin::default());
            themes.iter().find(|theme| theme.name == "High contrast").expect("it is built in").apply(&mut prefs);
        }
        if look == "large" {
            prefs.text_scale = 1.3;
        }
        prefs
    };
    let size = match look.as_str() {
        "wide" => Vec2::new(1300.0, 1700.0),
        "narrow" => Vec2::new(700.0, 2600.0),
        _ => Vec2::new(SIZE.x, 2600.0),
    };
    let save = |page: Page, section: Option<Section>, name: &str| {
        if wanted(name) {
            picture(&gpu, &mut prefs(), &model, Of::Whole(page, section, size, look == "open"), &folder.join(format!("{name}-{look}.png")));
        }
    };
    for page in Page::ALL.into_iter().filter(|page| *page != Page::Personalize) {
        save(page, None, page.key());
    }
    for section in Section::ALL {
        save(Page::Personalize, Some(section), &format!("personalize-{}", section.label().to_lowercase().replace(' ', "-")));
    }
}
