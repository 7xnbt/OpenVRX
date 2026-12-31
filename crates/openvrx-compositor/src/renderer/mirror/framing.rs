//! Which part of what an eye sees the VR View shows.
//!
//! The VR View looks through a window: a rectangle in front of the eye, one
//! metre away, on a plane that may be turned against the eye's own.  It may be
//! as large as the eye's image allows and no larger, or a black border shows.
//! Where the lens hides the corners of the image, they are black as well.

use glam::{Quat, Vec2, Vec3};
use openvrx_core::display::{DisplayGeometry, Fov};
use openvrx_ipc::shared::{MirrorRequest, Placement, MIRROR_STEADY, MIRROR_SYMMETRIC, MIRROR_WHOLE};

use super::super::paint::joined::{Eyes, ROWS};

/// Corners of an [`Outline`].  A multiple of eight, so that those of an image
/// are among them.
const CORNERS: usize = 64;
/// How far beside the outline still counts as on it, in parts of the image times
/// the length of one of its sides.
const HAIR: f32 = 1e-5;
/// What is hidden isn't trusted when it reaches this close to the middle.
const LEAST_REACH: f32 = 0.15;
/// The most a window can be enlarged.
const MOST_ZOOM: f32 = 4.0;

/// The part of an eye's image that has something in it, as a polygon around the
/// image's middle.
struct Outline {
    corners: [Vec2; CORNERS],
}

impl Outline {
    /// Of an image of which these triangles are hidden, in 0..1 from the upper
    /// left.
    fn new(hidden: &[[f32; 2]]) -> Self {
        let edges: Vec<[Vec2; 2]> = hidden
            .chunks_exact(3)
            .filter(|corners| corners.iter().flatten().all(|v| v.is_finite()))
            .flat_map(|corners| {
                let [a, b, c] = [0, 1, 2].map(|i| Vec2::from(corners[i]) - 0.5);
                [[a, b], [b, c], [c, a]]
            })
            .collect();
        let ray = |n: usize| Vec2::from_angle(n as f32 / CORNERS as f32 * std::f32::consts::TAU);
        let image = |ray: Vec2| 0.5 / ray.abs().max_element();
        let reach: Vec<f32> = (0..CORNERS)
            .map(|n| {
                // A little less than there is, because the picture is made from
                // several texels for each of its pixels.
                let hides = edges.iter().filter_map(|edge| meets(ray(n), edge)).fold(f32::INFINITY, f32::min) * 0.99;
                image(ray(n)).min(hides)
            })
            .collect();
        let usable = reach.iter().all(|reach| *reach > LEAST_REACH);
        Self { corners: std::array::from_fn(|n| ray(n) * if usable { reach[n] } else { image(ray(n)) }) }
    }

    /// Whether a point of the image is inside.
    fn holds(&self, uv: Vec2) -> bool {
        let at = uv - 0.5;
        let turn = at.to_angle().rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
        let n = ((turn * CORNERS as f32) as usize).min(CORNERS - 1);
        let (from, to) = (self.corners[n], self.corners[(n + 1) % CORNERS]);
        (to - from).perp_dot(at - from) >= -HAIR
    }
}

impl Outline {
    /// Where it ends to the right of its middle, or to the left, at each height
    /// from top to bottom.  Where there is nothing at a height, it is at the
    /// other side of the image.
    fn ends(&self, right: bool) -> [f32; ROWS] {
        const STEPS: usize = 512;
        std::array::from_fn(|row| {
            let v = (row as f32 + 0.5) / ROWS as f32;
            let side = |step: usize| if right { 1.0 - step as f32 / STEPS as f32 } else { step as f32 / STEPS as f32 };
            (0..STEPS).map(side).find(|u| self.holds(Vec2::new(*u, v))).unwrap_or(side(STEPS))
        })
    }
}

/// How far from the middle a ray meets an edge.
fn meets(ray: Vec2, [a, b]: &[Vec2; 2]) -> Option<f32> {
    let along = *b - *a;
    let across = ray.perp_dot(along);
    if across.abs() < 1e-9 {
        return None;
    }
    let (reach, part) = (a.perp_dot(along) / across, a.perp_dot(ray) / across);
    (reach >= 0.0 && (0.0..=1.0).contains(&part)).then_some(reach)
}

/// One eye, as far as the VR View has to know it.
pub struct Eye {
    /// What it sees.
    pub fov: Fov,
    /// How it is turned against the head.
    pub cant: Quat,
    /// Where it is in the head.
    place: Vec3,
    outline: Outline,
}

/// A window and the plane it is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    /// Its edges, as tangents.
    pub edges: Fov,
    /// From the plane to the head.
    pub plane: Quat,
}

/// Edges around the same middle, `times` as far away from it.
pub fn scaled(edges: Fov, times: f32) -> Fov {
    let middle = [(edges.left + edges.right) / 2.0, (edges.up + edges.down) / 2.0];
    let half = [edges.width() / 2.0 * times, edges.height() / 2.0 * times];
    Fov { left: middle[0] - half[0], right: middle[0] + half[0], up: middle[1] + half[1], down: middle[1] - half[1] }
}

impl Eye {
    /// Both eyes of a display.
    pub fn both(geometry: &DisplayGeometry) -> [Self; 2] {
        [0, 1].map(|n| {
            let eye = &geometry.eyes[n];
            // As for the painter: the triangles are for other images then.
            let hidden = if geometry.straight_cameras { &[][..] } else { &eye.hidden_area[..] };
            let in_head = Placement::from_rows(&eye.eye_to_head);
            Self { fov: eye.fov, cant: in_head.rotation().normalize(), place: in_head.translation(), outline: Outline::new(hidden) }
        })
    }

    /// Whether a window lies in what the eye's image shows.  `turn`: from the
    /// window's plane to the eye.
    pub fn holds(&self, turn: Quat, edges: Fov) -> bool {
        let middle = [(edges.left + edges.right) / 2.0, (edges.up + edges.down) / 2.0];
        let [xs, ys] = [[edges.left, middle[0], edges.right], [edges.up, middle[1], edges.down]];
        (0..9).filter(|n| *n != 4).all(|n| {
            let place = self.fov.project(turn * Vec3::new(xs[n % 3], ys[n / 3], -1.0));
            place.is_some_and(|uv| self.outline.holds(Vec2::from(uv)))
        })
    }

    /// The window this eye is looked through while the head keeps still.
    /// `shape`: width by height of the space there is for it.
    pub fn window(&self, request: &MirrorRequest, shape: f32) -> Window {
        let own = self.fov.width() / self.fov.height();
        let shape = if request.flags & MIRROR_WHOLE != 0 { own } else { shape };
        let symmetric = request.flags & MIRROR_SYMMETRIC != 0;
        let plane = if symmetric { Quat::IDENTITY } else { self.cant };
        let edges = if symmetric || request.flags & MIRROR_STEADY != 0 {
            let middle = if symmetric { [0.0; 2] } else { [(self.fov.left + self.fov.right) / 2.0, (self.fov.up + self.fov.down) / 2.0] };
            let of = |half: f32| {
                Fov { left: middle[0] - half * shape, right: middle[0] + half * shape, up: middle[1] + half, down: middle[1] - half }
            };
            let turn = self.cant.inverse() * plane;
            // Not quite to the edge, where rounding decides.
            of(largest(0.0, self.fov.height(), |half| self.holds(turn, of(half))) * 0.9995)
        } else {
            // The middle of the image, whatever is in its corners.
            let wider = shape / own;
            let part = if wider < 1.0 { [wider, 1.0] } else { [1.0, 1.0 / wider] };
            let half = [self.fov.width() / 2.0 * (1.0 - part[0]), self.fov.height() / 2.0 * (1.0 - part[1])];
            Fov { left: self.fov.left + half[0], right: self.fov.right - half[0], up: self.fov.up - half[1], down: self.fov.down + half[1] }
        };
        Window { edges: scaled(edges, 1.0 / zoom(request)), plane }
    }

    /// The part of the image (u, v, width and height) that a window on the eye's
    /// own plane shows.
    pub fn part(&self, edges: Fov) -> [f32; 4] {
        let [width, height] = [self.fov.width(), self.fov.height()];
        [(edges.left - self.fov.left) / width, (self.fov.up - edges.up) / height, edges.width() / width, edges.height() / height]
    }
}

/// Points along the edges of a window that are looked at for one picture of both
/// eyes.  Their images have a notch where they meet, so the corners aren't
/// enough.
const AROUND: usize = 32;
/// Farther to a side than this tangent a picture of both eyes never goes: it
/// would mostly show what is there.
const WIDEST: f32 = 3.0;

/// Both eyes as one, which sees as far to each side as they do together.
pub struct Pair {
    /// For the painter.
    pub eyes: Eyes,
    /// Everything they see, as a window in the head.
    all: Fov,
}

impl Pair {
    /// Of these eyes.
    pub fn new(eyes: &[Eye; 2]) -> Self {
        let [left, right] = eyes;
        let edges = eyes.iter().flat_map(|eye| {
            eye.outline.corners.iter().map(|corner| {
                let uv = *corner + 0.5;
                let way = eye.cant * Vec3::new(eye.fov.left + uv.x * eye.fov.width(), eye.fov.up - uv.y * eye.fov.height(), -1.0);
                (Vec2::new(way.x, way.y) / (-way.z).max(1e-3)).clamp(Vec2::splat(-WIDEST), Vec2::splat(WIDEST))
            })
        });
        let (least, most) = edges.fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(least, most), at| (least.min(at), most.max(at)));
        Self {
            eyes: Eyes {
                fov: [left.fov, right.fov],
                right_from_left: (right.cant.inverse() * left.cant).normalize(),
                place: left.cant.inverse() * (right.place - left.place),
                ends: [left.outline.ends(true), right.outline.ends(false)],
            },
            all: Fov { left: least.x, right: most.x, up: most.y, down: least.y },
        }
    }

    /// Whether at least one eye sees each place at the edges of a window.
    /// `turn`: from the window's plane to the head.
    pub fn holds(&self, eyes: &[Eye; 2], turn: Quat, edges: Fov) -> bool {
        let turns = [0, 1].map(|eye| eyes[eye].cant.inverse() * turn);
        (0..AROUND).all(|n| {
            const EACH: usize = AROUND / 4;
            let (side, along) = (n / EACH, (n % EACH) as f32 / EACH as f32);
            let (x, y) = (edges.left + edges.width() * along, edges.down + edges.height() * along);
            let place = match side {
                0 => Vec3::new(x, edges.up, -1.0),
                1 => Vec3::new(edges.right, edges.up + edges.down - y, -1.0),
                2 => Vec3::new(edges.left + edges.right - x, edges.down, -1.0),
                _ => Vec3::new(edges.left, y, -1.0),
            };
            (0..2).any(|eye| eyes[eye].fov.project(turns[eye] * place).is_some_and(|uv| eyes[eye].outline.holds(Vec2::from(uv))))
        })
    }

    /// The window both are looked through while the head keeps still; see
    /// [`Eye::window`].
    pub fn window(&self, eyes: &[Eye; 2], request: &MirrorRequest, shape: f32) -> Window {
        let all = self.all;
        let whole = request.flags & MIRROR_WHOLE != 0;
        let shape = if whole { all.width() / all.height() } else { shape };
        let symmetric = request.flags & MIRROR_SYMMETRIC != 0;
        let edges = if whole && !symmetric && request.flags & MIRROR_STEADY == 0 {
            all
        } else {
            let middle = if symmetric { [0.0; 2] } else { [(all.left + all.right) / 2.0, (all.up + all.down) / 2.0] };
            let of = |half: f32| {
                Fov { left: middle[0] - half * shape, right: middle[0] + half * shape, up: middle[1] + half, down: middle[1] - half }
            };
            of(largest(0.0, all.height(), |half| self.holds(eyes, Quat::IDENTITY, of(half))) * 0.9995)
        };
        Window { edges: scaled(edges, 1.0 / zoom(request)), plane: Quat::IDENTITY }
    }
}

/// How many times as large everything is shown.
fn zoom(request: &MirrorRequest) -> f32 {
    if request.zoom.is_finite() {
        request.zoom.clamp(1.0, MOST_ZOOM)
    } else {
        1.0
    }
}

/// The largest number between two that still fits, when all smaller ones do.
/// The smaller one, if not even that fits.
pub fn largest(least: f32, most: f32, fits: impl Fn(f32) -> bool) -> f32 {
    if fits(most) {
        return most;
    }
    let (mut good, mut bad) = (least, most);
    for _ in 0..20 {
        let middle = (good + bad) / 2.0;
        if fits(middle) {
            good = middle;
        } else {
            bad = middle;
        }
    }
    good
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An eye as those of a headset with panels that are turned outwards, whose
    /// lens hides the corners.
    pub fn eye(cant: f32, inwards: f32, round: bool) -> Eye {
        // What is outside of a circle that touches the edges, as thin wedges.
        let hidden = |n: usize| {
            let at = |n: usize, reach: f32| (Vec2::from_angle(n as f32 / 72.0 * std::f32::consts::TAU) * reach + 0.5).to_array();
            [[at(n, 0.55), at(n + 1, 0.55), at(n, 2.0)], [at(n + 1, 0.55), at(n, 2.0), at(n + 1, 2.0)]].concat()
        };
        let hidden: Vec<[f32; 2]> = if round { (0..72).flat_map(hidden).collect() } else { Vec::new() };
        let fov = Fov { left: -1.0 - inwards, right: 1.0 - inwards, up: 1.1, down: -1.1 };
        Eye { fov, cant: Quat::from_rotation_y(cant), place: Vec3::new(inwards.signum() * -0.032, 0.0, 0.0), outline: Outline::new(&hidden) }
    }

    fn ask(flags: u32) -> MirrorRequest {
        MirrorRequest { width: 1920, height: 1080, flags, ..MirrorRequest::default() }
    }

    fn near(found: Fov, wanted: Fov) {
        let off = [found.left - wanted.left, found.right - wanted.right, found.up - wanted.up, found.down - wanted.down];
        assert!(off.iter().all(|off| off.abs() < 2e-3), "{found:?} instead of {wanted:?}");
    }

    #[test]
    fn the_middle_is_shown_in_the_shape_of_the_window() {
        let eye = eye(0.1, 0.2, true);
        let wide = eye.window(&ask(0), 2.0);
        near(wide.edges, Fov { left: -1.2, right: 0.8, up: 0.5, down: -0.5 });
        assert_eq!(wide.plane, eye.cant);
        let [u, v, width, height] = eye.part(wide.edges);
        assert!(u.abs() < 1e-6 && (width - 1.0).abs() < 1e-6 && (v - (1.0 - height) / 2.0).abs() < 1e-6);
        near(eye.window(&ask(0), 0.5).edges, Fov { left: -0.75, right: 0.35, up: 1.1, down: -1.1 });
        near(eye.window(&ask(MIRROR_WHOLE), 0.5).edges, eye.fov);
        let closer = MirrorRequest { zoom: 2.0, ..ask(0) };
        near(eye.window(&closer, 2.0).edges, Fov { left: -0.7, right: 0.3, up: 0.25, down: -0.25 });
        let nonsense = MirrorRequest { zoom: f32::NAN, ..ask(0) };
        assert_eq!(eye.window(&nonsense, 2.0), wide);
    }

    #[test]
    fn a_symmetric_picture_has_straight_ahead_in_its_middle() {
        let eye = eye(0.087, 0.15, false);
        let window = eye.window(&ask(MIRROR_SYMMETRIC), 1.0);
        assert_eq!((window.edges.left, window.edges.up, window.plane), (-window.edges.right, -window.edges.down, Quat::IDENTITY));
        let turn = eye.cant.inverse();
        assert!(eye.holds(turn, scaled(window.edges, 0.999)) && !eye.holds(turn, scaled(window.edges, 1.01)), "as much as there is");
    }

    #[test]
    fn a_steadied_picture_stays_out_of_the_black_corners() {
        let eye = eye(0.0, 0.0, true);
        let window = eye.window(&ask(MIRROR_STEADY), 1.0);
        for corner in [[window.edges.left, window.edges.up], [window.edges.right, window.edges.down]] {
            let uv = Vec2::from(eye.fov.project(Vec3::new(corner[0], corner[1], -1.0)).unwrap());
            let reach = (uv - 0.5).length();
            assert!(reach < 0.55 && reach > 0.53, "{reach}");
        }
    }

    #[test]
    fn both_eyes_together_see_farther_than_one() {
        for (cant, round) in [(0.0, false), (0.087, false), (0.0, true), (0.087, true)] {
            let eyes = [eye(cant, 0.2, round), eye(-cant, -0.2, round)];
            let pair = Pair::new(&eyes);
            for flags in [0, MIRROR_STEADY, MIRROR_SYMMETRIC, MIRROR_STEADY | MIRROR_WHOLE] {
                let what = format!("cant {cant}, round {round}, flags {flags}");
                let window = pair.window(&eyes, &ask(flags), 16.0 / 9.0);
                let edges = window.edges;
                assert!((edges.left + edges.right).abs() < 5e-3 && window.plane == Quat::IDENTITY, "{what}: {edges:?}");
                assert!(pair.holds(&eyes, Quat::IDENTITY, edges) && !pair.holds(&eyes, Quat::IDENTITY, scaled(edges, 1.02)), "{what}");
                let one = eyes[0].window(&ask(flags | MIRROR_STEADY), 16.0 / 9.0).edges;
                assert!(edges.width() > one.width() * 1.08, "{what}: {} and with one {}", edges.width(), one.width());
            }
            let all = pair.window(&eyes, &ask(MIRROR_WHOLE), 1.0).edges;
            assert!(all.right > 1.19 && (all.left + all.right).abs() < 5e-3, "{all:?}");
            // Where one ends the other goes on.
            assert!(pair.eyes.ends[0].iter().zip(&pair.eyes.ends[1]).all(|(left, right)| (left + right - 1.0).abs() < 0.01));
            assert!(pair.eyes.ends[0][ROWS / 2] > 0.95);
            assert!((pair.eyes.place.length() - 0.064).abs() < 1e-6 && pair.eyes.place.x > 0.06);
        }
    }

    #[test]
    fn nonsense_about_what_is_hidden_is_ignored() {
        let everything = Outline::new(&[[-1.0, -1.0], [3.0, 0.45], [-1.0, 3.0]]);
        assert!(everything.holds(Vec2::new(0.01, 0.99)) && !everything.holds(Vec2::new(1.01, 0.5)));
        let wild = Outline::new(&[[f32::NAN, 0.0], [0.4, 0.4], [0.6, 0.4], [0.5, 0.5]]);
        assert!(wild.holds(Vec2::new(0.0, 0.0)));
    }
}
