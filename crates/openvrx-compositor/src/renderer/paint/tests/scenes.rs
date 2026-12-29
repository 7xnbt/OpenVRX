//! How the parts of a picture come together, up to the panel.

use std::sync::Arc;

use glam::{Quat, Vec3};
use openvrx_assets::fallback::{self, FallbackColors, FallbackModel};
use openvrx_core::display::{DistortionGrid, DistortionPoint};
use openvrx_ipc::shared::Placement;

use super::bench::{byte, close, display, light, Bench, SIDE};
use crate::renderer::paint::boundary::BoundaryMesh;
use crate::renderer::paint::models::GpuModel;
use crate::renderer::picture::{Backdrop, BoundaryLook, ModelInstance, ModelLook, Surroundings, Walls};

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn empty(color: [u8; 3]) -> Surroundings {
    Surroundings { backdrop: Backdrop::Plain(color.map(light)), origin: Placement::default(), brightness: 1.0 }
}

#[test]
fn what_is_drawn_later_is_in_front() {
    let mut bench = Bench::new();
    bench.picture.world = vec![Bench::view(bench.plain(BLUE), Placement::default())];
    // The second panel covers the first, although it is farther away.
    bench.picture.overlays = vec![
        Bench::panel(bench.plain(RED), [0.0, 0.0, -1.0], [0.4, 0.4]),
        Bench::panel(bench.plain(GREEN), [0.2, 0.0, -2.0], [0.4, 0.4]),
    ];
    bench.picture.dashboard = vec![Bench::panel(bench.plain([255; 4]), [0.0, 0.1, -3.0], [0.1, 0.1])];
    let [eye, _] = bench.draw();
    assert_eq!(eye.at(85, 105), [255, 0, 0]);
    assert_eq!(eye.at(110, 105), [0, 255, 0]);
    assert_eq!(eye.at(100, 97), [255, 255, 255]);
    assert_eq!(eye.at(10, 10), [0, 0, 255]);
}

#[test]
fn the_dashboard_darkens_the_world_behind_it_but_not_itself() {
    let mut bench = Bench::new();
    let world = [200u8, 100, 50];
    bench.picture.world = vec![Bench::view(bench.plain([200, 100, 50, 255]), Placement::default())];
    bench.picture.overlays = vec![Bench::panel(bench.plain([255; 4]), [-0.5, 0.0, -1.0], [0.2, 0.2])];
    bench.picture.dim = 0.35;
    bench.picture.dashboard = vec![Bench::panel(bench.plain([255; 4]), [0.5, 0.0, -1.0], [0.2, 0.2])];
    let [eye, _] = bench.draw();
    close(eye.at(100, 20), world.map(|c| byte(light(c) * 0.65)), 1);
    close(eye.at(50, 100), [byte(0.65); 3], 1);
    assert_eq!(eye.at(150, 100), [255; 3]);
}

#[test]
fn a_programs_colour_lies_over_its_world_and_below_the_overlays() {
    let mut bench = Bench::new();
    bench.picture.world = vec![Bench::view(bench.plain([200, 100, 50, 255]), Placement::default())];
    // Half of a dark red.
    bench.picture.fades = vec![[0.2 * 0.5, 0.0, 0.0, 0.5]];
    bench.picture.overlays = vec![Bench::panel(bench.plain([255; 4]), [0.5, 0.0, -1.0], [0.2, 0.2])];
    let [eye, _] = bench.draw();
    close(eye.at(20, 20), [byte(light(200) * 0.5 + 0.1), byte(light(100) * 0.5), byte(light(50) * 0.5)], 1);
    assert_eq!(eye.at(150, 100), [255; 3]);
}

#[test]
fn the_world_and_the_surroundings_fade_into_each_other() {
    let mut bench = Bench::new();
    let (place, world) = ([40u8, 90, 160], [220u8, 180, 20]);
    bench.picture.surroundings = Some(empty(place));
    // Two layers, so that a fade of each on its own would show.
    let layer = || Bench::view(bench.plain([world[0], world[1], world[2], 255]), Placement::default());
    bench.picture.world = vec![layer(), layer()];
    for weight in [0.0, 0.3, 0.75, 1.0] {
        bench.picture.world_weight = weight;
        let wanted = [0, 1, 2].map(|i| byte(light(world[i]) * weight + light(place[i]) * (1.0 - weight)));
        for eye in bench.draw() {
            close(eye.at(100, 100), wanted, 1);
        }
    }
}

#[test]
fn without_eyes_everything_is_black() {
    let mut bench = Bench::new();
    bench.picture.eyes = None;
    bench.picture.world = vec![Bench::view(bench.plain([255; 4]), Placement::default())];
    assert_eq!(bench.draw()[0].lit(), 0);
}

#[test]
fn what_the_lens_hides_is_not_drawn() {
    let mut geometry = display();
    // The upper left corner of the left eye's image.
    geometry.eyes[0].hidden_area = vec![[0.0, 0.0], [0.5, 0.0], [0.0, 0.5]];
    let mut bench = Bench::with(geometry);
    bench.picture.surroundings = Some(empty([255; 3]));
    bench.picture.world = vec![Bench::view(bench.plain([255; 4]), Placement::default())];
    for weight in [0.0, 0.5, 1.0] {
        bench.picture.world_weight = weight;
        let [left, right] = bench.draw();
        assert_eq!((left.at(20, 20), left.at(120, 120), right.at(20, 20)), ([0; 3], [255; 3], [255; 3]), "weight {weight}");
    }
}

#[test]
fn the_lens_correction_takes_each_colour_from_its_place() {
    let mut geometry = display();
    let shift = 20.0 / SIDE as f32;
    let grid = DistortionGrid::sample(16, 16, |[u, v]| DistortionPoint { red: [u + shift, v], green: [u, v], blue: [u, v + shift] });
    geometry.eyes[0].distortion = grid;
    let mut bench = Bench::with(geometry);
    // A white square in the middle of both eyes' images.
    bench.picture.world = vec![Bench::panel(bench.plain([255; 4]), [0.0, 0.0, -1.0], [0.8, 0.8])];
    let panel = bench.show([SIDE * 2, SIDE]);
    // Green is where it was; red 20 pixels to the left, blue 20 up.
    assert_eq!(panel.at(100, 100), [255; 3]);
    assert_eq!(panel.at(50, 100), [255, 0, 0]);
    assert_eq!(panel.at(130, 130), [0, 255, 0]);
    assert_eq!(panel.at(130, 50), [0, 0, 255]);
    assert_eq!(panel.at(139, 119), [0, 255, 255]);
    // The right eye has none of that.
    assert_eq!(panel.row_span(100).map(|(_, last)| last), Some(SIDE + 139));
    assert_eq!((panel.at(SIDE + 59, 100), panel.at(SIDE + 60, 100)), ([0; 3], [255; 3]));
}

#[test]
fn what_the_lens_asks_for_beyond_the_image_is_black() {
    let mut geometry = display();
    geometry.eyes[0].distortion = DistortionGrid::sample(8, 8, |[u, v]| DistortionPoint::identity([u * 2.0 - 0.5, v * 2.0 - 0.5]));
    let mut bench = Bench::with(geometry);
    bench.picture.world = vec![Bench::view(bench.plain([255; 4]), Placement::default())];
    let panel = bench.show([SIDE * 2, SIDE]);
    assert_eq!((panel.at(40, 100), panel.at(60, 100), panel.at(100, 160)), ([0; 3], [255; 3], [0; 3]));
}

#[test]
fn the_panel_can_be_shown_in_any_size() {
    let mut bench = Bench::new();
    bench.picture.world = vec![Bench::view(bench.plain([12, 34, 56, 255]), Placement::default())];
    let small = bench.show([100, 50]);
    assert_eq!((small.at(20, 20), small.at(80, 20)), ([12, 34, 56], [12, 34, 56]));
}

pub(super) fn room() -> Vec<[f32; 2]> {
    vec![[-2.0, -2.0], [2.0, -2.0], [2.0, 2.0], [-2.0, 2.0]]
}

pub(super) fn walls(look: Walls, closeness: f32) -> BoundaryLook {
    let mut devices = [[0.0; 4]; 8];
    devices[0] = [0.0, -2.0, closeness, 1.5];
    let color = [0.0, 1.0, 1.0, 0.8];
    BoundaryLook { wall: color, floor_line: color, posts: color, floor: -1.6, height: 2.0, walls: look, devices, ..BoundaryLook::default() }
}

#[test]
fn the_boundary_shows_as_strongly_as_somebody_is_close() {
    let mut bench = Bench::new();
    let mesh = Arc::new(BoundaryMesh::new(&bench.gpu, &room()).expect("a mesh"));
    let mut light_of = |look: BoundaryLook| {
        bench.picture.boundary = Some((Arc::clone(&mesh), look));
        let [eye, _] = bench.draw();
        // The wall ahead, next to the device and far from it.
        let sum = |xs: std::ops::Range<u32>| xs.flat_map(|x| (100..130).map(move |y| (x, y))).map(|(x, y)| light(eye.at(x, y)[1])).sum::<f32>();
        (sum(85..115), sum(0..5), eye.lit())
    };
    let (near, _, _) = light_of(walls(Walls::Grid, 1.0));
    let (half, _, _) = light_of(walls(Walls::Grid, 0.5));
    let (none, _, lit) = light_of(walls(Walls::Grid, 0.0));
    assert!(near > 1.0 && (half / near - 0.5).abs() < 0.05, "{near}, {half}");
    assert!(none == 0.0 && lit == 0);
    // 1.5 metres along the wall it has faded away.
    let mut aside = walls(Walls::Grid, 1.0);
    aside.devices[0] = [-2.0, -2.0, 1.0, 1.0];
    let (middle, left, _) = light_of(aside);
    assert!(left > 0.5 && middle == 0.0, "{left}, {middle}");
}

#[test]
fn the_floor_line_can_stay_and_posts_leave_gaps() {
    let mut bench = Bench::new();
    let mesh = Arc::new(BoundaryMesh::new(&bench.gpu, &room()).expect("a mesh"));
    let far = BoundaryLook { outline: true, ..walls(Walls::None, 0.0) };
    bench.picture.boundary = Some((Arc::clone(&mesh), far));
    let [eye, _] = bench.draw();
    // The far edge of the floor: 1.6 metres down, two metres ahead.
    let (top, bottom) = eye.column_span(100).expect("the line");
    assert!((178..=182).contains(&top) && (178..=182).contains(&bottom), "{top} to {bottom}");
    bench.picture.boundary = Some((Arc::clone(&mesh), walls(Walls::Posts, 1.0)));
    let [eye, _] = bench.draw();
    // Half a metre apart two metres away: a post every 25 pixels.
    let row: Vec<bool> = (70..130).map(|x| eye.at(x, 110)[1] > 30).collect();
    assert!(row.iter().filter(|lit| **lit).count() < 15 && row.iter().any(|lit| *lit), "{row:?}");
}

#[test]
fn controllers_are_in_front_of_or_behind_a_panel() {
    let mut bench = Bench::new();
    let model = fallback::build(FallbackModel::Tracker, &FallbackColors::default());
    let model = Arc::new(GpuModel::new(&bench.gpu, &model).expect("a model"));
    assert!(!model.is_empty());
    let mut green = |depth: f32| {
        bench.picture.overlays = vec![Bench::panel(bench.plain(GREEN), [0.0, 0.0, -1.0], [1.0, 1.0])];
        let placement = Placement::new(Vec3::new(0.0, 0.0, depth), Quat::from_rotation_x(1.2));
        bench.picture.models = vec![ModelInstance { model: Arc::clone(&model), placement }];
        let [eye, _] = bench.draw();
        (60..140).flat_map(|y| (60..140).map(move |x| (x, y))).filter(|(x, y)| eye.at(*x, *y) == [0, 255, 0]).count()
    };
    let (behind, before) = (green(-1.3), green(-0.4));
    assert_eq!(behind, 80 * 80, "the panel hides it");
    assert!(before < 80 * 80 - 100, "it covers a part of the panel: {before}");
}

/// Dividing by a length of zero gives another colour on every card.
#[test]
fn a_model_without_normals_is_lit_as_if_it_faced_the_viewer() {
    let mut bench = Bench::new();
    let mut model = fallback::build(FallbackModel::Tracker, &FallbackColors::default());
    let seen = |bench: &mut Bench, model: &openvrx_assets::model::RenderModel| {
        let model = Arc::new(GpuModel::new(&bench.gpu, model).expect("a model"));
        let placement = Placement::new(Vec3::new(0.0, 0.0, -0.4), Quat::from_rotation_x(1.2));
        bench.picture.models = vec![ModelInstance { model, placement }];
        let [eye, _] = bench.draw();
        eye.lit()
    };
    let with = seen(&mut bench, &model);
    model.meshes.iter_mut().for_each(|mesh| mesh.normals.fill([0.0; 3]));
    let without = seen(&mut bench, &model);
    assert!(with > 200 && without * 10 > with * 9, "{without} pixels instead of {with}");
}

#[test]
fn a_picture_without_models_needs_no_smoothing_and_looks_the_same() {
    // Edges are smoothed with several samples per pixel only when there are
    // meshes; a layer must look the same either way.
    let mut bench = Bench::new();
    let model = fallback::build(FallbackModel::Tracker, &FallbackColors::default());
    let model = Arc::new(GpuModel::new(&bench.gpu, &model).expect("a model"));
    bench.picture.world = vec![
        Bench::view(bench.encoded([SIDE, SIDE], |x, y| [x as u8, y as u8, (x ^ y) as u8, 255]), Placement::default()),
        Bench::panel(bench.plain(RED), [0.013, 0.004, -1.37], [0.4, 0.4]),
    ];
    let [plain, _] = bench.draw();
    // Behind the viewer, so that nothing of it is seen.
    let placement = Placement::new(Vec3::new(0.0, 0.0, 3.0), Quat::IDENTITY);
    bench.picture.models = vec![ModelInstance { model, placement }];
    let [smooth, _] = bench.draw();
    for y in 0..SIDE {
        for x in 0..SIDE {
            close(smooth.at(x, y), plain.at(x, y), 1);
        }
    }
}

#[test]
fn devices_reflect_as_much_light_as_wanted() {
    // A Vive controller's materials have no shine at all, others only that.
    for (specular, diffuse) in [(0.0, 0.5), (1.0, 0.05)] {
        reflects_as_much_as_wanted(specular, diffuse);
    }
}

fn reflects_as_much_as_wanted(specular: f32, diffuse: f32) {
    let mut bench = Bench::new();
    let mut model = fallback::build(FallbackModel::Tracker, &FallbackColors::default());
    model.meshes.iter_mut().for_each(|m| m.colors.clear());
    model.materials.iter_mut().for_each(|m| (m.specular, m.shininess, m.diffuse) = (specular, 2.0, [diffuse; 3]));
    let model = Arc::new(GpuModel::new(&bench.gpu, &model).expect("a model"));
    let placement = Placement::new(Vec3::new(0.0, 0.0, -0.4), Quat::from_rotation_x(0.6));
    bench.picture.models = vec![ModelInstance { model, placement }];
    let pictures = [0.0, 0.5, 1.0].map(|reflections| {
        bench.picture.model_look = ModelLook { reflections, ..ModelLook::default() };
        let [eye, _] = bench.draw();
        (60..140).flat_map(|y| (60..140).map(move |x| (x, y))).map(|(x, y)| light(eye.at(x, y)[1])).collect::<Vec<_>>()
    });
    // Only where the light falls on the model.
    let lit: Vec<usize> = (0..pictures[0].len()).filter(|i| pictures[2][*i] > pictures[0][*i] + 0.01).collect();
    assert!(lit.len() > 200, "shine {specular}: light on {} pixels", lit.len());
    let [none, half, all] = pictures.map(|p| lit.iter().map(|i| p[*i]).sum::<f32>());
    assert!(all > none * 1.5, "shine {specular}: {none} {half} {all}");
    let part = (half - none) / (all - none);
    assert!((0.45..0.6).contains(&part), "shine {specular}, half of the light: {part}");
}

#[test]
fn device_models_can_be_tinted_and_seen_through() {
    let mut bench = Bench::new();
    let model = fallback::build(FallbackModel::Tracker, &FallbackColors::default());
    let model = Arc::new(GpuModel::new(&bench.gpu, &model).expect("a model"));
    let draw = |bench: &mut Bench, look: ModelLook| {
        bench.picture.overlays = vec![Bench::panel(bench.plain(GREEN), [0.0, 0.0, -1.0], [1.0, 1.0])];
        let placement = Placement::new(Vec3::new(0.0, 0.0, -0.4), Quat::from_rotation_x(1.2));
        bench.picture.models = vec![ModelInstance { model: Arc::clone(&model), placement }];
        bench.picture.model_look = look;
        let [eye, _] = bench.draw();
        (60..140).flat_map(|y| (60..140).map(move |x| (x, y))).map(|(x, y)| eye.at(x, y)).collect::<Vec<_>>()
    };
    let stock = draw(&mut bench, ModelLook::default());
    // Where the model is, and not only at its edges.
    let covered: Vec<usize> = (0..stock.len()).filter(|i| stock[*i][1] < 128).collect();
    assert!(covered.len() > 200, "the model covers {} pixels", covered.len());
    let red = draw(&mut bench, ModelLook { tint: [1.0, 0.0, 0.0], ..ModelLook::default() });
    let reddish = covered.iter().filter(|i| red[**i][1] < 8 && red[**i][2] < 8).count();
    assert!(reddish * 10 > covered.len() * 9, "{reddish} of {} are tinted", covered.len());
    let faint = draw(&mut bench, ModelLook { opacity: 0.3, ..ModelLook::default() });
    // The green panel behind shows through.
    let through = covered.iter().filter(|i| faint[**i][1] > stock[**i][1] + 60).count();
    assert!(through * 10 > covered.len() * 9, "{through} of {} let the panel through", covered.len());
}
