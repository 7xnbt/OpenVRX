//! The boundary as the settings ask for it, seen from where people stand:
//! close to a wall, along it, into a corner.
//!
//! With `OPENVRX_PICTURES` set to a folder, larger pictures of every look
//! are saved there, to be looked at.

use std::sync::Arc;

use glam::{Quat, Vec2, Vec3};
use openvrx_config::boundary::pattern::Visitor;
use openvrx_config::boundary::view::Scene;
use openvrx_config::boundary::BoundaryPreset;
use openvrx_config::{BoundaryConfig, BoundaryStyle, HexColor, RuntimeConfig};
use openvrx_core::display::{DisplayGeometry, Fov, PixelRect};
use openvrx_ipc::shared::{Placement, RoomOrigins};

use super::bench::{display, light, Bench, Pixels};
use super::scenes::walls;
use super::walls::save;
use crate::renderer::paint::boundary::BoundaryMesh;
use crate::renderer::picture::{BoundaryLook, Drawn, Shape, Walls};
use crate::renderer::plan::{boundary_look, Boundary, Near};
use crate::renderer::settings::Settings;

/// A display with images of another size and view.
pub(super) fn screen(width: u32, height: u32, fov: Fov) -> DisplayGeometry {
    let mut screen = display();
    screen.window = PixelRect { x: 0, y: 0, width: width * 2, height };
    screen.recommended_size = [width, height];
    for (i, eye) in screen.eyes.iter_mut().enumerate() {
        eye.viewport = PixelRect { x: width as i32 * i as i32, y: 0, width, height };
        eye.fov = fov;
    }
    screen
}

/// A room of four by four metres, or another one.
const ROOM: [[f32; 2]; 4] = [[-2.0, -2.0], [2.0, -2.0], [2.0, 2.0], [-2.0, 2.0]];

struct Studio {
    bench: Bench,
    boundary: Boundary,
}

impl Studio {
    fn new(screen: DisplayGeometry, corners: &[[f32; 2]]) -> Self {
        let bench = Bench::with(screen);
        let mesh = Arc::new(BoundaryMesh::new(&bench.gpu, corners).expect("a mesh"));
        Self { bench, boundary: Boundary { floor: 0.0, corners: corners.to_vec(), mesh: Some(mesh), drawing: None } }
    }

    /// The boundary of these settings for somebody here, all of it there.
    fn look(&self, config: &BoundaryConfig, head: Placement, hands: &[Vec3], dashboard: bool) -> BoundaryLook {
        let settings = Settings::from(&RuntimeConfig { boundary: config.clone(), ..Default::default() });
        let controllers = hands.iter().map(|at| Placement::new(*at, Quat::IDENTITY)).collect();
        boundary_look(&settings.walls, &self.boundary, &RoomOrigins::default(), &Near { head, controllers, dashboard })
    }

    fn draw(&mut self, look: BoundaryLook, eye: Placement) -> Pixels {
        self.bench.look(eye);
        self.bench.picture.boundary = self.boundary.mesh.clone().map(|mesh| (mesh, look));
        let [eye, _] = self.bench.draw();
        eye
    }
}

fn head(at: [f32; 3], yaw: f32, pitch: f32) -> Placement {
    Placement::new(Vec3::from_array(at), Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch))
}

/// The settings pages draw their previews with the processor.  They have to
/// show what the headset shows.
#[test]
fn the_settings_pages_show_what_the_headset_shows() {
    let fov = Fov { left: -1.2, right: 1.2, up: 0.75, down: -0.75 };
    let mut studio = Studio::new(screen(320, 200, fov), &ROOM);
    let (yaw, pitch, eye) = (0.45, -0.25, Vec3::new(-0.4, 1.6, -0.3));
    let place = Placement::new(eye, Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch));
    let hand = Vec3::new(-0.9, 1.1, -1.97);
    let stock = BoundaryConfig { warning_distance: 0.3, outside_fill: 0.3, fade_distance: 2.5, ..Default::default() };
    let mut configs: Vec<(String, BoundaryConfig)> =
        BoundaryStyle::ALL.map(|style| (style.label().to_owned(), BoundaryConfig { style, ..stock.clone() })).to_vec();
    configs.extend(BoundaryPreset::ALL.map(|preset| (preset.label().to_owned(), preset.applied_to(&stock))));
    let own = BoundaryConfig {
        style: BoundaryStyle::Posts,
        post_color: Some(HexColor([255, 80, 0])),
        floor_color: Some(HexColor([0, 255, 80])),
        floor_opacity: Some(0.4),
        floor_line: openvrx_config::boundary::FloorLine::Dashed,
        floor_outline: true,
        top_fade: 0.5,
        softness: 0.2,
        ..stock.clone()
    };
    configs.push(("own colours".into(), own.clone()));
    configs.push((
        "dots on the floor".into(),
        BoundaryConfig { floor_line: openvrx_config::boundary::FloorLine::Dotted, floor_line_width: 0.06, ..own },
    ));
    // Lines, dots and gaps as large as they can be, also in the smallest
    // cells, and thinner than a pixel.
    for style in BoundaryStyle::ALL.into_iter().filter(|style| style.has_pattern()) {
        for (size, cell, line_width) in [("large", 0.2, 0.1), ("thin", 0.6, 0.002), ("dense", 0.1, 0.1)] {
            let config = BoundaryConfig { style, grid_size: cell, post_spacing: cell, line_width, ..stock.clone() };
            configs.push((format!("{} {size}", style.label()), config));
        }
    }
    for (name, config) in configs {
        let look = studio.look(&config, place, &[hand], false);
        let visitors = look.devices.iter().zip(&look.touches).take(look.devices_used());
        let visitors = visitors.map(|(d, t)| Visitor { at: Vec3::new(d[0], t[0], d[1]), strength: d[2], reach: d[3], own: t[3], heat: t[1], heat_reach: t[2] });
        let scene = Scene {
            eye,
            yaw,
            pitch,
            view: [fov.left, fov.right, fov.up, fov.down],
            floor: 0.0,
            corners: ROOM.map(Vec2::from_array).to_vec(),
            visitors: visitors.collect(),
            warned: 0.0,
            behind: [Vec3::ZERO; 2],
        };
        let page = scene.draw(&config, [320, 200]);
        let headset = studio.draw(look, place);
        let off = |x: u32, y: u32| {
            let (a, b) = (headset.at(x, y), page[(y * 320 + x) as usize]);
            a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0)
        };
        let all = || (0..200).flat_map(|y| (0..320).map(move |x| (x, y)));
        // Where lines end a pixel may differ, as the graphics card takes the
        // size of a pixel from pairs of them.
        let differ = all().filter(|(x, y)| off(*x, *y) > 24).count();
        let mean = all().map(|(x, y)| f32::from(off(x, y))).sum::<f32>() / 64_000.0;
        save(&format!("page-{name}"), &headset);
        assert!(headset.lit() > 10_000, "{name}: there is something to compare");
        assert!(differ < 640 && mean < 2.0, "{name}: {differ} pixels differ, {mean} on average");
    }
}

/// Pictures to look at, only made when somebody wants to.
#[test]
fn pictures_of_every_look() {
    if std::env::var_os("OPENVRX_PICTURES").is_none() {
        return;
    }
    let wide = Fov { left: -1.1, right: 1.1, up: 0.85, down: -0.85 };
    let mut studio = Studio::new(screen(1100, 850, wide), &ROOM);
    // A dim place with a floor, so that it isn't all on black.
    let horizon = |_: u32, y: u32| if y < 330 { [46, 50, 56, 255] } else { [62, 60, 58, 255] };
    let behind = studio.bench.encoded([64, 850], horizon);
    let stock = BoundaryConfig::default();
    let styles = BoundaryStyle::ALL.map(|style| (format!("style-{}", style.label()), BoundaryConfig { style, ..stock.clone() }));
    let looks = BoundaryPreset::ALL.map(|preset| (format!("look-{}", preset.label()), preset.applied_to(&stock)));
    for (name, config) in styles.into_iter().chain(looks) {
        let name = name.replace(' ', "-").to_lowercase();
        for (shot, place, hands) in [
            // An arm's length from the wall, one hand on it.
            ("close", head([0.2, 1.65, -1.35], 0.0, -0.25), vec![Vec3::new(-0.25, 1.2, -1.95)]),
            // Along a wall that is nearly touched with the shoulder.
            ("along", head([-1.7, 1.65, 1.5], 0.12, -0.18), vec![]),
        ] {
            studio.bench.picture.world = vec![Drawn { shape: Shape::View { fov: wide, drawn_for: place }, ..Bench::view(behind.clone(), place) }];
            let mut look = studio.look(&config, place, &hands, false);
            if shot == "along" {
                look.everywhere = 1.0;
            }
            save(&format!("{name}-{shot}"), &studio.draw(look, place));
        }
    }
}

#[test]
fn a_touch_turns_the_wall_red_only_around_the_hand() {
    let mut studio = Studio::new(display(), &ROOM);
    let place = head([0.0, 1.2, 0.0], 0.0, 0.0);
    let config = BoundaryConfig { style: BoundaryStyle::Wall, fade_distance: 3.0, reach: 5.0, top_line: false, top_fade: 0.0, ..Default::default() };
    let mut draw = |x: f32, distance: f32| {
        let look = studio.look(&config, place, &[Vec3::new(x, 1.2, distance - 2.0)], false);
        studio.draw(look, place)
    };
    // The wall is two metres ahead: 50 pixels are a metre.
    let red = |eye: &Pixels, x: u32| light(eye.at(x, 100)[0]) / light(eye.at(x, 100)[2]).max(1e-3);
    let touched = draw(0.0, 0.0);
    assert!(red(&touched, 100) > 2.0 && red(&touched, 150) < 0.7, "{} {}", red(&touched, 100), red(&touched, 150));
    assert!(light(touched.at(100, 100)[0]) > light(touched.at(150, 100)[0]) * 1.8, "and brighter");
    let away = draw(0.0, 0.4);
    assert!(red(&away, 100) < 0.7);
}

const STYLES: [Walls; 9] =
    [Walls::Grid, Walls::Squares, Walls::Hexagons, Walls::Dots, Walls::Lines, Walls::Diagonal, Walls::Posts, Walls::Plain, Walls::None];

/// All of the wall ahead in one of the styles, plainly.
fn whole(style: Walls) -> BoundaryLook {
    let mut look = walls(style, 0.0);
    (look.everywhere, look.sizes) = (1.0, [0.4, 0.5, 0.03, 0.03]);
    look
}

/// Light of a part of a picture.
fn amount(eye: &Pixels, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> f32 {
    ys.flat_map(|y| xs.clone().map(move |x| (x, y))).map(|(x, y)| light(eye.at(x, y)[1])).sum()
}

fn plain_studio() -> Studio {
    Studio::new(display(), &ROOM)
}

#[test]
fn no_style_looks_like_another() {
    let mut studio = plain_studio();
    let eyes = STYLES.map(|style| studio.draw(whole(style), Placement::default()));
    for (i, a) in eyes.iter().enumerate() {
        for (j, b) in eyes.iter().enumerate().skip(i + 1) {
            let apart = (80..180).flat_map(|y| (0..200).map(move |x| (x, y))).filter(|(x, y)| a.at(*x, *y)[1].abs_diff(b.at(*x, *y)[1]) > 40).count();
            assert!(apart > 600, "{:?} and {:?}: {apart} pixels", STYLES[i], STYLES[j]);
        }
    }
}

#[test]
fn the_walls_fade_towards_the_top_and_can_have_a_line_there() {
    let mut studio = plain_studio();
    // Rows of the wall ahead: its top is row 80, the floor row 180.
    let mut rows = |fade: f32, line: bool| {
        let mut look = whole(Walls::Plain);
        (look.top_fade, look.top_line) = (fade, line);
        let eye = studio.draw(look, Placement::default());
        [78, 81, 95, 125, 160].map(|y| light(eye.at(100, y)[1]))
    };
    let sharp = rows(0.0, false);
    assert!(sharp[0] == 0.0 && sharp[1..].windows(2).all(|w| (w[0] - w[1]).abs() < 0.01), "{sharp:?}");
    let soft = rows(0.6, false);
    assert!(soft[1] < 0.01 && soft[2] < soft[3] * 0.5 && soft[3] < soft[4], "{soft:?}");
    assert!((soft[4] - sharp[4]).abs() < 0.01, "as strong as ever below");
    assert!(rows(0.6, true)[1] > soft[4], "the line stays");
}

#[test]
fn it_ends_softly_along_the_wall() {
    let mut studio = plain_studio();
    let mut steepest = |softness: f32| {
        let mut look = walls(Walls::Plain, 1.0);
        look.softness = softness;
        let eye = studio.draw(look, Placement::default());
        let row: Vec<f32> = (100..200).map(|x| light(eye.at(x, 130)[1])).collect();
        assert!(row[0] > 0.1 && row[90] == 0.0, "{row:?}");
        row.windows(2).map(|w| w[0] - w[1]).fold(0.0, f32::max) / row[0]
    };
    let (hard, soft) = (steepest(0.0), steepest(1.0));
    assert!(hard > 0.4 && soft < 0.05, "{hard} {soft}");
}

#[test]
fn thin_lines_are_as_bright_from_wherever_they_are_seen() {
    let mut studio = plain_studio();
    // Lines of a third of a pixel, with the head moved by parts of a pixel.
    for style in [Walls::Grid, Walls::Lines, Walls::Hexagons, Walls::Dots, Walls::Diagonal] {
        let mut look = whole(style);
        look.sizes = [0.25, 0.5, 0.007, 0.03];
        let seen: Vec<f32> = (0..6)
            .map(|i| {
                let at = head([i as f32 * 0.0037, i as f32 * 0.0029, 0.0], 0.0, 0.0);
                amount(&studio.draw(look, at), 40..160, 90..170)
            })
            .collect();
        let (least, most) = seen.iter().fold((f32::MAX, 0.0f32), |(l, m), v| (l.min(*v), m.max(*v)));
        assert!(least > 0.0 && most / least < 1.12, "{style:?}: {seen:?}");
    }
}

#[test]
fn the_floor_is_lit_inside_the_line_and_filled_outside() {
    let mut studio = plain_studio();
    // Straight down onto the edge that is ahead: 1.6 cm a pixel, the room is
    // in the lower half.
    let place = head([0.0, 0.0, -2.0], 0.0, -std::f32::consts::FRAC_PI_2);
    let mut draw = |glow: f32, fill: f32| {
        let mut look = whole(Walls::None);
        (look.floor_glow, look.outside_fill) = (glow, fill);
        let eye = studio.draw(look, place);
        [20, 80, 108, 115, 150].map(|y| light(eye.at(100, y)[1]))
    };
    assert_eq!(draw(0.0, 0.0), [0.0; 5]);
    let lit = draw(1.0, 0.0);
    assert!(lit[..2] == [0.0; 2] && lit[2] > lit[3] && lit[3] > 0.0 && lit[4] == 0.0, "{lit:?}");
    let filled = draw(0.0, 1.0);
    assert!(filled[2..] == [0.0; 3] && filled[1] > filled[0] && filled[0] > 0.0, "{filled:?}");
}

#[test]
fn the_floor_outside_is_not_filled_into_a_corner_of_the_room() {
    // Corners that aren't on the raster the floor is made of.
    let corners = [[-1.25, -1.625], [1.25, -1.625], [1.25, 1.625], [-1.25, 1.625]];
    let mut studio = Studio::new(display(), &corners);
    let mut look = whole(Walls::None);
    (look.floor, look.floor_line[3], look.outside_fill) = (0.0, 1.0, 1.0);
    look.sizes[3] = 0.001;
    // Straight down onto each corner from 30 cm: 3 mm a pixel.
    for [x, z] in corners {
        let eye = studio.draw(look, head([x, 0.3, z], 0.0, -std::f32::consts::FRAC_PI_2));
        // Three pixels and more from the edge.
        let into = |a: i32| if x < 0.0 { 100 + a } else { 99 - a } as u32;
        let down = |a: i32| if z < 0.0 { 100 + a } else { 99 - a } as u32;
        let room = (3..60).flat_map(|a| (3..60).map(move |b| (a, b)));
        let filled = room.filter(|(a, b)| eye.at(into(*a), down(*b))[1] > 8).count();
        assert_eq!(filled, 0, "at {x} {z}");
        for (a, b) in [(-4, -4), (-4, 30), (30, -4), (-4, 4), (4, -4)] {
            assert!(eye.at(into(a), down(b))[1] > 100, "at {x} {z}, {a} {b}: {:?}", eye.at(into(a), down(b)));
        }
    }
}

#[test]
fn a_line_that_always_shows_warns_before_the_walls_appear() {
    let mut studio = plain_studio();
    let config = BoundaryConfig { floor_outline: true, warning_distance: 0.7, controller_fade_distance: Some(0.1), ..Default::default() };
    let place = head([0.0, 1.6, 0.0], 0.0, -(1.6f32 / 2.0).atan());
    let mut line = |distance: f32| {
        let look = studio.look(&config, place, &[Vec3::new(0.0, 1.0, distance - 2.0)], false);
        let eye = studio.draw(look, place);
        (90..110).map(|y| eye.at(100, y)).max_by_key(|c| c[0]).expect("the line")
    };
    let (near, far) = (line(0.2), line(1.5));
    assert!(near[0] > near[2].saturating_add(40) && far[2] >= far[0], "{near:?} {far:?}");
}

#[test]
fn the_wall_ahead_is_as_strong_however_soft_its_ends_are() {
    let mut studio = plain_studio();
    // Fully there at two metres, for somebody who is as far away.
    let place = head([0.0, 1.2, 0.0], 0.0, 0.0);
    let mut ahead = |softness: f32| {
        let config =
            BoundaryConfig { style: BoundaryStyle::Wall, fade_distance: 2.6, full_distance: 2.05, softness, warning_distance: 0.0, ..Default::default() };
        let look = studio.look(&config, place, &[], false);
        light(studio.draw(look, place).at(100, 110)[1])
    };
    let hard = ahead(0.0);
    assert!(hard > 0.05);
    for softness in [0.65, 0.8, 1.0] {
        assert!((ahead(softness) / hard - 1.0).abs() < 0.03, "{softness}: {} of {hard}", ahead(softness));
    }
}

#[test]
fn corners_of_the_floor_line_are_whole_and_no_brighter() {
    let mut studio = plain_studio();
    let mut look = whole(Walls::None);
    (look.outline, look.sizes[3]) = (true, 0.16);
    // Straight down onto a corner: the line is ten pixels wide.
    let eye = studio.draw(look, head([-2.0, 0.0, -2.0], 0.0, -std::f32::consts::FRAC_PI_2));
    let along = eye.at(150, 100)[1];
    for (x, y) in [(97, 97), (103, 97), (97, 103), (100, 100), (103, 103), (103, 100), (100, 103)] {
        assert!(eye.at(x, y)[1].abs_diff(along) <= 1, "{x} {y}: {:?} and {along}", eye.at(x, y));
    }
    assert!(eye.at(90, 90)[1] == 0 && eye.at(110, 110)[1] == 0 && eye.at(80, 100)[1] == 0);
}

#[test]
fn the_pattern_moves_and_is_the_same_again_after_a_cell() {
    let mut studio = plain_studio();
    for style in [Walls::Grid, Walls::Squares, Walls::Hexagons, Walls::Dots, Walls::Lines, Walls::Diagonal] {
        let mut moved = |cells: f32| studio.draw(BoundaryLook { moved: cells, ..whole(style) }, Placement::default());
        let (still, half, one) = (moved(0.0), moved(0.3), moved(1.0));
        let apart = |other: &Pixels| {
            (80..180).flat_map(|y| (0..200).map(move |x| (x, y))).filter(|(x, y)| still.at(*x, *y)[1].abs_diff(other.at(*x, *y)[1]) > 20).count()
        };
        assert!(apart(&half) > 300, "{style:?}: {}", apart(&half));
        assert!(apart(&one) < 20, "{style:?}: {}", apart(&one));
    }
}
