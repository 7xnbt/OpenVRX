//! Every look of the boundary, drawn and read back.
//!
//! With `OPENVRX_PICTURES` set to a folder, the left eye of every picture is
//! saved there as a PNG, to be looked at.

use std::sync::Arc;

use super::bench::{facing, light, Bench, Pixels};
use super::scenes::{room, walls};
use crate::renderer::paint::boundary::BoundaryMesh;
use crate::renderer::picture::{BoundaryLook, FloorLineKind, Markers, Walls};

pub(super) fn save(name: &str, eye: &Pixels) {
    let Some(folder) = std::env::var_os("OPENVRX_PICTURES") else { return };
    let [width, height] = eye.size;
    let picture = image::RgbImage::from_fn(width, height, |x, y| image::Rgb(eye.at(x, y)));
    let path = std::path::Path::new(&folder).join(format!("boundary-{name}.png"));
    if let Err(error) = picture.save(&path) {
        eprintln!("{} can't be saved: {error}", path.display());
    }
}

/// Draw one look of the room of `scenes` from a head turned by yaw and
/// pitch, and save it.
fn draw(bench: &mut Bench, mesh: &Arc<BoundaryMesh>, name: &str, look: BoundaryLook, yaw: f32, pitch: f32) -> Pixels {
    bench.look(facing(yaw, pitch));
    bench.picture.boundary = Some((Arc::clone(mesh), look));
    let [eye, _] = bench.draw();
    save(name, &eye);
    eye
}

/// Light of green along a row, as true where it can be seen.
fn lit_row(eye: &Pixels, y: u32, from: u32, to: u32) -> Vec<bool> {
    (from..to).map(|x| eye.at(x, y)[1] > 12).collect()
}

/// How often a row changes between lit and dark.
fn changes(row: &[bool]) -> usize {
    row.windows(2).filter(|w| w[0] != w[1]).count()
}

/// The wall ahead, with somebody right at it.
fn ahead(style: Walls) -> BoundaryLook {
    let mut look = walls(style, 1.0);
    look.devices[0][3] = 4.0;
    (look.fill, look.top_line, look.softness) = (0.1, true, 0.3);
    look
}

#[test]
fn every_style_looks_like_itself() {
    let mut bench = Bench::new();
    let mesh = Arc::new(BoundaryMesh::new(&bench.gpu, &room()).expect("a mesh"));
    // Rows of the wall ahead, which is two metres away: from 1.6 m below
    // the eyes (row 180) to 0.4 m above them (row 80).
    let grid = draw(&mut bench, &mesh, "grid", ahead(Walls::Grid), 0.0, 0.0);
    let squares = draw(&mut bench, &mesh, "squares", BoundaryLook { fill: 0.0, ..ahead(Walls::Squares) }, 0.0, 0.0);
    let plain = draw(&mut bench, &mesh, "plain", ahead(Walls::Plain), 0.0, 0.0);
    let posts = draw(&mut bench, &mesh, "posts", BoundaryLook { fill: 0.0, ..ahead(Walls::Posts) }, 0.0, 0.0);
    let none = draw(&mut bench, &mesh, "floor-only", ahead(Walls::None), 0.0, 0.0);

    // The grid's surface is everywhere, its lines brighter than it.
    let row: Vec<f32> = (40..160).map(|x| light(grid.at(x, 131)[1])).collect();
    let (least, most) = row.iter().fold((f32::MAX, 0.0f32), |(l, m), v| (l.min(*v), m.max(*v)));
    assert!(least > 0.02 && most > least * 2.0, "{least} {most}");
    // Squares have gaps, a plain wall has none.
    assert!(changes(&lit_row(&squares, 135, 40, 160)) >= 6, "{:?}", lit_row(&squares, 135, 40, 160));
    assert!(lit_row(&plain, 135, 40, 160).iter().all(|lit| *lit));
    let shades: Vec<u8> = (40..160).map(|x| plain.at(x, 135)[1]).collect();
    assert!(shades.iter().max().unwrap() - shades.iter().min().unwrap() <= 2, "{shades:?}");
    // Posts leave gaps too, but fewer of them than the squares.
    let between = changes(&lit_row(&posts, 135, 40, 160));
    assert!((4..20).contains(&between), "{between}");
    // Without walls only the line on the floor is there.
    assert!((60..170).all(|y| none.at(100, y)[1] == 0));
    assert!(none.at(100, 180)[1] > 40);
}

#[test]
fn the_grid_follows_its_size_and_line_width() {
    let mut bench = Bench::new();
    let mesh = Arc::new(BoundaryMesh::new(&bench.gpu, &room()).expect("a mesh"));
    let count = |eye: &Pixels| {
        let row: Vec<f32> = (40..160).map(|x| light(eye.at(x, 135)[1])).collect();
        let surface = row.iter().copied().fold(f32::MAX, f32::min);
        changes(&row.iter().map(|v| *v > surface * 2.0).collect::<Vec<_>>())
    };
    let grid = |size: f32| {
        let mut look = ahead(Walls::Grid);
        look.sizes = [size, 0.5, 0.03, 0.0225];
        look
    };
    let dense = draw(&mut bench, &mesh, "grid-dense", grid(0.2), 0.0, 0.0);
    let medium = draw(&mut bench, &mesh, "grid-medium", grid(0.34), 0.0, 0.0);
    let sparse = draw(&mut bench, &mesh, "grid-sparse", grid(0.6), 0.0, 0.0);
    let mut thin = grid(0.34);
    thin.sizes[2] = 0.005;
    let thin = draw(&mut bench, &mesh, "grid-thin", thin, 0.0, 0.0);
    let brightness = |eye: &Pixels| (40..160).map(|x| light(eye.at(x, 135)[1])).sum::<f32>();
    assert!(brightness(&thin) < brightness(&medium) * 0.8, "thinner lines are less light");
    let (dense, medium, sparse) = (count(&dense), count(&medium), count(&sparse));
    assert!(dense > medium && medium > sparse, "{dense} {medium} {sparse}");
}

#[test]
fn posts_have_their_own_colour() {
    let mut bench = Bench::new();
    let mesh = Arc::new(BoundaryMesh::new(&bench.gpu, &room()).expect("a mesh"));
    let mut look = ahead(Walls::Posts);
    look.posts = [1.0, 0.0, 0.0, 1.0];
    look.sizes[2] = 0.03;
    look.wall[3] = 1.0;
    let eye = draw(&mut bench, &mesh, "posts-red", look, 0.0, 0.0);
    // Somewhere on the wall a post is red, and the line at the top is cyan.
    let red = (40..160).filter(|x| eye.at(*x, 140)[0] > 150 && eye.at(*x, 140)[1] < 30).count();
    assert!(red > 2, "{red}");
    let top: Vec<[u8; 3]> = (76..86).map(|y| eye.at(110, y)).collect();
    assert!(top.iter().any(|c| c[1] > 100 && c[2] > 100 && c[0] < 30), "{top:?}");
}

#[test]
fn the_floor_line_can_be_dashed_or_dotted_and_have_its_own_colour() {
    let mut bench = Bench::new();
    let mesh = Arc::new(BoundaryMesh::new(&bench.gpu, &room()).expect("a mesh"));
    let line = |kind: FloorLineKind, width: f32| {
        let mut look = walls(Walls::None, 0.0);
        look.outline = true;
        look.line = kind;
        look.sizes[3] = width;
        look.floor_line = [1.0, 0.5, 0.0, 1.0];
        look
    };
    // Looking down at the far edge of the floor, 2 m ahead and 1.6 m down.
    let pitch = -(1.6f32 / 2.0).atan();
    let solid = draw(&mut bench, &mesh, "line-solid", line(FloorLineKind::Solid, 0.08), 0.0, pitch);
    let dashed = draw(&mut bench, &mesh, "line-dashed", line(FloorLineKind::Dashed, 0.08), 0.0, pitch);
    let dotted = draw(&mut bench, &mesh, "line-dotted", line(FloorLineKind::Dotted, 0.08), 0.0, pitch);
    let row = |eye: &Pixels| -> Vec<bool> { (30..170).map(|x| eye.at(x, 100)[0] > 40).collect() };
    assert!(row(&solid).iter().all(|lit| *lit), "{:?}", row(&solid));
    assert!(changes(&row(&dashed)) >= 8 && changes(&row(&dotted)) >= 8);
    let orange = solid.at(100, 100);
    assert!(orange[0] > 150 && orange[1] > 50 && orange[1] < orange[0] && orange[2] < 30, "{orange:?}");
}

#[test]
fn markers_show_the_middle_the_front_and_the_play_area() {
    let mut bench = Bench::new();
    let mesh = Arc::new(BoundaryMesh::new(&bench.gpu, &room()).expect("a mesh"));
    let mut look = walls(Walls::None, 0.0);
    look.floor_line[3] = 0.0;
    look.marker_color = [1.0, 1.0, 0.0, 1.0];
    look.markers = Markers { origin: [0.0, 0.0], yaw: 0.0, play_area: [2.0, 1.5], center: true, forward: true, show_play_area: true };
    // Straight down from 1.6 m: a pixel is 1.6 cm, and the front is up.
    let eye = draw(&mut bench, &mesh, "markers", look, 0.0, -std::f32::consts::FRAC_PI_2);
    let yellow = |x: u32, y: u32| {
        let c = eye.at(x, y);
        c[0] > 100 && c[1] > 100 && c[2] < 30
    };
    assert!(yellow(100, 100) && yellow(106, 100) && yellow(100, 94), "the cross");
    assert!(!yellow(112, 112), "between its arms");
    assert!(yellow(100, 70) && yellow(100, 62), "the arrow's shaft, 0.25 to 0.65 m ahead");
    assert!(!yellow(100, 50), "beyond its tip");
    // The play area's edges are 1 m to the sides and 0.75 m ahead and
    // behind, dashed.
    let left: Vec<bool> = (60..140).map(|y| yellow(38, y)).collect();
    assert!(left.iter().any(|lit| *lit) && changes(&left) >= 4, "{left:?}");
    assert!((60..140).any(|x| yellow(x, 53)) && (60..140).any(|x| yellow(x, 147)));

    // Turned to the left by a quarter, the arrow points to the left.
    look.markers.yaw = std::f32::consts::FRAC_PI_2;
    look.markers.show_play_area = false;
    let eye = draw(&mut bench, &mesh, "markers-turned", look, 0.0, -std::f32::consts::FRAC_PI_2);
    let c = eye.at(70, 100);
    assert!(c[0] > 100 && c[2] < 30, "{c:?}");
}

#[test]
fn walls_can_reach_the_ceiling() {
    let mut bench = Bench::new();
    let mesh = Arc::new(BoundaryMesh::new(&bench.gpu, &room()).expect("a mesh"));
    let mut look = ahead(Walls::Plain);
    // Looking up, the wall of 2 m ends at the top of the picture's half.
    let low = draw(&mut bench, &mesh, "height-2m", look, 0.0, 0.6);
    look.height = 10.0;
    let high = draw(&mut bench, &mesh, "height-ceiling", look, 0.0, 0.6);
    assert!(low.at(100, 20)[1] == 0 && high.at(100, 20)[1] > 12);
}

#[test]
fn the_dashboard_shows_all_of_it_and_warning_colours_are_used() {
    let mut bench = Bench::new();
    let mesh = Arc::new(BoundaryMesh::new(&bench.gpu, &room()).expect("a mesh"));
    let mut look = walls(Walls::Grid, 0.0);
    assert!(!look.shows());
    look.everywhere = 1.0;
    look.outline = true;
    // Behind, to the right: nobody is close to that wall.
    let eye = draw(&mut bench, &mesh, "dashboard", look, -2.4, 0.0);
    assert!(eye.lit() > 1000, "{}", eye.lit());
    let mut warned = ahead(Walls::Grid);
    warned.warning = [0.84, 0.12, 0.1, 1.0];
    let eye = draw(&mut bench, &mesh, "warning", warned, 0.0, 0.0);
    let c = eye.at(100, 135);
    assert!(c[0] > c[1] * 2 && c[0] > 40, "{c:?}");
}

#[test]
fn a_line_that_is_being_drawn_ends_where_the_hand_is() {
    let mut bench = Bench::new();
    // Along the left, then ahead; the rest isn't drawn yet.
    let mesh = Arc::new(BoundaryMesh::of_line(&bench.gpu, &[[-0.8, 0.8], [-0.8, -0.8], [0.4, -0.8]]).expect("a mesh"));
    let look = crate::renderer::plan::drawing_look(-1.6, false);
    // Straight down from 1.6 m: a pixel is 1.6 cm, and the front is up.
    let eye = draw(&mut bench, &mesh, "drawing", look, 0.0, -std::f32::consts::FRAC_PI_2);
    let blue = |x: u32, y: u32| eye.at(x, y)[2] > 100;
    assert!((49..52).any(|x| blue(x, 100)) && (49..52).any(|y| blue(100, y)), "both sides");
    assert!(!(140..160).any(|x| blue(x, 50)) && !(140..160).any(|x| blue(x, 100)), "it isn't closed");
    let wrong = draw(&mut bench, &mesh, "drawing-wrong", crate::renderer::plan::drawing_look(-1.6, true), 0.0, -std::f32::consts::FRAC_PI_2);
    let c = (49..52).map(|y| wrong.at(100, y)).max_by_key(|c| c[0]).unwrap();
    assert!(c[0] > 150 && c[2] < 90, "{c:?}");
}

#[test]
fn the_old_walls_are_grey_behind_the_line_that_is_being_drawn() {
    let mut bench = Bench::new();
    let mesh = Arc::new(BoundaryMesh::new(&bench.gpu, &room()).expect("a mesh"));
    let line = Arc::new(BoundaryMesh::of_line(&bench.gpu, &[[-1.2, -1.2], [1.2, -1.2]]).expect("a mesh"));
    bench.picture.new_line = Some((line, crate::renderer::plan::drawing_look(-1.6, false)));
    let mut old = ahead(Walls::Plain);
    let (grey, strength) = crate::renderer::plan::OLD;
    for color in [&mut old.wall, &mut old.floor_line, &mut old.posts] {
        *color = [grey[0], grey[1], grey[2], color[3] * strength];
    }
    let eye = draw(&mut bench, &mesh, "drawing-over-old", old, 0.0, -0.5);
    let all = || (0..eye.size[1]).flat_map(|y| (0..eye.size[0]).map(move |x| (x, y))).map(|(x, y)| eye.at(x, y));
    let greys = all().filter(|c| c[1] > 25 && c.iter().max().unwrap() - c.iter().min().unwrap() < 30).count();
    let blues = all().filter(|c| c[2] > 100 && c[2] > c[0].saturating_add(60)).count();
    assert!(greys > 500 && blues > 50, "{greys} grey, {blues} blue");
}
