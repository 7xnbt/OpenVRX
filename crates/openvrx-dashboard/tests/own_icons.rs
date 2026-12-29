//! Pictures of the user's in place of the dashboard's icons, drawn with
//! Windows' software renderer.  A file of its own, because the look belongs
//! to the whole process.
#![cfg(windows)]

use std::path::Path;
use std::time::{Duration, Instant};

use openvrx_brand::look::Appearance;
use openvrx_brand::own_icon::{IconPlace, OwnIcon};
use openvrx_dashboard::easel::{Easel, Panel};
use openvrx_dashboard::gpu::{Adapter, Canvas, Gpu};
use openvrx_dashboard::sample;

const RED: [u8; 3] = [230, 20, 20];

/// How much of a button's place on a panel is red.
fn red_part(easel: &Easel, panel: Panel, name: &str, pixels: &[u8]) -> f32 {
    let [width, _] = panel.pixels();
    let place = easel.marks(panel).places[name] * (width as f32 / panel.size().x);
    let (mut red, mut all) = (0, 0);
    for y in place.top() as usize..place.bottom() as usize {
        for x in place.left() as usize..place.right() as usize {
            let pixel = &pixels[(y * width as usize + x) * 4..][..3];
            red += usize::from(pixel[0] > 120 && pixel[1] < 90 && pixel[2] < 90);
            all += 1;
        }
    }
    red as f32 / all as f32
}

/// Draw a panel for as long as it asks for another frame soon, as the
/// dashboard does.  Returns how often it looked different.
fn settle(gpu: &Gpu, easel: &mut Easel, canvas: &Canvas, panel: Panel) -> usize {
    let state = sample::state(easel.context());
    let (start, mut changes) = (Instant::now(), 0);
    loop {
        let time = 1.0 + start.elapsed().as_secs_f64();
        let drawn = easel.draw(gpu, canvas, panel, time, Vec::new(), &state, &mut Vec::new()).unwrap();
        changes += usize::from(drawn.changed);
        if drawn.good_for > Duration::from_millis(500) || start.elapsed() > Duration::from_secs(10) {
            return changes;
        }
        std::thread::sleep(drawn.good_for);
    }
}

fn with_picture(place: IconPlace, picture: &Path) -> Appearance {
    let mut appearance = Appearance::default();
    appearance.look.icons.set(place, OwnIcon { picture: Some(picture.to_owned()), ..OwnIcon::default() });
    appearance
}

#[test]
fn a_picture_shows_up_by_itself_on_the_rail_and_the_bar() {
    let folder = std::env::temp_dir().join(format!("openvrx-dashboard-own-icons-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("red.png");
    image::RgbImage::from_pixel(64, 64, image::Rgb(RED)).save(&file).unwrap();
    let gpu = Gpu::new(Adapter::Software).unwrap();
    for (panel, place, name) in [(Panel::Rail, IconPlace::DashRoom, "room"), (Panel::Bar, IconPlace::DashRecenter, "recenter")] {
        let [width, height] = panel.pixels();
        let canvas = Canvas::new(&gpu, width, height).unwrap();
        let mut easel = Easel::new(&gpu, &Appearance::default()).unwrap();
        settle(&gpu, &mut easel, &canvas, panel);
        assert_eq!(red_part(&easel, panel, name, &canvas.read(&gpu).unwrap()), 0.0, "{panel:?}");

        easel.restyle(&with_picture(place, &file));
        assert!(settle(&gpu, &mut easel, &canvas, panel) > 0, "{panel:?}");
        assert!(red_part(&easel, panel, name, &canvas.read(&gpu).unwrap()) > 0.1, "{panel:?}: the picture isn't there");

        // After another graphics device nothing of the old context is left.
        let mut easel = Easel::new(&gpu, &with_picture(place, &file)).unwrap();
        settle(&gpu, &mut easel, &canvas, panel);
        assert!(red_part(&easel, panel, name, &canvas.read(&gpu).unwrap()) > 0.1, "{panel:?}: the picture is read again");

        // One that is gone leaves OpenVRX's icon.
        easel.restyle(&with_picture(place, &folder.join("gone.png")));
        let state = sample::state(easel.context());
        for pass in 0..10 {
            easel.draw(&gpu, &canvas, panel, 100.0 + f64::from(pass), Vec::new(), &state, &mut Vec::new()).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(red_part(&easel, panel, name, &canvas.read(&gpu).unwrap()), 0.0, "{panel:?}");
    }
    // Files left in the temporary folder do no harm.
    let _ = std::fs::remove_dir_all(&folder);
}
