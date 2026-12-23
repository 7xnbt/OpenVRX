//! Setting up a play area step by step.
//!
//! The PC app and the dashboard in the headset show the same pages in the
//! same words; this decides which page it is, what is missing before the
//! next one, and what comes out.  The front ends only draw it, follow the
//! controllers, and measure the floor ([`crate::FloorSearch`]).
//!
//! The saved room isn't touched until [`Wizard::finish`], so giving up
//! leaves everything as it was.  What was done is kept while the headset or
//! a controller isn't tracked, and while the pages aren't shown.

use glam::{Vec2, Vec3};

use crate::rectangle::{between_half_turns, turned, Rectangle};
use crate::stationary::{circle, STATIONARY_RADII_M, STATIONARY_RADIUS_M};
use crate::{is_roomy, may_be_same_space, CalibrationQuality, Drawing, Flaw, HeadsetTracking, RoomSetup, SetupPlace, Step, Walls, SMALLEST_SIDE_M};

mod words;
#[cfg(feature = "pictures")]
pub(crate) use words::AREA_FOR_GAMES;
pub use words::{Need, Said};

/// Width and depth a rectangle may be typed as, in metres.
pub const SIDES_M: std::ops::RangeInclusive<f32> = SMALLEST_SIDE_M..=10.0;
/// What is suggested to somebody who types a size.
const FIRST_SIZE_M: Vec2 = Vec2::new(2.5, 2.0);
/// How far the floor may be corrected by hand, in metres.
const FLOOR_BY_HAND_M: f32 = 0.5;

/// The pages, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// What is needed, and whether it is there.
    Welcome,
    /// Room scale or stationary.
    Space,
    /// How high the floor is.
    Floor,
    /// Where the edge is.
    Area,
    /// What came out.
    Check,
    /// It is saved.
    Done,
}

impl Stage {
    /// How many pages there are to go through.
    pub const COUNT: usize = 5;

    /// Which one it is, from 1; `None` once everything is done.
    pub fn number(self) -> Option<usize> {
        (self != Stage::Done).then_some(self as usize + 1)
    }

    fn after(self) -> Self {
        match self {
            Stage::Welcome => Stage::Space,
            Stage::Space => Stage::Floor,
            Stage::Floor => Stage::Area,
            Stage::Area => Stage::Check,
            Stage::Check | Stage::Done => Stage::Done,
        }
    }

    fn before(self) -> Self {
        match self {
            Stage::Welcome | Stage::Space => Stage::Welcome,
            Stage::Floor => Stage::Space,
            Stage::Area => Stage::Floor,
            Stage::Check => Stage::Area,
            Stage::Done => Stage::Done,
        }
    }
}

/// How the user wants to play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceKind {
    /// Walking around.
    RoomScale,
    /// Staying on one spot.
    Stationary,
}

/// How the edge of a room-scale space is made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Method {
    /// Walk along it with a controller.
    #[default]
    Draw,
    /// Mark three corners of a rectangle.
    Corners,
    /// Pick width and depth.
    Size,
}

/// What the runtime sees of the user at the moment.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Seen {
    /// A headset is connected.
    pub headset: bool,
    /// Where it is and its heading, while it is tracked.
    pub head: Option<(Vec3, f32)>,
    /// Controllers that are switched on.
    pub controllers_on: usize,
    /// How many of them are tracked.
    pub controllers: usize,
    /// How the headset is tracked.
    pub tracking: HeadsetTracking,
}

/// Where the pages are shown, and what counts there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Here {
    /// On the PC, or in the headset.
    pub place: SetupPlace,
    /// Whether the boundary warns the user.
    pub boundary: Warning,
    /// The dashboard is open in the headset: triggers belong to it, and
    /// mean nothing on the PC.
    pub dashboard: bool,
    /// The headset itself is laid down at the moment, to find the floor.
    pub headset_lies: bool,
}

/// Whether the boundary warns somebody who comes close to it, as the user
/// has set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    /// The settings aren't read yet, so nothing is said about it.
    Unknown,
    /// It is switched off.
    Off,
    /// It appears.
    Appears {
        /// The headset makes it appear.  Only then the old boundary warns
        /// somebody who draws a new one.
        by_headset: bool,
    },
    /// It is switched on, but coming close doesn't bring it up.  This is to
    /// be told about it, if anything: a line that always shows is enough.
    StaysAway(Option<&'static str>),
}

impl Warning {
    /// From the settings: it is `enabled`, the `headset` and the
    /// `controllers` make it appear, and why it `stays_away` if they don't.
    pub fn new(enabled: bool, headset: bool, controllers: bool, stays_away: Option<&'static str>) -> Self {
        match (enabled, headset || controllers) {
            (false, _) => Warning::Off,
            (true, true) => Warning::Appears { by_headset: headset },
            (true, false) => Warning::StaysAway(stays_away),
        }
    }
}

impl Here {
    /// Triggers of controllers count on these pages.
    pub fn has_triggers(&self, seen: &Seen) -> bool {
        seen.controllers > 0 && !(self.place == SetupPlace::Pc && self.dashboard)
    }
}

/// The edge that was made, with its front.
enum Edge {
    Walls(Walls, f32),
    Rectangle(Rectangle),
    Circle { center: Vec2, yaw: f32 },
}

/// The setup while it goes on.
#[derive(Debug, Clone, PartialEq)]
pub struct Wizard {
    stage: Stage,
    /// The room as it was in the beginning.
    before: RoomSetup,
    /// The room as it was seen last, before somebody else had a turn.
    last: RoomSetup,
    /// Somebody else had a turn, or may have had one, since it was this
    /// app's for sure.
    gave_way: bool,
    /// The tracking space it is in, as far as that is known.
    space: Option<String>,
    kind: Option<SpaceKind>,
    method: Method,
    floor: Option<(f32, CalibrationQuality)>,
    /// The floor as it was measured, before it was corrected by hand.
    measured: f32,
    drawing: Drawing,
    /// Why the line can't be used.
    flaw: Option<Flaw>,
    walls: Option<Walls>,
    /// Where the user looked when the line was begun.
    facing: f32,
    /// Corners that were marked.
    marks: Vec<Vec2>,
    /// A corner that was refused, for being this close to the others.
    too_close: Option<f32>,
    /// The trigger is held since the last corner, or since a button was
    /// clicked with it: it counts again once it was let go.
    held: bool,
    size: Vec2,
    radius: f32,
    /// Where the user stood last on the page of the area, and the heading.
    spot: Option<(Vec2, f32)>,
    /// It no longer follows the user.
    fixed: bool,
    /// The front, if the user has turned it at the end.
    front: Option<f32>,
    /// Where the headset was seen last.
    head: Option<(Vec3, f32)>,
    /// It is seen now.
    sees: bool,
}

impl Wizard {
    /// Begin, with the room as it is now.
    pub fn new(before: &RoomSetup) -> Self {
        let sides = |v: f32| v.clamp(*SIDES_M.start(), *SIDES_M.end());
        let was_roomy = before.has_play_area() && is_roomy(before.play_area_size);
        let size = if was_roomy { (before.play_area_size * 10.0).round() / 10.0 } else { FIRST_SIZE_M };
        Self {
            stage: Stage::Welcome,
            kind: None,
            method: Method::default(),
            floor: None,
            measured: 0.0,
            drawing: Drawing::default(),
            flaw: None,
            walls: None,
            facing: before.play_area_yaw,
            marks: Vec::new(),
            too_close: None,
            held: false,
            size: Vec2::new(sides(size.x), sides(size.y)),
            radius: before.stationary_radius().map_or(STATIONARY_RADIUS_M, |r| (r * 10.0).round() / 10.0),
            spot: None,
            fixed: false,
            front: None,
            head: None,
            sees: false,
            before: before.clone(),
            last: before.clone(),
            gave_way: false,
            space: None,
        }
    }

    /// The tracking space of the room, as the runtime says it
    /// ([`crate::Rooms::space`]).
    pub fn in_space(mut self, space: Option<&str>) -> Self {
        self.space = space.map(str::to_owned);
        self
    }

    /// Only the edge is to be made again: the floor stays, and the steps
    /// before can still be gone back to.  Begins like [`Wizard::new`] when
    /// there is no floor.
    pub fn edge_again(before: &RoomSetup) -> Self {
        let mut wizard = Self::new(before);
        if let Some(floor) = before.floor_height {
            wizard.set_floor(floor, before.calibration_quality);
            wizard.kind = Some(if before.stationary_radius().is_some() { SpaceKind::Stationary } else { SpaceKind::RoomScale });
            wizard.stage = Stage::Area;
        }
        wizard
    }

    /// The page to show.
    pub fn stage(&self) -> Stage {
        self.stage
    }

    /// Something was begun that would be a pity to lose.
    pub fn is_under_way(&self) -> bool {
        !matches!(self.stage, Stage::Welcome | Stage::Done)
    }

    /// Whether what was done still fits the room that is saved now, in this
    /// tracking space.  It doesn't when somebody else changed the floor, or
    /// when the base stations are other ones: places are somewhere else
    /// then.  A space that wasn't known in the beginning is remembered.
    ///
    /// The user may recenter meanwhile, and tools may drag the room around:
    /// that ends nothing.  But once somebody else had a turn
    /// ([`Wizard::give_way`]), every change to the space is taken for a play
    /// area that they have finished, until it is this app's turn again
    /// ([`Wizard::go_on`]).
    pub fn fits(&mut self, saved: &RoomSetup, space: Option<&str>) -> bool {
        if !may_be_same_space(self.space.as_deref(), space) {
            return false;
        }
        // The one with its number says more.
        if space.is_some_and(|space| self.space.is_none() || space.contains(':')) {
            self.space = space.map(str::to_owned);
        }
        if saved.floor_height != self.before.floor_height || saved.has_play_area() != self.before.has_play_area() {
            return false;
        }
        if self.gave_way {
            return is_same_area(saved, &self.last);
        }
        if *saved != self.last {
            self.last = saved.clone();
        }
        true
    }

    /// Somebody else sets the room up now, or may have done so while nobody
    /// looked.  What was done here only goes on if they leave the room as it
    /// is.
    pub fn give_way(&mut self) {
        self.gave_way = true;
    }

    /// It is this app's turn again, and what was done here fits the room that
    /// the others have left: changes to it are only a room that is dragged
    /// around, as before.
    pub fn go_on(&mut self) {
        self.gave_way = false;
    }

    // ------------------------------------------------------------ The choices

    /// What the user picked.
    pub fn kind(&self) -> Option<SpaceKind> {
        self.kind
    }

    /// Pick one.
    pub fn choose(&mut self, kind: SpaceKind) {
        if self.kind != Some(kind) {
            (self.kind, self.front, self.fixed) = (Some(kind), None, false);
        }
    }

    /// How a room-scale edge is made.
    pub fn method(&self) -> Method {
        self.method
    }

    /// Make it another way.  What was made in the first one is kept.
    pub fn use_method(&mut self, method: Method) {
        if self.method != method {
            self.drawing.follow(None, false);
            // The trigger may still be held from the click.
            (self.method, self.front, self.held) = (method, None, true);
            (self.fixed, self.too_close) = (false, None);
        }
    }

    /// Width and depth for [`Method::Size`].
    pub fn size(&self) -> Vec2 {
        self.size
    }

    /// Change them.
    pub fn set_size(&mut self, size: Vec2) {
        if size.is_finite() {
            self.size = size.clamp(Vec2::splat(*SIDES_M.start()), Vec2::splat(*SIDES_M.end()));
        }
    }

    /// The radius of a stationary boundary.
    pub fn radius(&self) -> f32 {
        self.radius
    }

    /// Change it.
    pub fn set_radius(&mut self, radius: f32) {
        if radius.is_finite() {
            self.radius = radius.clamp(*STATIONARY_RADII_M.start(), *STATIONARY_RADII_M.end());
        }
    }

    // -------------------------------------------------------------- The floor

    /// The floor that will be used, once it is known.
    pub fn floor(&self) -> Option<f32> {
        self.floor.map(|(height, _)| height)
    }

    /// The floor was found.
    pub fn set_floor(&mut self, height: f32, quality: CalibrationQuality) {
        if height.is_finite() {
            (self.floor, self.measured) = (Some((height, quality)), height);
        }
    }

    /// Correct it by a little, in metres.
    pub fn nudge_floor(&mut self, by: f32) {
        if let Some((height, _)) = self.floor.as_mut().filter(|_| by.is_finite()) {
            *height = (*height + by).clamp(self.measured - FLOOR_BY_HAND_M, self.measured + FLOOR_BY_HAND_M);
        }
    }

    /// Measure it again.
    pub fn forget_floor(&mut self) {
        self.floor = None;
    }

    /// A floor that can be used without measuring: the saved one, or the one
    /// a headset that tracks itself reports places from.
    pub fn known_floor(&self, seen: &Seen) -> Option<f32> {
        self.before.floor_height.or((seen.tracking == HeadsetTracking::Itself).then_some(0.0))
    }

    /// Use that one.  False when there is none.
    pub fn keep_floor(&mut self, seen: &Seen) -> bool {
        let Some(floor) = self.known_floor(seen) else { return false };
        let quality = if self.before.floor_height.is_some() { self.before.calibration_quality } else { CalibrationQuality::Rough };
        self.set_floor(floor, quality);
        true
    }

    // --------------------------------------------------------------- The edge

    /// The line that is being drawn.
    pub fn drawing(&self) -> &Drawing {
        &self.drawing
    }

    /// The line, or the last corner, can't be used.  Only what the way that
    /// is chosen now makes counts, not what another one has left.
    pub fn is_wrong(&self) -> bool {
        self.kind == Some(SpaceKind::RoomScale)
            && match self.method {
                Method::Draw => self.flaw.is_some() || self.drawing.crosses_itself(),
                Method::Corners => self.too_close.is_some(),
                Method::Size => false,
            }
    }

    /// The line goes around too little, so perhaps staying on the spot is
    /// better.
    pub fn is_too_small(&self) -> bool {
        self.is_wrong() && self.method == Method::Draw && matches!(self.flaw, Some(Flaw::TooSmall(_)))
    }

    /// The corners that were marked.
    pub fn marks(&self) -> &[Vec2] {
        &self.marks
    }

    /// Controllers make the edge now: their triggers count.
    pub fn wants_controller(&self) -> bool {
        self.stage == Stage::Area && self.kind == Some(SpaceKind::RoomScale) && self.method != Method::Size && !self.has_edge()
    }

    /// The edge goes around where the user stands: a circle, or a rectangle
    /// whose size is picked.
    pub fn is_around_user(&self) -> bool {
        self.stage == Stage::Area && (self.kind == Some(SpaceKind::Stationary) || (self.kind.is_some() && self.method == Method::Size))
    }

    /// Triggers count on this page: they make the edge, or fix it.
    pub fn wants_trigger(&self) -> bool {
        self.wants_controller() || self.is_around_user()
    }

    /// The edge is there.
    pub fn has_edge(&self) -> bool {
        self.edge().is_some()
    }

    /// Look at where the user is.  A circle, or a rectangle whose size is
    /// picked, goes along until it is fixed or the page is left; without
    /// tracking it stays where it was last.
    pub fn follow(&mut self, seen: &Seen) {
        let head = seen.head.filter(|(place, yaw)| place.is_finite() && yaw.is_finite());
        self.sees = head.is_some();
        let Some((place, yaw)) = head else { return };
        self.head = Some((place, yaw));
        if self.stage == Stage::Area && !self.fixed {
            self.spot = Some((Vec2::new(place.x, place.z), yaw));
            if self.is_around_user() {
                // The front that was picked for another spot.
                self.front = None;
            }
        }
    }

    /// The edge no longer goes along with the user.
    pub fn is_fixed(&self) -> bool {
        self.fixed && self.is_around_user()
    }

    /// Leave it where the user is now, with the front where they look.
    /// False when nobody knows where that is.
    pub fn fix(&mut self) -> bool {
        let can = self.is_around_user() && self.sees;
        self.fixed |= can;
        can
    }

    /// Let it go along again.
    pub fn free(&mut self) {
        self.fixed = false;
    }

    /// A trigger was pulled where no line and no corner is made: what goes
    /// along with the user is fixed or goes along again, and at the end the
    /// front is where they look.
    fn point_out(&mut self) -> Step {
        let done = match (self.stage, self.head) {
            (Stage::Check, Some((_, yaw))) if self.sees => {
                self.turn_front(yaw);
                true
            }
            (Stage::Area, _) if self.fixed => {
                self.free();
                return Step::Grew;
            }
            _ => self.fix(),
        };
        if done {
            Step::Closed
        } else {
            Step::Crossed
        }
    }

    /// Follow a controller that means the place `at` on the floor, if any,
    /// and whether its trigger is held.  When another controller takes over,
    /// tell once that nothing is held.
    ///
    /// Where the edge goes around the user a pull fixes it
    /// ([`Step::Closed`]) or frees it ([`Step::Grew`]), and on the page
    /// where the result is looked at it turns the front.  Without tracking
    /// it does nothing ([`Step::Crossed`]).
    pub fn trigger(&mut self, at: Option<Vec2>, held: bool) -> Step {
        if self.is_around_user() || self.stage == Stage::Check {
            self.drawing.follow(None, false);
            let pulled = !std::mem::replace(&mut self.held, held) && held;
            return if pulled { self.point_out() } else { Step::Nothing };
        }
        if !self.wants_controller() {
            // It has to be let go before it counts again.
            (self.held, _) = (held, self.drawing.follow(None, false));
            return Step::Nothing;
        }
        if !held {
            self.held = false;
        } else if self.held {
            return Step::Nothing;
        }
        if self.method == Method::Corners {
            let Some(at) = at.filter(|at| held && at.is_finite()) else { return Step::Nothing };
            self.held = true;
            return self.mark(at);
        }
        if self.drawing.line().is_empty() {
            self.facing = self.head.map_or(self.facing, |(_, yaw)| yaw);
        }
        let step = self.drawing.follow(at, held);
        match step {
            Step::Grew => self.flaw = None,
            Step::Closed => _ = self.use_line(),
            Step::Nothing | Step::Crossed => {}
        }
        step
    }

    fn mark(&mut self, at: Vec2) -> Step {
        self.too_close = match self.marks.as_slice() {
            [] => None,
            [first] => Some(first.distance(at)),
            [first, second, ..] => Some(from_corners(*first, *second, at).size.y),
        }
        .filter(|apart| *apart < SMALLEST_SIDE_M);
        if self.too_close.is_some() {
            return Step::Crossed;
        }
        self.marks.push(at);
        if self.marks.len() == 3 {
            Step::Closed
        } else {
            Step::Grew
        }
    }

    /// Make walls of the line.  False when it can't be used, and
    /// [`Wizard::says`] tells why.
    fn use_line(&mut self) -> bool {
        match self.drawing.finish() {
            Ok(walls) => (self.walls, self.flaw) = (Some(walls), None),
            Err(flaw) => self.flaw = Some(flaw),
        }
        self.walls.is_some()
    }

    /// Whether there is something to take back.
    pub fn can_undo(&self) -> bool {
        match self.method {
            Method::Draw => !self.drawing.line().is_empty(),
            Method::Corners => !self.marks.is_empty(),
            Method::Size => false,
        }
    }

    /// Take back the last part of the line, or the last corner.
    pub fn undo(&mut self) {
        (self.walls, self.flaw, self.too_close, self.front) = (None, None, None, None);
        match self.method {
            Method::Draw => self.drawing.undo(),
            Method::Corners => {
                self.marks.pop();
            }
            Method::Size => {}
        }
    }

    /// Take back all of it.
    pub fn clear(&mut self) {
        (self.walls, self.flaw, self.too_close, self.front) = (None, None, None, None);
        match self.method {
            Method::Draw => self.drawing.clear(),
            Method::Corners => self.marks.clear(),
            Method::Size => {}
        }
    }

    fn edge(&self) -> Option<Edge> {
        let front = |natural: f32| self.front.unwrap_or(natural);
        match (self.kind?, self.method) {
            (SpaceKind::Stationary, _) => self.spot.map(|(center, yaw)| Edge::Circle { center, yaw: front(yaw) }),
            (SpaceKind::RoomScale, Method::Draw) => self.walls.clone().map(|walls| Edge::Walls(walls, front(self.facing))),
            (SpaceKind::RoomScale, Method::Corners) => {
                let [first, second, third] = self.marks[..] else { return None };
                let rectangle = from_corners(first, second, third);
                Some(Edge::Rectangle(rectangle.facing(front(rectangle.yaw))))
            }
            (SpaceKind::RoomScale, Method::Size) => self.spot.map(|(center, yaw)| {
                let rectangle = Rectangle { center, size: self.size, yaw: between_half_turns(yaw) };
                Edge::Rectangle(rectangle.facing(front(yaw)))
            }),
        }
    }

    /// Turn the front to where the user looks.  A rectangle takes the side
    /// that is nearest to it.
    pub fn turn_front(&mut self, yaw: f32) {
        if yaw.is_finite() {
            self.front = Some(yaw);
        }
    }

    /// The edge to show on the floor, as a line: what was drawn so far, or
    /// all of it.  `pointed` is the place a controller means at the moment,
    /// where the next corner would be.
    pub fn outline(&self, pointed: Option<Vec2>) -> Vec<Vec2> {
        if !matches!(self.stage, Stage::Area | Stage::Check) {
            return Vec::new();
        }
        let closed = |mut corners: Vec<Vec2>| {
            corners.extend(corners.first().copied());
            corners
        };
        match self.edge() {
            Some(Edge::Walls(walls, _)) => return closed(walls.corners),
            Some(Edge::Rectangle(rectangle)) => return closed(corners_of(&rectangle)),
            Some(Edge::Circle { center, .. }) => return closed(circle(center, self.radius)),
            None => {}
        }
        match (self.kind, self.method, self.marks.as_slice()) {
            (Some(SpaceKind::RoomScale), Method::Draw, _) => self.drawing.outline(),
            (Some(SpaceKind::RoomScale), Method::Corners, [first]) => pointed.map(|at| vec![*first, at]).unwrap_or_default(),
            (Some(SpaceKind::RoomScale), Method::Corners, [first, second]) => match pointed.map(|at| from_corners(*first, *second, at)) {
                Some(rectangle) if rectangle.size.y > 0.05 => closed(corners_of(&rectangle)),
                _ => vec![*first, *second],
            },
            _ => Vec::new(),
        }
    }

    // --------------------------------------------------------------- The steps

    /// Go to the next page if nothing is missing ([`Wizard::obstacle`]).  An
    /// edge around the user stays where it is from then on, also when they
    /// come back to it.  The last page is reached by [`Wizard::finish`].
    pub fn next(&mut self, seen: &Seen) -> bool {
        if self.stage >= Stage::Check || self.obstacle(seen).is_some() {
            return false;
        }
        if self.stage == Stage::Area && !self.has_edge() && !self.use_line() {
            return false;
        }
        self.fixed |= self.is_around_user();
        self.go(self.stage.after());
        true
    }

    /// Go back one page.  Everything stays as it was made.
    pub fn back(&mut self) -> bool {
        if matches!(self.stage, Stage::Welcome | Stage::Done) {
            return false;
        }
        self.go(self.stage.before());
        true
    }

    fn go(&mut self, stage: Stage) {
        self.drawing.follow(None, false);
        // The trigger that was pulled on "Next" is no corner.
        (self.stage, self.held) = (stage, true);
    }

    /// The room as it would be now.  Before there is an edge, only the floor
    /// is new.
    pub fn preview(&self) -> RoomSetup {
        let mut room = self.before.clone();
        if let Some((height, quality)) = self.floor {
            (room.floor_height, room.calibration_quality) = (Some(height), quality);
        }
        match self.edge() {
            Some(Edge::Walls(walls, facing)) => room.set_walls(walls, facing),
            Some(Edge::Rectangle(rectangle)) => room.set_rectangle(rectangle),
            Some(Edge::Circle { center, yaw }) => {
                let (floor, quality) = (room.floor_height.unwrap_or(0.0), room.calibration_quality);
                room.make_stationary(Vec3::new(center.x, 0.0, center.y), yaw, self.radius, floor, quality);
            }
            None => {}
        }
        room
    }

    /// The user is content: this is the new room, to be saved.  What isn't
    /// about the space comes from the room as it is now, `saved`: the user
    /// may have recentered since the setup began.  `None` when it isn't
    /// complete.
    pub fn finish(&mut self, saved: &RoomSetup) -> Option<RoomSetup> {
        if self.stage != Stage::Check || self.floor.is_none() || !self.has_edge() {
            return None;
        }
        let room = RoomSetup { origin_mode: saved.origin_mode, seated_origin: saved.seated_origin, ..self.preview() };
        (self.stage, self.before) = (Stage::Done, room.clone());
        Some(room)
    }
}

/// Whether two rooms have their play area at the same place.  How people
/// sit or stand in it doesn't count.
fn is_same_area(a: &RoomSetup, b: &RoomSetup) -> bool {
    let place = |room: &RoomSetup| (room.floor_height, room.play_area_center, room.play_area_size, room.play_area_yaw, room.calibration_quality);
    place(a) == place(b) && a.chaperone == b.chaperone
}

/// The rectangle whose front edge goes from `first` to `second` and that
/// reaches as far back as `third`.
fn from_corners(first: Vec2, second: Vec2, third: Vec2) -> Rectangle {
    let along = (second - first).normalize_or(Vec2::X);
    let across = along.perp();
    let depth = (third - first).dot(across);
    let back = if depth < 0.0 { -across } else { across };
    let center = (first + second) / 2.0 + back * depth.abs() / 2.0;
    // Yaw 0 faces -z.
    Rectangle { center, size: Vec2::new(first.distance(second), depth.abs()), yaw: back.x.atan2(back.y) }
}

fn corners_of(rectangle: &Rectangle) -> Vec<Vec2> {
    let half = rectangle.size / 2.0;
    let corners = [Vec2::new(-half.x, -half.y), Vec2::new(half.x, -half.y), half, Vec2::new(-half.x, half.y)];
    corners.map(|corner| rectangle.center + turned(corner, rectangle.yaw)).to_vec()
}

#[cfg(test)]
mod tests;
