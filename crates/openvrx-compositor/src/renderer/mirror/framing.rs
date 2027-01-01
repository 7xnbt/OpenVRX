//! Which part of what an eye sees the VR View shows.
//!
//! The VR View looks through a window: a rectangle in front of the eye, one
//! metre away, on a plane that may be turned against the eye's own.  It may be
//! as large as the eye's image allows and no larger, or a black border shows.
//! Where the lens hides the corners of the image, they are black as well.
//!
//! For one picture of both eyes the window is as large as the images allow
//! together: what neither eye sees is never in it.

use std::sync::Arc;

use glam::{Quat, Vec2, Vec3};
use openvrx_core::display::{DisplayGeometry, Fov};
use openvrx_ipc::shared::{MirrorRequest, Placement, MIRROR_STEADY, MIRROR_SYMMETRIC, MIRROR_WHOLE};

use super::super::paint::joined::{Eyes, AROUND_IMAGE, ROWS, SPOTS};
use super::super::paint::rim::WAYS;

/// Corners of an [`Outline`].  A multiple of eight, so that those of an image
/// are among them.
const CORNERS: usize = WAYS;
/// How far beside the outline still counts as on it, in parts of the image.
const HAIR: f32 = 1e-4;
/// What is hidden isn't trusted when it reaches this close to the middle of the
/// rest.
const LEAST_REACH: f32 = 0.15;
/// The middle of an image is looked from only when it is no closer than this to
/// what is hidden.
const GOOD_REACH: f32 = 0.25;
/// Nor is it trusted when less than this part of the image is left.
const LEAST_LEFT: f32 = 0.12;
/// The outline is this much inside of what is hidden, in parts of the way to
/// there and in texels, because the picture is made from several texels for each
/// of its pixels.
const LESS: f32 = 0.99;
const LESS_TEXELS: f32 = 1.5;
/// The most a window can be enlarged.
const MOST_ZOOM: f32 = 4.0;

/// The part of an eye's image that has something in it, as a polygon around a
/// point from which all of it can be seen.
#[derive(Debug, Clone, PartialEq)]
struct Outline {
    /// That point.
    middle: Vec2,
    /// The corners, seen from there.
    corners: [Vec2; CORNERS],
}

/// The direction of a corner, clockwise from the right.
fn ray(n: usize) -> Vec2 {
    Vec2::from_angle(n as f32 / CORNERS as f32 * std::f32::consts::TAU)
}

/// How far it is to the edge of the image.
fn whole(middle: Vec2, ray: Vec2) -> f32 {
    let room = Vec2::select(ray.cmpgt(Vec2::ZERO), 1.0 - middle, middle);
    (room / ray.abs().max(Vec2::splat(1e-6))).min_element()
}

impl Outline {
    fn around(middle: Vec2, reach: impl Fn(usize) -> f32) -> Self {
        Self { middle, corners: std::array::from_fn(|n| ray(n) * reach(n)) }
    }

    /// Of an image that is there to its edges.
    fn whole() -> Self {
        let middle = Vec2::splat(0.5);
        Self::around(middle, |n| whole(middle, ray(n)))
    }

    /// Of an image of this `size` of which these triangles are hidden, in 0..1
    /// from the upper left.
    fn new(hidden: &[[f32; 2]], size: [u32; 2]) -> Self {
        let triangles: Vec<[Vec2; 3]> = hidden
            .chunks_exact(3)
            .filter(|corners| corners.iter().flatten().all(|v| v.is_finite()))
            .map(|corners| [0, 1, 2].map(|i| Vec2::from(corners[i])))
            .collect();
        if triangles.is_empty() {
            return Self::whole();
        }
        // As far as nothing is in the way.
        let from = |middle: Vec2| {
            Self::around(middle, |n| {
                let edges = triangles.iter().flat_map(|[a, b, c]| [[*a, *b], [*b, *c], [*c, *a]]);
                let hides = edges.filter_map(|edge| meets(ray(n), edge.map(|end| end - middle))).fold(f32::INFINITY, f32::min);
                less(hides, whole(middle, ray(n)), size)
            })
        };
        let seen = |place: Vec2| !triangles.iter().any(|triangle| covers(triangle, place));
        let middle = Vec2::splat(0.5);
        if seen(middle) {
            let outline = from(middle);
            if outline.least() > GOOD_REACH {
                return outline;
            }
        }
        // The lens shows another part of the image.
        const EACH: usize = 32;
        let places = (0..EACH * EACH).map(|n| (Vec2::new((n % EACH) as f32, (n / EACH) as f32) + 0.5) / EACH as f32);
        let (sum, count) = places.filter(|place| seen(*place)).fold((Vec2::ZERO, 0.0), |(sum, count), place| (sum + place, count + 1.0));
        if count < LEAST_LEFT * (EACH * EACH) as f32 || !seen(sum / count) {
            return Self::whole();
        }
        let outline = from(sum / count);
        if outline.least() > LEAST_REACH {
            outline
        } else {
            Self::whole()
        }
    }

    /// The same part of another image of the same thing.  `there`: from places
    /// of the other image to those of this one, where there are any; `back`: the
    /// other way round.
    fn moved(&self, size: [u32; 2], there: impl Fn(Vec2) -> Option<Vec2>, back: impl Fn(Vec2) -> Option<Vec2>) -> Self {
        let centre = Vec2::splat(0.5);
        let middle = if self.middle == centre { Some(centre) } else { back(self.middle) };
        let Some(middle) = middle.filter(|middle| middle.cmpgt(Vec2::ZERO).all() && middle.cmplt(Vec2::ONE).all()) else {
            return Self::whole();
        };
        let holds = |place: Vec2| there(place).is_some_and(|place| self.inside(place) >= 0.0);
        let outline = Self::around(middle, |n| {
            let whole = whole(middle, ray(n));
            // Some of it was taken away already.
            largest(0.0, whole, |reach| holds(middle + ray(n) * reach)).max(1e-4).min(whole - LESS_TEXELS / size[0].min(size[1]).max(1) as f32)
        });
        if outline.least() > LEAST_REACH {
            outline
        } else {
            Self::whole()
        }
    }

    /// The same with other ends, as they were found in an image of this size.
    fn ending(&self, ends: &[f32; WAYS], size: [u32; 2]) -> Self {
        Self::around(self.middle, |n| {
            let whole = whole(self.middle, ray(n));
            let end = if ends[n] < whole - 0.004 { ends[n] } else { f32::INFINITY };
            less(end, whole, size).max(LEAST_REACH)
        })
    }

    fn least(&self) -> f32 {
        self.corners.iter().map(|corner| corner.length()).fold(f32::INFINITY, f32::min)
    }

    /// How far inside a point of the image is, on the line to the middle.  Less
    /// than 0 outside.
    fn inside(&self, uv: Vec2) -> f32 {
        let at = uv - self.middle;
        let away = at.length();
        let turn = at.to_angle().rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
        let n = ((turn * CORNERS as f32) as usize).min(CORNERS - 1);
        let (from, to) = (self.corners[n], self.corners[(n + 1) % CORNERS]);
        if away < 1e-6 {
            return from.length();
        }
        from.perp_dot(to) / (at / away).perp_dot(to - from).max(1e-6) - away
    }

    /// Whether a point of the image is inside.
    fn holds(&self, uv: Vec2) -> bool {
        self.inside(uv) >= -HAIR
    }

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

/// What is used of an image that is hidden from `hides` on and ends at `whole`.
fn less(hides: f32, whole: f32, size: [u32; 2]) -> f32 {
    let texels = LESS_TEXELS / size[0].min(size[1]).max(1) as f32;
    whole.min((hides * LESS).min(hides - texels))
}

/// Whether a point is in a triangle.
fn covers([a, b, c]: &[Vec2; 3], place: Vec2) -> bool {
    let sides = [(a, b), (b, c), (c, a)].map(|(from, to)| (*to - *from).perp_dot(place - *from));
    sides.iter().all(|side| *side > 0.0) || sides.iter().all(|side| *side < 0.0)
}

/// How far from the middle a ray meets an edge.
fn meets(ray: Vec2, [a, b]: [Vec2; 2]) -> Option<f32> {
    let along = b - a;
    let across = ray.perp_dot(along);
    if across.abs() < 1e-9 {
        return None;
    }
    let (reach, part) = (a.perp_dot(along) / across, a.perp_dot(ray) / across);
    (reach >= 0.0 && (0.0..=1.0).contains(&part)).then_some(reach)
}

/// One eye, as far as the VR View has to know it.
#[derive(Clone)]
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
            let in_head = Placement::from_rows(&eye.eye_to_head);
            let cant = in_head.rotation().normalize();
            let mut outline = Outline::new(&eye.hidden_area, geometry.recommended_size);
            if geometry.straight_cameras {
                // The triangles are for the images of programs, which are those
                // of eyes that look straight ahead.
                let drawn = geometry.camera(n).fov;
                let look = |from: Fov, uv: Vec2| Vec3::new(from.left + uv.x * from.width(), from.up - uv.y * from.height(), -1.0);
                let there = |uv: Vec2| drawn.project(cant * look(eye.fov, uv)).map(Vec2::from);
                let back = |uv: Vec2| eye.fov.project(cant.inverse() * look(drawn, uv)).map(Vec2::from);
                outline = outline.moved(geometry.recommended_size, there, back);
            }
            Self { fov: eye.fov, cant, place: in_head.translation(), outline }
        })
    }

    /// The same eye, somewhere else in the head.
    pub fn moved(&self, geometry: &DisplayGeometry, eye: usize) -> Self {
        Self { place: Placement::from_rows(&geometry.eyes[eye].eye_to_head).translation(), ..self.clone() }
    }

    /// How far its image goes, as far as is known: from the point of it from
    /// which all that it shows can be seen.
    pub fn rim(&self) -> [f32; WAYS] {
        self.outline.corners.map(|corner| corner.length())
    }

    /// The same eye, whose image was found to go this far.
    pub fn ending(&self, rim: &[f32; WAYS], size: [u32; 2]) -> Self {
        Self { outline: self.outline.ending(rim, size), ..self.clone() }
    }

    /// Whether a window lies in what the eye's image shows.  `turn`: from the
    /// window's plane to the eye.
    pub fn holds(&self, turn: Quat, edges: Fov) -> bool {
        let middle = [(edges.left + edges.right) / 2.0, (edges.up + edges.down) / 2.0];
        let [xs, ys] = [[edges.left, middle[0], edges.right], [edges.up, middle[1], edges.down]];
        (0..9).filter(|n| *n != 4).all(|n| self.sees(turn * Vec3::new(xs[n % 3], ys[n / 3], -1.0)))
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

    /// The direction of a place in its image, in the head.
    fn way(&self, uv: Vec2) -> Vec3 {
        self.cant * Vec3::new(self.fov.left + uv.x * self.fov.width(), self.fov.up - uv.y * self.fov.height(), -1.0)
    }

    /// Whether its image shows what is in this direction, seen from the eye.
    fn sees(&self, way: Vec3) -> bool {
        self.fov.project(way).is_some_and(|uv| self.outline.holds(Vec2::from(uv)))
    }

    /// The part of the image (u, v, width and height) that a window on the eye's
    /// own plane shows.
    pub fn part(&self, edges: Fov) -> [f32; 4] {
        let [width, height] = [self.fov.width(), self.fov.height()];
        [(edges.left - self.fov.left) / width, (self.fov.up - edges.up) / height, edges.width() / width, edges.height() / height]
    }
}

/// Points along the edges of a window that are looked at for one picture of both
/// eyes.
const AROUND: usize = 32;
/// Farther to a side than this tangent a picture of both eyes never goes: it
/// would mostly show what is there.
const WIDEST: f32 = 3.0;
/// How close things may be, in 1 / metres, so that the images still meet where
/// the window ends above and below them.
const CLOSE: f32 = 1.0;

/// Both eyes as one, which sees as far to each side as they do together.
pub struct Pair {
    /// For the painter.
    pub eyes: Eyes,
    /// Each of them.
    own: [Eye; 2],
    /// Where their outlines cross, as directions from the head.  What neither of
    /// them sees comes farthest into the picture there.
    notches: Vec<Vec3>,
    /// Everything they see, as a window in the head.
    all: Fov,
    /// The last window, and what it was for.
    last: Option<([f32; 2], u32, Window)>,
}

impl Pair {
    /// Of these eyes.
    pub fn new(own: [Eye; 2]) -> Self {
        let [left, right] = &own;
        let edges = own.iter().flat_map(|eye| {
            eye.outline.corners.iter().map(|corner| {
                let way = eye.way(*corner + eye.outline.middle);
                (Vec2::new(way.x, way.y) / (-way.z).max(1e-3)).clamp(Vec2::splat(-WIDEST), Vec2::splat(WIDEST))
            })
        });
        let (least, most) = edges.fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(least, most), at| (least.min(at), most.max(at)));
        let inside = (0..SPOTS * SPOTS).map(|n| {
            let at = (Vec2::new((n % SPOTS) as f32, (n / SPOTS) as f32) + 0.5) / SPOTS as f32;
            let uv = at * (1.0 + 2.0 * AROUND_IMAGE) - AROUND_IMAGE;
            [0, 1].map(|eye| (own[eye].outline.inside(uv).clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)
        });
        let eyes = Eyes {
            fov: [left.fov, right.fov],
            right_from_left: (right.cant.inverse() * left.cant).normalize(),
            place: left.cant.inverse() * (right.place - left.place),
            ends: [left.outline.ends(true), right.outline.ends(false)],
            middles: [left.outline.middle, right.outline.middle],
            inside: inside.collect::<Arc<[_]>>(),
        };
        let all = Fov { left: least.x, right: most.x, up: most.y, down: least.y };
        Self { eyes, notches: [0.0, CLOSE].iter().flat_map(|close| notches(&own, *close)).collect(), all, last: None, own }
    }

    /// The same, after the eyes have moved in the head.
    pub fn moved(&self, geometry: &DisplayGeometry) -> Self {
        Self::new([0, 1].map(|eye: usize| self.own[eye].moved(geometry, eye)))
    }

    /// Whether at least one eye sees each place at the edges of a window, and
    /// everything inside.  `turn`: from the window's plane to the head.
    pub fn holds(&self, turn: Quat, edges: Fov) -> bool {
        let back = turn.inverse();
        let within = |way: &Vec3| {
            let at = back * *way;
            at.z < 0.0 && {
                let [x, y] = [at.x / -at.z, at.y / -at.z];
                x > edges.left + HAIR && x < edges.right - HAIR && y > edges.down + HAIR && y < edges.up - HAIR
            }
        };
        if self.notches.iter().any(within) {
            return false;
        }
        let turns = [0, 1].map(|eye: usize| self.own[eye].cant.inverse() * turn);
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
            (0..2).any(|eye| self.own[eye].sees(turns[eye] * place))
        })
    }

    /// The window both are looked through while the head keeps still, which
    /// shows as much as there is without a place that neither eye sees.
    /// `shape`: width by height of the space there is for it.  The whole picture
    /// has the shape in which it is largest instead.
    pub fn window(&mut self, request: &MirrorRequest, shape: f32) -> Window {
        let (of, flags) = ([shape, zoom(request)], request.flags & (MIRROR_WHOLE | MIRROR_SYMMETRIC));
        if let Some((.., window)) = self.last.filter(|last| (last.0, last.1) == (of, flags)) {
            return window;
        }
        let window = Window { edges: scaled(self.fitted(flags, shape), 1.0 / zoom(request)), plane: Quat::IDENTITY };
        self.last = Some((of, flags, window));
        window
    }

    fn fitted(&self, flags: u32, shape: f32) -> Fov {
        let all = self.all;
        let whole = flags & MIRROR_WHOLE != 0;
        let symmetric = flags & MIRROR_SYMMETRIC != 0;
        if whole && !symmetric && self.holds(Quat::IDENTITY, scaled(all, 0.9995)) {
            return all;
        }
        let of = |middle: Vec2, shape: f32, half: f32| {
            Fov { left: middle.x - half * shape, right: middle.x + half * shape, up: middle.y + half, down: middle.y - half }
        };
        let room = |middle: Vec2, shape: f32| largest(0.0, all.height(), |half| self.holds(Quat::IDENTITY, of(middle, shape, half)));
        // Where there is the most room for it.
        let settled = |mut middle: Vec2, shape: f32| {
            let mut half = room(middle, shape);
            let mut step = if symmetric { 0.0 } else { all.height() * 0.08 };
            while step > all.height() * 0.004 {
                let better = [Vec2::X, Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y].into_iter().find_map(|way| {
                    let there = middle + way * step;
                    let more = room(there, shape);
                    (more > half * 1.0005).then_some((there, more))
                });
                match better {
                    Some(better) => (middle, half) = better,
                    None => step /= 2.0,
                }
            }
            (middle, half)
        };
        let middle = if symmetric { Vec2::ZERO } else { Vec2::new(all.left + all.right, all.up + all.down) / 2.0 };
        let shape = if whole { all.width() / all.height() } else { shape };
        let (mut middle, mut half) = settled(middle, shape);
        let mut shape = shape;
        if whole {
            let mut step = 1.25f32;
            while step > 1.01 {
                let better = [shape * step, shape / step].into_iter().map(|shape| (shape, room(middle, shape)));
                match better.into_iter().find(|(other, more)| more * more * other > half * half * shape * 1.0005) {
                    Some(better) => (shape, half) = better,
                    None => step = step.sqrt(),
                }
            }
            (middle, half) = settled(middle, shape);
        }
        // Not quite to the edge, where rounding decides.
        of(middle, shape, half * 0.9995)
    }
}

/// Where the outlines of both eyes' images cross, as directions from the head,
/// for things that are this close.
fn notches(own: &[Eye; 2], close: f32) -> Vec<Vec3> {
    const EACH: usize = 4;
    let [left, right] = own;
    let corners = &left.outline.corners;
    let at = |along: f32| {
        let along = along.rem_euclid(CORNERS as f32);
        let n = (along as usize).min(CORNERS - 1);
        left.way(left.outline.middle + corners[n].lerp(corners[(n + 1) % CORNERS], along - n as f32))
    };
    let sees = |along: f32| {
        let way = at(along);
        right.sees(right.cant.inverse() * (way - (right.place - left.place) * close * (-way.z).max(0.3 * way.length())))
    };
    let step = 1.0 / EACH as f32;
    let places = (0..CORNERS * EACH).map(|n| n as f32 * step);
    let changes = places.filter(|along| sees(*along) != sees(along + step));
    let found = changes.map(|from| {
        let before = sees(from);
        at(from + largest(0.0, step, |part| sees(from + part) == before))
    });
    found.collect()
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
        Eye { fov, cant: Quat::from_rotation_y(cant), place: Vec3::new(inwards.signum() * -0.032, 0.0, 0.0), outline: Outline::new(&hidden, [2000, 2000]) }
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
            let mut pair = Pair::new(eyes.clone());
            for flags in [0, MIRROR_STEADY, MIRROR_SYMMETRIC, MIRROR_STEADY | MIRROR_WHOLE] {
                let what = format!("cant {cant}, round {round}, flags {flags}");
                let window = pair.window(&ask(flags), 16.0 / 9.0);
                let edges = window.edges;
                assert!((edges.left + edges.right).abs() < 5e-3 && window.plane == Quat::IDENTITY, "{what}: {edges:?}");
                assert!(pair.holds(Quat::IDENTITY, edges) && !pair.holds(Quat::IDENTITY, scaled(edges, 1.02)), "{what}");
                let one = eyes[0].window(&ask(flags | MIRROR_STEADY), 16.0 / 9.0).edges;
                assert!(edges.width() > one.width() * 1.08, "{what}: {} and with one {}", edges.width(), one.width());
            }
            // All of it when nothing is hidden, and else as much as fits
            // without black corners.
            let all = pair.window(&ask(MIRROR_WHOLE), 1.0).edges;
            let much = |edges: Fov| edges.width() * edges.height();
            let most = [1.0, 4.0 / 3.0, 16.0 / 9.0].map(|shape| much(pair.window(&ask(0), shape).edges)).into_iter().fold(0.0, f32::max);
            assert!(much(all) > most * 0.99 && (all.left + all.right).abs() < 5e-3, "{all:?}, {most}");
            assert!(round || cant > 0.0 || all.right > 1.19, "{all:?}");
            assert!(pair.holds(Quat::IDENTITY, all), "{all:?}");
            // Where one ends the other goes on.
            assert!(pair.eyes.ends[0].iter().zip(&pair.eyes.ends[1]).all(|(left, right)| (left + right - 1.0).abs() < 0.01));
            assert!(pair.eyes.ends[0][ROWS / 2] > 0.95);
            assert!((pair.eyes.place.length() - 0.064).abs() < 1e-6 && pair.eyes.place.x > 0.06);
        }
    }

    #[test]
    fn nonsense_about_what_is_hidden_is_ignored() {
        let everything = Outline::new(&[[-1.0, -1.0], [3.0, 0.45], [-1.0, 3.0]], [100, 100]);
        assert!(everything.holds(Vec2::new(0.01, 0.99)) && !everything.holds(Vec2::new(1.01, 0.5)));
        let wild = Outline::new(&[[f32::NAN, 0.0], [0.4, 0.4], [0.6, 0.4], [0.5, 0.5]], [100, 100]);
        assert!(wild.holds(Vec2::new(0.0, 0.0)));
    }
}
