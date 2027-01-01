//! The edge of the play area, the floor beside it, the markers in its middle,
//! and the play area's rectangle.

use glam::Vec2;

use super::shaders::Program;
use super::tools::{Depth, Mesh, Mix, Tools};
use crate::gpu::Gpu;
use crate::renderer::backend::Result;
use crate::renderer::picture::{BoundaryLook, FloorLineKind, Walls, MAX_BOUNDARY_DEVICES};

mod floor;

/// Shorter edges than this can't be seen and have no direction.
const SHORTEST: f32 = 0.005;
/// Half the length of the arms of the cross where a line begins, in metres.
const START: f32 = 0.075;
/// Half the size of the square that has the markers in it, in metres: the
/// arrow ends 0.65 m from the middle, and lines have a width.
const MARKERS: f32 = 0.85;
/// The end of a line that meets no other one, in [`Corner::side`].
const FREE: f32 = 100.0;

/// `cbuffer Boundary` of `boundary.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    wall_color: [f32; 4],
    floor_color: [f32; 4],
    post_color: [f32; 4],
    warning: [f32; 4],
    form: [f32; 4],
    sizes: [f32; 4],
    finish: [f32; 4],
    mode: [f32; 4],
    origin: [f32; 4],
    ground: [f32; 4],
    marks: [f32; 4],
    devices: [[f32; 4]; MAX_BOUNDARY_DEVICES],
    touches: [[f32; 4]; MAX_BOUNDARY_DEVICES],
}

/// Eleven vectors and two for every device, as in the shader.
const _: () = assert!(size_of::<Constants>() == (11 + 2 * MAX_BOUNDARY_DEVICES) * 16);

/// What a draw call of `boundary.hlsl` draws: `mode.y`.
#[derive(Clone, Copy)]
enum Pass {
    Walls = 0,
    FloorLine = 1,
    Markers = 2,
    PlayArea = 3,
    Floor = 4,
}

/// A corner of one of the rectangles along the edge.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
struct Corner {
    /// x and z.
    at: [f32; 2],
    /// Metres along the edge, and its length.  The floor: its distance from
    /// the edge.
    along: [f32; 2],
    /// Walls: the height as a part of the wall's.  Lines: the direction of
    /// the line's side as an angle, and how far the corner is ahead for every
    /// metre to that side, or [`FREE`].
    side: [f32; 2],
}

/// The walls, the line on the floor, and the markers.
pub struct BoundaryMesh {
    walls: Option<Mesh>,
    line: Option<Mesh>,
    floor: Option<Mesh>,
    markers: Option<Mesh>,
    play_area: Option<Mesh>,
}

/// The edges of a closed polygon.
fn edges(corners: &[[f32; 2]]) -> Vec<(Vec2, Vec2)> {
    corners.iter().enumerate().map(|(i, from)| (Vec2::from_array(*from), Vec2::from_array(corners[(i + 1) % corners.len()]))).collect()
}

/// How sharply a wall may turn and still be the same wall, as the cosine
/// of the angle (30 degrees).
const SAME_WALL: f32 = 0.866;

/// Edges that can be seen, where each begins along its wall, and how long
/// that wall is.  Walls that were drawn by hand curve in many short edges;
/// the pattern goes on over all of them.
fn runs(edges: &[(Vec2, Vec2)]) -> Vec<(Vec2, Vec2, f32, f32)> {
    let mut edges: Vec<(Vec2, Vec2)> = edges.iter().copied().filter(|(a, b)| a.is_finite() && b.is_finite() && a.distance(*b) >= SHORTEST).collect();
    let goes_on = |a: &(Vec2, Vec2), b: &(Vec2, Vec2)| {
        a.1.distance(b.0) < SHORTEST && (a.1 - a.0).normalize_or_zero().dot((b.1 - b.0).normalize_or_zero()) > SAME_WALL
    };
    // Begin at a corner, if there is one.
    let count = edges.len();
    if let Some(corner) = (0..count).find(|i| !goes_on(&edges[(i + count - 1) % count], &edges[*i])) {
        edges.rotate_left(corner);
    }
    let mut runs = Vec::with_capacity(count);
    for run in edges.chunk_by(goes_on) {
        let whole = run.iter().map(|(a, b)| a.distance(*b)).sum();
        let mut along = 0.0;
        for (from, to) in run {
            runs.push((*from, *to, along, whole));
            along += from.distance(*to);
        }
    }
    runs
}

/// Rectangles for the walls over the edges.
fn walls(edges: &[(Vec2, Vec2)]) -> Vec<Corner> {
    let mut walls = Vec::new();
    for (from, to, start, whole) in runs(edges) {
        let end = start + from.distance(to);
        for (at, along, height) in [(from, start, 0.0), (from, start, 1.0), (to, end, 0.0), (to, end, 1.0)] {
            walls.push(Corner { at: at.to_array(), along: [along, whole], side: [height, 0.0] });
        }
    }
    walls
}

/// How far ahead the corner of a line is for every metre to its side, where
/// it meets another line there: both end where they cross, so that no part of
/// the floor is covered twice.  Directions are of length 1.
fn mitre(ahead: Vec2, other: Vec2) -> f32 {
    let (side, others) = (ahead.perp(), other.perp());
    let shared = 1.0 + side.dot(others);
    // The corner of two lines that nearly turn back would be far away.
    if shared > 0.15 {
        others.dot(ahead) / shared
    } else {
        FREE
    }
}

/// Rectangles for lines along the segments; the shader gives them their
/// width.
fn lines(segments: &[(Vec2, Vec2)]) -> Vec<Corner> {
    let runs = runs(segments);
    let ahead = |i: usize| (runs[i].1 - runs[i].0).normalize_or_zero();
    let count = runs.len();
    let mut line = Vec::new();
    for (i, (from, to, start, whole)) in runs.iter().copied().enumerate() {
        let (before, after) = ((i + count - 1) % count, (i + 1) % count);
        let meets = |other: usize, there: Vec2, here: Vec2| if there.distance(here) < SHORTEST { mitre(ahead(i), ahead(other)) } else { FREE };
        let (first, last) = (meets(before, runs[before].1, from), meets(after, runs[after].0, to));
        let angle = ahead(i).x.atan2(-ahead(i).y);
        let end = start + from.distance(to);
        for (at, along, mitre) in [(from, start, first), (from, start, first), (to, end, last), (to, end, last)] {
            line.push(Corner { at: at.to_array(), along: [along, whole], side: [angle, mitre] });
        }
    }
    line
}

/// The square that has the markers in it.
fn markers() -> Vec<Corner> {
    let corner = |x: f32, z: f32| Corner { at: [x * MARKERS, z * MARKERS], along: [0.0; 2], side: [0.0; 2] };
    vec![corner(-1.0, -1.0), corner(-1.0, 1.0), corner(1.0, -1.0), corner(1.0, 1.0)]
}

/// The play area's edges as a square of 2 m around its middle, which the
/// shader stretches to the play area's size.
fn square() -> Vec<Corner> {
    let corners = [Vec2::new(-1.0, -1.0), Vec2::new(1.0, -1.0), Vec2::new(1.0, 1.0), Vec2::new(-1.0, 1.0)];
    let mut square = Vec::new();
    for (from, to) in edges(&corners.map(|c| c.to_array())) {
        let ahead = (to - from) / 2.0;
        let angle = ahead.x.atan2(-ahead.y);
        for at in [from, from, to, to] {
            square.push(Corner { at: at.to_array(), along: [0.0, 0.0], side: [angle, 0.0] });
        }
    }
    square
}

fn upload(gpu: &Gpu, corners: &[Corner]) -> Result<Option<Mesh>> {
    let indices: Vec<u32> = (0..corners.len() as u32).step_by(4).flat_map(|a| [a, a + 1, a + 2, a + 2, a + 1, a + 3]).collect();
    Mesh::new(gpu, corners, Some(&indices))
}

impl BoundaryMesh {
    /// From the corners (x and z) of a closed polygon.  May be called from
    /// any thread.
    pub fn new(gpu: &Gpu, corners: &[[f32; 2]]) -> Result<Self> {
        let edges = edges(corners);
        let (floor, floor_indices) = floor::floor(corners);
        Ok(Self {
            walls: upload(gpu, &walls(&edges))?,
            line: upload(gpu, &lines(&edges))?,
            floor: Mesh::new(gpu, &floor, Some(&floor_indices))?,
            markers: upload(gpu, &markers())?,
            play_area: upload(gpu, &square())?,
        })
    }
}

impl BoundaryMesh {
    /// A line that is being drawn: its points (x and z), with a cross where
    /// it began.
    pub fn of_line(gpu: &Gpu, points: &[[f32; 2]]) -> Result<Self> {
        let points: Vec<Vec2> = points.iter().copied().map(Vec2::from_array).collect();
        let mut segments: Vec<(Vec2, Vec2)> = points.windows(2).map(|w| (w[0], w[1])).collect();
        if let Some(start) = points.first() {
            segments.extend([Vec2::X, Vec2::Y].map(|arm| (*start - arm * START, *start + arm * START)));
        }
        Ok(Self { walls: None, line: upload(gpu, &lines(&segments))?, floor: None, markers: None, play_area: None })
    }
}

/// Draw the boundary as it looks now.
pub fn draw(tools: &Tools, mesh: &BoundaryMesh, look: &BoundaryLook) -> Result<()> {
    let style = match look.walls {
        Walls::Grid => 0.0,
        Walls::Posts => 1.0,
        Walls::None => 2.0,
        Walls::Squares => 3.0,
        Walls::Plain => 4.0,
        Walls::Dots => 5.0,
        Walls::Hexagons => 6.0,
        Walls::Lines => 7.0,
        Walls::Diagonal => 8.0,
    };
    let line = match look.line {
        FloorLineKind::Solid => 0.0,
        FloorLineKind::Dashed => 1.0,
        FloorLineKind::Dotted => 2.0,
    };
    let marks = &look.markers;
    let (sin, cos) = marks.yaw.sin_cos();
    let mut constants = Constants {
        wall_color: look.wall,
        floor_color: look.floor_line,
        post_color: look.posts,
        warning: look.warning,
        form: [look.floor, look.height, style, f32::from(u8::from(look.outline))],
        sizes: look.sizes,
        finish: [look.fill, look.top_fade, f32::from(u8::from(look.top_line)), look.softness],
        mode: [line, 0.0, look.everywhere, look.moved],
        origin: [marks.origin[0], marks.origin[1], cos, sin],
        ground: [marks.play_area[0] * 0.5, marks.play_area[1] * 0.5, look.floor_glow, look.outside_fill],
        marks: [look.devices_used() as f32, f32::from(u8::from(marks.center)), f32::from(u8::from(marks.forward)), 0.0],
        devices: look.devices,
        touches: look.touches,
    };
    let pass = |constants: &mut Constants, pass: Pass, mesh: &Option<Mesh>, pixel: Program| -> Result<()> {
        let Some(mesh) = mesh else { return Ok(()) };
        constants.mode[1] = pass as u32 as f32;
        tools.constants(constants)?;
        tools.programs(Program::BoundaryVs, pixel, Mix::Over, Depth::Flat);
        tools.mesh(mesh);
        Ok(())
    };
    if look.shows() {
        if look.floor_line[3] > 0.0 && (look.floor_glow > 0.0 || look.outside_fill > 0.0) {
            pass(&mut constants, Pass::Floor, &mesh.floor, Program::FloorPs)?;
        }
        if look.walls != Walls::None && look.wall_shows() {
            pass(&mut constants, Pass::Walls, &mesh.walls, Program::WallPs)?;
        }
        if look.floor_line[3] > 0.0 {
            pass(&mut constants, Pass::FloorLine, &mesh.line, Program::LinePs)?;
        }
    }
    // Markers are solid lines in their own colour, always there.
    constants.floor_color = look.marker_color;
    constants.mode[0] = 0.0;
    if look.marker_color[3] > 0.0 {
        if marks.center || marks.forward {
            pass(&mut constants, Pass::Markers, &mesh.markers, Program::LinePs)?;
        }
        if marks.play_area.iter().all(|side| *side > SHORTEST) && marks.show_play_area {
            // Dashes, so that it can't be taken for the boundary.
            constants.mode[0] = 1.0;
            pass(&mut constants, Pass::PlayArea, &mesh.play_area, Program::LinePs)?;
        }
    }
    Ok(())
}

/// Distance of a point (x and z) from the edge of a closed polygon, negative
/// for a point outside.  `None` without an edge.
pub fn distance_to_edge(corners: &[[f32; 2]], point: [f32; 2]) -> Option<f32> {
    let point = Vec2::from_array(point);
    let edges = || corners.iter().enumerate().map(|(i, a)| (Vec2::from_array(*a), Vec2::from_array(corners[(i + 1) % corners.len()])));
    let nearest = edges()
        .map(|(a, b)| {
            let along = b - a;
            let t = if along.length_squared() > 0.0 { ((point - a).dot(along) / along.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
            (a + along * t).distance(point)
        })
        .reduce(f32::min)?;
    // From inside, a line to the side crosses the edge an odd number of
    // times.
    let crosses = |(a, b): &(Vec2, Vec2)| (a.y > point.y) != (b.y > point.y) && point.x < a.x + (point.y - a.y) / (b.y - a.y) * (b.x - a.x);
    Some(if edges().filter(crosses).count() % 2 == 1 { nearest } else { -nearest })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: [[f32; 2]; 4] = [[-1.0, -2.0], [1.0, -2.0], [1.0, 2.0], [-1.0, 2.0]];

    #[test]
    fn every_edge_has_a_wall_and_a_line() {
        let edges = edges(&ROOM);
        let (wall, line) = (walls(&edges), lines(&edges));
        assert_eq!((wall.len(), line.len()), (16, 16));
        assert!(line.iter().all(|corner| (corner.side[1].abs() - 1.0).abs() < 1e-6), "right angles: as far ahead as to the side");
        assert_eq!(wall[0], Corner { at: [-1.0, -2.0], along: [0.0, 2.0], side: [0.0, 0.0] });
        assert_eq!(wall[3], Corner { at: [1.0, -2.0], along: [2.0, 2.0], side: [1.0, 0.0] });
        // The first edge runs along +x; its line's side points along +z.
        let side = Vec2::new(line[0].side[0].cos(), line[0].side[0].sin());
        assert!((side - Vec2::Y).length() < 1e-6, "{side:?}");
        // A double corner adds nothing, nor does nonsense.
        assert_eq!(walls(&super::edges(&[[0.0, 0.0], [0.0, 0.0], [1.0, 0.0]])).len(), 8);
        assert!(walls(&super::edges(&[[f32::NAN, 0.0], [1.0, 0.0]])).is_empty());
        assert!(walls(&super::edges(&[])).is_empty());
    }

    #[test]
    fn a_curved_wall_is_one_wall() {
        // A circle of 1 m radius: no corner anywhere.
        let circle: Vec<[f32; 2]> = (0..36).map(|i| Vec2::from_angle(i as f32 * 10f32.to_radians()).to_array()).collect();
        let runs_of = |corners: &[[f32; 2]]| runs(&edges(corners));
        let round = runs_of(&circle);
        assert_eq!(round.len(), 36);
        assert!(round.iter().all(|(.., whole)| (whole - 6.275).abs() < 0.01), "{round:?}");
        assert!(round.windows(2).all(|w| (w[0].2 + w[0].0.distance(w[0].1) - w[1].2).abs() < 1e-4));
        // A room with one bent side, listed from the middle of that side.
        let bent = [[0.0, -2.1], [1.0, -2.0], [1.0, 2.0], [-1.0, 2.0], [-1.0, -2.0]];
        let mut lengths: Vec<f32> = runs_of(&bent).iter().map(|(.., whole)| (whole * 10.0).round() / 10.0).collect();
        lengths.sort_by(f32::total_cmp);
        assert_eq!(lengths, [2.0, 2.0, 2.0, 4.0, 4.0]);
    }

    #[test]
    fn lines_that_meet_end_where_they_cross() {
        // The outer corners of both lines are the same point, and so are the
        // inner ones, for a gentle bend, a sharp one, and the other way.
        for turn in [0.2f32, 1.2, 2.2, -0.2, -1.2, -2.2] {
            let (a, b) = (Vec2::new(-1.0, 0.0), Vec2::from_angle(turn) * 1.5);
            let line = lines(&[(a, Vec2::ZERO), (Vec2::ZERO, b)]);
            let corner = |c: &Corner, across: f32| {
                let aside = Vec2::from_angle(c.side[0]);
                Vec2::from_array(c.at) + (aside + Vec2::new(aside.y, -aside.x) * c.side[1]) * across
            };
            for across in [-0.05, 0.05] {
                assert!(corner(&line[2], across).distance(corner(&line[4], across)) < 1e-5, "{turn} {across}");
            }
            assert_eq!((line[0].side[1], line[6].side[1]), (FREE, FREE), "the ends meet nothing");
        }
        // Lines that turn back have no corner anywhere near.
        assert_eq!(lines(&[(Vec2::ZERO, Vec2::X), (Vec2::X, Vec2::new(0.0, 0.01))])[2].side[1], FREE);
    }

    /// The same source is compiled for Vulkan, where `cargo shaders` tells the
    /// compiler to lay constants out as Direct3D does.
    #[cfg(windows)]
    #[test]
    fn the_shader_reads_the_constants_as_they_are_written() {
        use windows::Win32::Graphics::Direct3D::Fxc::D3DReflect;
        use windows::Win32::Graphics::Direct3D11::{ID3D11ShaderReflection, D3D11_SHADER_BUFFER_DESC, D3D11_SHADER_VARIABLE_DESC};

        let code = crate::renderer::paint::shaders::Compiled::get().expect("the shaders compile");
        let code = code.code(Program::WallPs);
        // SAFETY: the code is valid for its length, the names end with a zero
        // byte, and the objects are only used while `shader` lives.
        let (size, start) = unsafe {
            let mut shader = std::ptr::null_mut();
            D3DReflect(code.as_ptr().cast(), code.len(), &<ID3D11ShaderReflection as windows::core::Interface>::IID, &mut shader)
                .expect("it can be read");
            let shader = <ID3D11ShaderReflection as windows::core::Interface>::from_raw(shader);
            let buffer = shader.GetConstantBufferByName(windows::core::s!("Boundary")).expect("the buffer");
            let mut desc = D3D11_SHADER_BUFFER_DESC::default();
            buffer.GetDesc(&mut desc).expect("its description");
            let start = |name: windows::core::PCSTR| {
                let mut desc = D3D11_SHADER_VARIABLE_DESC::default();
                buffer.GetVariableByName(name).expect("the variable").GetDesc(&mut desc).expect("its description");
                desc.StartOffset as usize
            };
            use windows::core::s;
            let names = [
                s!("wall_color"),
                s!("floor_color"),
                s!("post_color"),
                s!("warning"),
                s!("form"),
                s!("sizes"),
                s!("finish"),
                s!("mode"),
                s!("origin"),
                s!("ground"),
                s!("marks"),
                s!("devices"),
                s!("touches"),
            ];
            (desc.Size as usize, names.map(start))
        };
        macro_rules! offsets {
            ($($field:ident)*) => { [$(std::mem::offset_of!(Constants, $field)),*] };
        }
        assert_eq!(size, size_of::<Constants>());
        assert_eq!(start, offsets!(wall_color floor_color post_color warning form sizes finish mode origin ground marks devices touches));
    }

    #[test]
    fn the_sides_of_the_play_area_point_out_of_it() {
        let square = square();
        assert_eq!(square.len(), 16);
        for side in square.chunks(4) {
            let middle = (Vec2::from_array(side[0].at) + Vec2::from_array(side[2].at)) / 2.0;
            let aside = Vec2::new(side[0].side[0].cos(), side[0].side[0].sin());
            // The angle is the same for every corner; together with `side`
            // it reaches out of the square and into it.
            assert!(middle.dot(aside).abs() > 0.99, "{middle:?} {aside:?}");
        }
    }

    #[test]
    fn the_distance_counts_from_the_nearest_edge_and_is_negative_outside() {
        let at = |x, z| distance_to_edge(&ROOM, [x, z]).unwrap();
        assert!((at(0.0, 0.0) - 1.0).abs() < 1e-6);
        assert!((at(0.75, 0.3) - 0.25).abs() < 1e-6);
        assert!((at(-0.5, -1.9) - 0.1).abs() < 1e-6);
        assert_eq!(at(1.5, 0.0), -0.5);
        assert_eq!(at(0.0, -7.0), -5.0);
        assert_eq!(distance_to_edge(&[], [0.0, 0.0]), None);
        // An L: the missing quarter is outside.
        let l = [[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [1.0, 1.0], [1.0, 2.0], [0.0, 2.0]];
        assert_eq!(distance_to_edge(&l, [1.5, 1.5]), Some(-0.5));
        assert!((distance_to_edge(&l, [0.5, 1.5]).unwrap() - 0.5).abs() < 1e-6);
    }
}
