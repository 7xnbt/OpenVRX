//! Drawing the edge of the space: a line on the floor that follows a
//! controller while its trigger is held.
//!
//! Letting go and pulling again goes on where the line ended, so somebody
//! can walk around furniture or change hands.  The line closes by itself
//! when it is back at its start; closed early, a straight line does.  What
//! comes out ([`Drawing::finish`]) are walls that don't cross each other,
//! without the trembling of the hand.

use glam::Vec2;

use crate::rectangle::{edges, largest_rectangle, Rectangle};

/// Points of the line are at least this far apart, in metres.
const STEP: f32 = 0.04;
/// The line is closed when it comes this close to its start.
const CLOSE: f32 = 0.15;
/// A line shorter than this can't be closed: it has only just begun.
const SHORTEST: f32 = 2.0;
/// Loops shorter than this are the hand trembling, not a crossing.
const KNOT: f32 = 0.6;
/// The end of a line this close to its beginning goes on beside it, for at
/// most this long.
const BESIDE: f32 = 0.35;
const MOST_CUT: f32 = 2.0;
/// Walls may be this far from the line that was drawn.
const TOLERANCE: f32 = 0.03;
/// Undoing a crossing goes back this many points before it: 20 cm or more.
const BEFORE_CROSSING: usize = 5;
/// Most points of a line, which is at least 60 m.  Then it counts as closed.
const MOST: usize = 1500;
/// Each side of the largest rectangle that fits has to be this long, in
/// metres: room to stand with the arms out in one direction.
pub const SMALLEST_SIDE_M: f32 = 0.8;
/// What many games for walking around ask for at least (SteamVR's room
/// scale), in metres.
pub const ROOM_SCALE_M: Vec2 = Vec2::new(2.0, 1.5);

/// Why a line can't be used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Flaw {
    /// It is hardly there.
    TooShort,
    /// It crosses itself, so nobody can tell what is inside.
    CrossesItself,
    /// Not even a person has room; with the size of the largest rectangle.
    TooSmall(Vec2),
}

impl Flaw {
    /// What is wrong and what to do, for the user.
    pub fn advice(&self) -> String {
        match self {
            Flaw::TooShort => "There is hardly a line yet. Hold the trigger and draw once around your space.".into(),
            Flaw::CrossesItself => "The line crosses itself. Undo takes you back to just before that. Then go around only once.".into(),
            Flaw::TooSmall(size) => format!(
                "That's too small: a rectangle of only {:.1} × {:.1} m fits, and it has to be at least {SMALLEST_SIDE_M:.1} m wide and deep.",
                size.x, size.y
            ),
        }
    }
}

/// What [`Drawing::follow`] noticed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Nothing new.
    Nothing,
    /// The line has grown.
    Grew,
    /// The line has just begun to cross itself.
    Crossed,
    /// The line is back at its start: it can be finished.
    Closed,
}

/// Walls that were drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Walls {
    /// Their corners, x and z in the tracking space, counter-clockwise.
    pub corners: Vec<Vec2>,
    /// The largest rectangle between them.
    pub play_area: Rectangle,
}

impl Walls {
    /// Whether there is as much room as many games for walking around want.
    pub fn is_roomy(&self) -> bool {
        is_roomy(self.play_area.size)
    }
}

/// Whether a play area of this size is as large as many games for walking
/// around want ([`ROOM_SCALE_M`]).
pub fn is_roomy(size: Vec2) -> bool {
    size.max_element() >= ROOM_SCALE_M.x && size.min_element() >= ROOM_SCALE_M.y
}

/// The line, while it is being drawn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawing {
    points: Vec<Vec2>,
    /// With how many points each part began.
    parts: Vec<usize>,
    /// The trigger is held and the line grows.
    growing: bool,
    /// It was closed.  If it is still here when the trigger is pulled again,
    /// it couldn't be used, and a new line begins.
    closed: bool,
    /// The trigger was let go since then.
    released: bool,
    crossed: bool,
    /// How many points there were before it crossed itself.
    crossed_after: usize,
}

impl Drawing {
    /// The line so far.
    pub fn line(&self) -> &[Vec2] {
        &self.points
    }

    /// The line without points that don't matter, for sending it around.
    pub fn outline(&self) -> Vec<Vec2> {
        simplified(&self.points, 0.01)
    }

    /// The line grows at the moment.
    pub fn is_growing(&self) -> bool {
        self.growing
    }

    /// The line crosses itself.
    pub fn crosses_itself(&self) -> bool {
        self.crossed
    }

    /// It ended at its start.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Whether there is enough of a line to try [`Drawing::finish`].
    pub fn can_finish(&self) -> bool {
        self.points.len() >= 3 && length(&self.points) >= SHORTEST
    }

    /// Follow the controller.  `at` is the place on the floor it means, if
    /// there is one, and `pulled` whether its trigger is held.
    pub fn follow(&mut self, at: Option<Vec2>, pulled: bool) -> Step {
        if !pulled {
            self.growing = false;
            self.released = self.closed;
            return Step::Nothing;
        }
        let Some(at) = at.filter(|at| at.is_finite()) else { return Step::Nothing };
        if self.closed {
            if !self.released {
                return Step::Nothing;
            }
            self.clear();
        }
        if !self.growing {
            self.growing = true;
            self.parts.push(self.points.len());
        }
        if self.points.last().is_some_and(|last| last.distance(at) < STEP) {
            return Step::Nothing;
        }
        self.points.push(at);
        if self.is_back_at_start() || self.points.len() >= MOST {
            (self.closed, self.growing) = (true, false);
            return Step::Closed;
        }
        let crossed = std::mem::replace(&mut self.crossed, untangled(&self.points).is_none());
        if self.crossed && !crossed {
            self.crossed_after = self.points.len() - 1;
            return Step::Crossed;
        }
        Step::Grew
    }

    /// Whether the line has come around: it is close to its start, or has
    /// just crossed its beginning.
    fn is_back_at_start(&self) -> bool {
        let [first, .., last] = self.points.as_slice() else { return false };
        if length(&self.points) < SHORTEST {
            return false;
        }
        if first.distance(*last) < CLOSE {
            return true;
        }
        match untangled(&self.points) {
            // Its beginning was cut off, so it is a loop now.
            Some(loop_) => loop_.first() != Some(first) && length(&loop_) >= SHORTEST,
            None => false,
        }
    }

    /// Take back the last part: what was drawn since the trigger was pulled
    /// the last time.  When the line crosses itself in that part, only from
    /// shortly before the crossing on, so that a long walk isn't lost.
    pub fn undo(&mut self) {
        let Some(from) = self.parts.last().copied() else { return };
        (self.growing, self.closed, self.released) = (false, false, false);
        let before = self.crossed_after.saturating_sub(BEFORE_CROSSING);
        if self.crossed && before > from + BEFORE_CROSSING && untangled(&self.points[..before]).is_some() {
            self.points.truncate(before);
            self.crossed = false;
            return;
        }
        self.parts.pop();
        self.points.truncate(from);
        self.crossed = untangled(&self.points).is_none();
    }

    /// What is wrong with this line and what to do, for the user.
    pub fn advice(&self, flaw: Flaw) -> String {
        match flaw {
            Flaw::TooSmall(_) if self.closed => format!("{} Hold the trigger to draw a new, larger one.", flaw.advice()),
            Flaw::TooSmall(_) => format!("{} Go on with the line, or start again.", flaw.advice()),
            _ => flaw.advice(),
        }
    }

    /// Start again.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The walls that this line makes.
    pub fn finish(&self) -> Result<Walls, Flaw> {
        if !self.can_finish() {
            return Err(Flaw::TooShort);
        }
        let line = untangled(&self.points).ok_or(Flaw::CrossesItself)?;
        let line = without_overshoot(&line);
        if closed_crosses(line) {
            return Err(Flaw::CrossesItself);
        }
        // Straightening must not make walls cross; the finer the less.
        let mut corners = [TOLERANCE, TOLERANCE / 3.0]
            .into_iter()
            .map(|tolerance| straightened(line, tolerance))
            .find(|corners| corners.len() >= 3 && !closed_crosses(corners))
            .unwrap_or_else(|| line.to_vec());
        let area: f32 = edges(&corners).map(|(a, b)| a.perp_dot(b)).sum();
        if area < 0.0 {
            corners.reverse();
        }
        let play_area = largest_rectangle(&corners).ok_or(Flaw::TooSmall(Vec2::ZERO))?;
        if play_area.size.min_element() < SMALLEST_SIDE_M {
            return Err(Flaw::TooSmall(play_area.size));
        }
        Ok(Walls { corners, play_area })
    }
}

fn length(line: &[Vec2]) -> f32 {
    line.windows(2).map(|w| w[0].distance(w[1])).sum()
}

/// Where two lines cross.  Touching ends of neighbours don't count.
fn crossing(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> Option<Vec2> {
    let (ab, cd) = (b - a, d - c);
    let across = ab.perp_dot(cd);
    if across.abs() < 1e-9 {
        return None;
    }
    let (t, u) = ((c - a).perp_dot(cd) / across, (c - a).perp_dot(ab) / across);
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then(|| a + ab * t)
}

/// The line without small loops, and without what sticks out before and
/// after a large one.  `None` when it really crosses itself.
fn untangled(line: &[Vec2]) -> Option<Vec<Vec2>> {
    let mut line = line.to_vec();
    'again: loop {
        for end in 2..line.len().saturating_sub(1) {
            for start in 0..end - 1 {
                let Some(at) = crossing(line[start], line[start + 1], line[end], line[end + 1]) else { continue };
                let around = length(&line[start + 1..=end]) + at.distance(line[start + 1]) + at.distance(line[end]);
                if around < KNOT {
                    line.splice(start + 1..=end, [at]);
                    continue 'again;
                }
                let before = length(&line[..=start]) + line[start].distance(at);
                let after = length(&line[end + 1..]) + at.distance(line[end + 1]);
                if before + after <= (around * 0.1).max(KNOT) {
                    line = std::iter::once(at).chain(line[start + 1..=end].iter().copied()).collect();
                    continue 'again;
                }
                return None;
            }
        }
        return Some(line);
    }
}

/// The line without the part that went on beside its beginning, when it
/// didn't stop at its start.
fn without_overshoot(line: &[Vec2]) -> &[Vec2] {
    let quarter = line.len() / 4;
    let mut lengths = vec![0.0_f32; line.len()];
    for i in 1..line.len() {
        lengths[i] = lengths[i - 1] + line[i].distance(line[i - 1]);
    }
    let whole = lengths.last().copied().unwrap_or(0.0);
    // A gap costs as much as cutting off ten times its length.
    let cut = |from: usize, to: usize| lengths[from] + whole - lengths[to];
    let cost = |from: usize, to: usize| line[from].distance(line[to]) + cut(from, to) * 0.1;
    let mut best = (0, line.len() - 1);
    for from in 0..quarter {
        for to in line.len() - quarter.max(1)..line.len() {
            // Only where the end really is beside the beginning; anything
            // else was meant to be a wall.
            let beside = line[from].distance(line[to]) < BESIDE && cut(from, to) < MOST_CUT;
            if beside && cost(from, to) < cost(best.0, best.1) - 0.02 {
                best = (from, to);
            }
        }
    }
    &line[best.0..=best.1]
}

/// Whether the walls between these corners cross.
fn closed_crosses(corners: &[Vec2]) -> bool {
    let walls: Vec<(Vec2, Vec2)> = edges(corners).collect();
    let count = walls.len();
    (0..count).any(|i| {
        (i + 2..count).filter(|j| !(i == 0 && *j == count - 1)).any(|j| crossing(walls[i].0, walls[i].1, walls[j].0, walls[j].1).is_some())
    })
}

/// A closed line with only the corners it needs to stay within `tolerance`.
fn straightened(line: &[Vec2], tolerance: f32) -> Vec<Vec2> {
    // Two places that surely are corners: the farthest from the middle, and
    // the farthest from that one.
    let middle = line.iter().copied().sum::<Vec2>() / line.len().max(1) as f32;
    let farthest = |from: Vec2| (0..line.len()).max_by(|a, b| line[*a].distance(from).total_cmp(&line[*b].distance(from)));
    let Some(first) = farthest(middle) else { return Vec::new() };
    let Some(second) = farthest(line[first]) else { return Vec::new() };
    let turned: Vec<Vec2> = line[first..].iter().chain(&line[..first]).copied().chain([line[first]]).collect();
    let second = (second + line.len() - first) % line.len();
    let mut corners = simplified(&turned[..=second], tolerance);
    corners.pop();
    corners.extend(simplified(&turned[second..], tolerance));
    corners.pop();
    corners
}

/// A line with only the points it needs to stay within `tolerance`
/// (Ramer, Douglas and Peucker).
pub(crate) fn simplified(line: &[Vec2], tolerance: f32) -> Vec<Vec2> {
    if line.len() < 3 {
        return line.to_vec();
    }
    let mut keep = vec![false; line.len()];
    (keep[0], keep[line.len() - 1]) = (true, true);
    let mut open = vec![(0, line.len() - 1)];
    while let Some((from, to)) = open.pop() {
        let distance = |i: usize| openvrx_core::math::point_segment_distance(line[i], line[from], line[to]);
        let farthest = (from + 1..to).map(|i| (i, distance(i))).max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((at, _)) = farthest.filter(|(_, d)| *d > tolerance) {
            keep[at] = true;
            open.extend([(from, at), (at, to)]);
        }
    }
    line.iter().zip(keep).filter_map(|(point, keep)| keep.then_some(*point)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draw along these corners with the trigger held, a centimetre at a
    /// time and with a trembling hand.  Returns what was noticed last.
    fn draw(drawing: &mut Drawing, corners: &[(f32, f32)]) -> Step {
        let mut last = Step::Nothing;
        let mut count = 0.0_f32;
        for pair in corners.windows(2) {
            let (from, to) = (Vec2::from(pair[0]), Vec2::from(pair[1]));
            let steps = (from.distance(to) / 0.01).ceil() as usize;
            for i in 0..=steps {
                count += 1.0;
                let tremble = Vec2::new((count * 0.7).sin(), (count * 1.1).cos()) * 0.006;
                match drawing.follow(Some(from.lerp(to, i as f32 / steps as f32) + tremble), true) {
                    Step::Nothing | Step::Grew => {}
                    step => last = step,
                }
            }
        }
        last
    }

    const ROOM: [(f32, f32); 5] = [(-1.5, -1.0), (1.5, -1.0), (1.5, 1.0), (-1.5, 1.0), (-1.5, -1.0)];

    #[test]
    fn a_line_around_a_room_closes_by_itself_and_becomes_its_walls() {
        let mut drawing = Drawing::default();
        assert_eq!(draw(&mut drawing, &ROOM), Step::Closed);
        assert!(drawing.is_closed() && !drawing.is_growing() && !drawing.crosses_itself());
        // Holding the trigger on doesn't add anything.
        let points = drawing.line().len();
        assert_eq!(drawing.follow(Some(Vec2::ZERO), true), Step::Nothing);
        assert_eq!(drawing.line().len(), points);
        let walls = drawing.finish().unwrap();
        assert!((4..=9).contains(&walls.corners.len()), "{:?}", walls.corners);
        for corner in ROOM {
            let near = walls.corners.iter().map(|c| c.distance(corner.into())).fold(f32::MAX, f32::min);
            assert!(near < 0.17, "{corner:?} is {near} m from the next corner of {:?}", walls.corners);
        }
        let size = walls.play_area.size;
        assert!((size.max_element() - 3.0).abs() < 0.12 && (size.min_element() - 2.0).abs() < 0.12, "{size:?}");
        assert!(walls.is_roomy());
        let area: f32 = edges(&walls.corners).map(|(a, b)| a.perp_dot(b)).sum::<f32>() / 2.0;
        assert!(area > 5.7, "counter-clockwise, and nothing is missing: {area}");
    }

    #[test]
    fn it_goes_on_after_letting_go_and_a_straight_line_closes_it() {
        let mut drawing = Drawing::default();
        draw(&mut drawing, &ROOM[..3]);
        assert!(drawing.is_growing());
        assert_eq!(drawing.follow(None, false), Step::Nothing);
        assert!(!drawing.is_growing());
        // Three sides; the fourth is a straight line.
        draw(&mut drawing, &ROOM[2..4]);
        drawing.follow(None, false);
        assert!(!drawing.is_closed() && drawing.can_finish());
        let walls = drawing.finish().unwrap();
        assert!((walls.play_area.area() - 6.0).abs() < 0.35, "{walls:?}");
        // The last part can be taken back, and drawn otherwise.
        drawing.undo();
        assert!((drawing.line().last().unwrap().distance(Vec2::new(1.5, 1.0))) < 0.05);
        drawing.undo();
        assert!(drawing.line().is_empty() && !drawing.can_finish());
        assert_eq!(drawing.finish(), Err(Flaw::TooShort));
        drawing.undo();
        // Without a place on the floor the line waits.
        assert_eq!(drawing.follow(None, true), Step::Nothing);
        assert_eq!(drawing.follow(Some(Vec2::NAN), true), Step::Nothing);
        assert!(drawing.line().is_empty());
    }

    #[test]
    fn a_line_that_crosses_itself_is_told_at_once_and_can_be_undone() {
        let mut drawing = Drawing::default();
        // An eight.
        draw(&mut drawing, &[(0.0, 0.0), (3.0, 0.0), (3.0, 2.0)]);
        drawing.follow(None, false);
        assert_eq!(draw(&mut drawing, &[(3.0, 2.0), (1.5, -2.0), (0.2, -2.0)]), Step::Crossed);
        assert!(drawing.crosses_itself());
        assert_eq!(drawing.finish(), Err(Flaw::CrossesItself));
        assert!(Flaw::CrossesItself.advice().contains("Undo"));
        // Only the crossing is taken back, not the whole part.
        drawing.undo();
        assert!(!drawing.crosses_itself() && !drawing.is_growing());
        let last = *drawing.line().last().unwrap();
        assert!((0.05..0.6).contains(&last.y), "just before the first side, which is at 0: {last:?}");
        // And then the part.
        drawing.undo();
        assert!(!drawing.crosses_itself());
        assert!(drawing.line().last().unwrap().distance(Vec2::new(3.0, 2.0)) < 0.05);
        // The straight line that would close it may cross it too.
        draw(&mut drawing, &[(3.0, 2.0), (0.5, 2.0), (0.5, 4.0), (3.0, 4.0)]);
        assert!(!drawing.crosses_itself());
        assert_eq!(drawing.finish(), Err(Flaw::CrossesItself));
        drawing.clear();
        assert_eq!(drawing, Drawing::default());
    }

    #[test]
    fn a_line_that_goes_past_its_start_is_cut_there() {
        // It crosses its own beginning, 40 cm after the start.
        let mut drawing = Drawing::default();
        let past = [(-1.5, -1.0), (1.5, -1.0), (1.5, 1.0), (-1.1, 1.0), (-1.1, -1.4)];
        assert_eq!(draw(&mut drawing, &past), Step::Closed);
        let walls = drawing.finish().unwrap();
        assert!((walls.play_area.area() - 5.2).abs() < 0.3, "{walls:?}");
        // It never touches its beginning but goes on beside it, inside.
        let mut line = Drawing::default();
        let beside = [(-1.5, -1.0), (1.5, -1.0), (1.5, 1.0), (-1.7, 1.0), (-1.7, -0.75), (-0.6, -0.75)];
        for pair in beside.windows(2) {
            let (a, b) = (Vec2::from(pair[0]), Vec2::from(pair[1]));
            line.points.extend((0..50).map(|i| a.lerp(b, i as f32 / 50.0)));
        }
        let walls = line.finish().unwrap();
        assert!(walls.play_area.area() > 5.8, "no slot was cut into it: {walls:?}");
    }

    #[test]
    fn a_trembling_hand_makes_no_crossing() {
        let mut line: Vec<Vec2> = (0..=10).map(|i| Vec2::new(i as f32 * 0.1, 0.0)).collect();
        // A knot of a few centimetres.
        line.extend([(1.05, 0.03), (1.02, 0.06), (0.97, 0.02), (1.0, -0.05), (1.2, -0.02), (1.3, 0.0)].map(Vec2::from));
        let clean = untangled(&line).expect("only a knot");
        assert!(clean.len() < line.len());
        assert!(clean.windows(2).all(|w| w[0].distance(w[1]) > 0.0));
        assert_eq!((clean[0], *clean.last().unwrap()), (line[0], *line.last().unwrap()));
    }

    #[test]
    fn too_small_rooms_are_refused_with_what_to_do() {
        let mut drawing = Drawing::default();
        draw(&mut drawing, &[(0.0, 0.0), (2.0, 0.0), (2.0, 0.5), (0.0, 0.5), (0.0, 0.0)]);
        let Err(flaw @ Flaw::TooSmall(size)) = drawing.finish() else { panic!("half a metre is no room") };
        assert!(size.min_element() < 0.6, "{size:?}");
        assert!(drawing.advice(flaw).contains("new, larger one"));
        // Holding the trigger on changes nothing; pulling it again begins a
        // new line.
        let points = drawing.line().len();
        assert_eq!(drawing.follow(Some(Vec2::new(5.0, 5.0)), true), Step::Nothing);
        assert_eq!(drawing.line().len(), points);
        drawing.follow(None, false);
        assert_eq!(drawing.line().len(), points, "it can still be seen");
        assert_eq!(draw(&mut drawing, &ROOM), Step::Closed);
        assert!((drawing.finish().unwrap().play_area.area() - 6.0).abs() < 0.35);
        // One that is only closed by the button goes on.
        let mut open = Drawing::default();
        draw(&mut open, &[(0.0, 0.0), (2.0, 0.0), (2.0, 0.5)]);
        open.follow(None, false);
        let Err(flaw @ Flaw::TooSmall(_)) = open.finish() else { panic!("a triangle of half a metre") };
        assert!(open.advice(flaw).contains("Go on"));
        let mut spot = Drawing::default();
        spot.follow(Some(Vec2::ZERO), true);
        assert_eq!(spot.finish(), Err(Flaw::TooShort));
        // Small, but enough to stand in.
        let mut small = Drawing::default();
        draw(&mut small, &[(0.0, 0.0), (1.2, 0.0), (1.2, 1.2), (0.0, 1.2), (0.0, 0.0)]);
        assert!(!small.finish().unwrap().is_roomy());
    }

    #[test]
    fn a_line_keeps_its_corners_and_loses_what_lies_between() {
        let square: Vec<Vec2> = [(0.0, 0.0), (2.0, 0.0), (2.0, 2.0), (0.0, 2.0)]
            .map(Vec2::from)
            .windows(2)
            .flat_map(|w| (0..10).map(|i| w[0].lerp(w[1], i as f32 / 10.0)).collect::<Vec<_>>())
            .chain([Vec2::new(0.0, 2.0)])
            .collect();
        assert_eq!(simplified(&square, 0.05).len(), 4);
        assert_eq!(straightened(&square, 0.05).len(), 4, "also closed, wherever it begins");
        let mut shifted = square.clone();
        shifted.rotate_left(7);
        assert_eq!(straightened(&shifted, 0.05).len(), 4);
    }
}
