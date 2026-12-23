//! How long a camera's pictures are on their way, found out by watching.
//!
//! Drivers that don't say when a picture was taken leave that open: the
//! exposure, reading the sensor out, packing the picture, USB and unpacking
//! it take some hundredths of a second, another number for every camera.  Ten
//! milliseconds wrong are a degree at a quick turn of the head, and the room
//! swims.
//!
//! The pictures know it.  While the head turns, how far the camera turned
//! from one picture to the next is seen in the pictures ([`Sight`]) and
//! known from the headset's tracking.  The two go up and down alike, one
//! later than the other; by how much is the delay.  Only how alike they are
//! counts, not how large they are, because what is near the camera moves
//! more than the turn alone would make it.
//!
//! The same is done for the upper and the lower half of the pictures: a
//! sensor that is read out row by row sees the lower one later.  Which rows
//! show a turn best depends on where the camera looks, so the first answer is
//! only near.  The pictures are then compared with a head that is seen row by
//! row just so, which leaves less to find; and so on until nothing is left.
//!
//! What was found changes the delay slowly, so nothing ever jumps.

use glam::{Affine3A, Quat, Vec3};
use openvrx_core::camera::Lens;
use openvrx_core::pose::Pose;

use super::sight::{Grey, Sight};

/// Delays are looked for up to this one, in milliseconds.
const LONGEST: f64 = 110.0;
/// Milliseconds between the delays that are tried.
const STEP: f64 = 2.0;
const TRIED: usize = (LONGEST / STEP) as usize + 1;
/// The peak is measured this many steps to either side.
const PEAK: usize = 3;
/// How much of what was seen before counts with another pair of pictures.
/// The last thousand pairs matter: about half a minute of turning.
const KEPT: f64 = 0.999;
/// So many pairs are needed.
const FEWEST: f64 = 40.0;
/// How alike the turns have to be, 0 to 1.
const ALIKE: f64 = 0.8;
/// A delay is taken once it is known this well, in milliseconds.
const KNOWN: f64 = 1.0;
/// The same for the time from the first row to the last.
const READOUT_KNOWN: f64 = 2.0;
/// A readout shorter than the first (milliseconds) isn't told apart from
/// none.  Once one is used, only one shorter than the second isn't any more:
/// what is found wavers, and the picture's edges must not.
const LEAST_READOUT: [f64; 2] = [4.0, 2.0];
/// The longest there can be: a picture's time at 30 a second.
const MOST_READOUT: f64 = 33.0;
/// More than this (milliseconds) left to find, and it is looked for anew from
/// there.
const LEFT: f64 = 1.0;
/// The delay changes by so much with every pair, in milliseconds.
const GLIDE: f64 = 0.25;
/// From picture to picture the head has to turn by at least this, in
/// radians: about eight degrees a second.
const LEAST_TURN: f32 = 0.003;
/// A turn that differs by more than this from the head's isn't one: something
/// large moved in front of the camera.
const MOST_APART: f32 = 0.1;
/// A head that moves further than this between two pictures, in metres, was
/// moved by its tracking.
const MOST_MOVED: f32 = 0.3;
/// Pictures further apart than this (nanoseconds) aren't compared.
const PAIR_NS: u64 = 80_000_000;

/// How alike two turns are for every delay.
struct Alike {
    seen: f64,
    both: [f64; TRIED],
    head: [f64; TRIED],
    pairs: f64,
}

impl Default for Alike {
    fn default() -> Self {
        Self { seen: 0.0, both: [0.0; TRIED], head: [0.0; TRIED], pairs: 0.0 }
    }
}

impl Alike {
    /// The pictures show the turn `seen`; the head turned by `head`, for each
    /// delay.
    fn add(&mut self, seen: Vec3, head: &[Vec3; TRIED]) {
        self.pairs = self.pairs * KEPT + 1.0;
        self.seen = self.seen * KEPT + f64::from(seen.length_squared());
        for (i, head) in head.iter().enumerate() {
            self.both[i] = self.both[i] * KEPT + f64::from(seen.dot(*head));
            self.head[i] = self.head[i] * KEPT + f64::from(head.length_squared());
        }
    }

    /// The delay at which they are most alike, and how well that is known,
    /// both in milliseconds.
    fn best(&self) -> Option<(f64, f64)> {
        if self.pairs < FEWEST {
            return None;
        }
        let alike = |i: usize| self.both[i] / (self.seen * self.head[i]).max(1e-30).sqrt();
        let top = (0..TRIED).max_by(|a, b| alike(*a).total_cmp(&alike(*b)))?;
        // At an edge the real one may be beyond it.
        if top < PEAK || top + PEAK >= TRIED {
            return None;
        }
        let (before, at, after) = (alike(top - PEAK), alike(top), alike(top + PEAK));
        let width = STEP * PEAK as f64;
        // How quickly they get less alike beside the peak.  A head that turns
        // evenly has no peak, and tells nothing.
        let bend = (2.0 * at - before - after) / (width * width);
        if at < ALIKE || bend <= 0.0 {
            return None;
        }
        let beside = (after - before) / (2.0 * bend * width);
        let known = ((1.0 - at * at).max(1e-6) / (self.pairs * bend)).sqrt();
        Some((top as f64 * STEP + beside.clamp(-width, width), known))
    }
}

/// The picture before.
struct Before {
    grey: Grey,
    came_ns: u64,
}

/// See the module.
pub(super) struct DelayFinder {
    /// Milliseconds from the middle of taking a picture to its arrival, as
    /// used now.
    delay: f64,
    /// From the first row to the last, as found by now.
    readout: f64,
    /// The same as used now: that, or on the way there, or none.
    used_readout: f64,
    /// It is long enough to be used.
    has_readout: bool,
    found: bool,
    /// The delay and the readout with which the pictures are compared now.
    supposed: (f64, f64),
    sight: Option<Sight>,
    before: Option<Before>,
    whole: Alike,
    upper: Alike,
    lower: Alike,
}

/// What a picture is compared with.
pub(super) struct Picture<'a> {
    pub size: [u32; 2],
    pub rgba: &'a [u8],
    /// The camera's part of it (0 to 1), and its lens.
    pub part: [f32; 4],
    pub lens: Lens,
    /// From the camera's space to the head's.
    pub to_head: Affine3A,
    /// When it came, on an even clock.
    pub came_ns: u64,
}

impl DelayFinder {
    /// Begin with a delay and a readout in milliseconds.
    pub fn new(delay: f64, readout: f64) -> Self {
        let (delay, readout) = (delay.clamp(0.0, LONGEST), readout.clamp(-MOST_READOUT, MOST_READOUT));
        Self {
            delay,
            readout,
            used_readout: readout,
            // It was used the last time.
            has_readout: readout.abs() >= LEAST_READOUT[1],
            found: false,
            supposed: (delay, readout),
            sight: None,
            before: None,
            whole: Alike::default(),
            upper: Alike::default(),
            lower: Alike::default(),
        }
    }

    /// Milliseconds from the middle of taking a picture to its arrival, and
    /// from its first row to its last.
    pub fn now(&self) -> (f64, f64) {
        (self.delay, self.used_readout)
    }

    /// Whether the pictures have told the delay.
    pub fn found(&self) -> bool {
        self.found
    }

    /// The pictures that come next have nothing to do with the last ones.
    pub fn interrupted(&mut self) {
        self.before = None;
    }

    /// Learn from another picture.  `head`: where the head was at a moment.
    pub fn look(&mut self, picture: &Picture<'_>, head: impl Fn(u64) -> Option<Pose>) {
        let (_, aligned, place) = picture.to_head.to_scale_rotation_translation();
        let at = |ns: u64, early: f64| head(ns.saturating_add_signed((early * -1e6) as i64));
        let turned = |early: f64, from_ns: u64, to_ns: u64| {
            let camera = |ns: u64| at(ns, early).map(|head| head.orientation * aligned);
            Some((camera(to_ns)?.inverse() * camera(from_ns)?).normalize())
        };
        // Whether the head turns: over the last picture's time, wherever the
        // last picture is.
        let about = turned(self.delay, picture.came_ns.saturating_sub(20_000_000), picture.came_ns);
        if about.is_none_or(|turn| angle(turn) < LEAST_TURN) {
            self.before = None;
            return;
        }
        if self.sight.as_ref().is_none_or(|sight| !sight.fits(&picture.lens, picture.size, picture.part)) {
            self.sight = Sight::new(picture.lens, picture.size, picture.part);
            self.before = None;
        }
        let Some(sight) = &self.sight else { return };
        let now = Before { grey: sight.small(picture.rgba, picture.size[0] as usize), came_ns: picture.came_ns };
        let Some(before) = self.before.replace(now).filter(|before| {
            picture.came_ns > before.came_ns && picture.came_ns - before.came_ns < PAIR_NS
        }) else {
            return;
        };
        let Some(now) = &self.before else { return };
        let (delay, readout) = self.supposed;
        // The first row was taken longest ago.
        let rows = [delay + readout / 2.0, delay - readout / 2.0].map(|early| turned(early, before.came_ns, now.came_ns));
        let (Some(middle), [Some(first), Some(last)]) = (turned(delay, before.came_ns, now.came_ns), rows) else { return };
        let mut heads = [Vec3::ZERO; TRIED];
        for (i, slot) in heads.iter_mut().enumerate() {
            let Some(turn) = turned(i as f64 * STEP, before.came_ns, now.came_ns) else { return };
            *slot = short(turn);
        }
        // How the camera moved meanwhile, as it saw it before.
        let camera = |ns: u64| at(ns, delay).map(|head| (head.orientation, head.position + head.orientation * place));
        let (Some((facing, from)), Some((_, to))) = (camera(before.came_ns), camera(now.came_ns)) else { return };
        let moved = (facing * aligned).inverse() * (to - from);
        if !moved.is_finite() || moved.length() > MOST_MOVED {
            return;
        }
        let seen = |rows, whole| {
            sight.turn(&before.grey, &now.grey, [first, last], moved, rows, whole).filter(|turned| angle(turned.otherwise) < MOST_APART)
        };
        let Some(whole) = seen(0.0..1.0, None) else { return };
        self.whole.add(short(middle * whole.otherwise), &heads);
        for (rows, alike) in [(0.0..0.5, &mut self.upper), (0.5..1.0, &mut self.lower)] {
            if let Some(part) = seen(rows, Some(whole)) {
                alike.add(short(middle * part.otherwise), &heads);
            }
        }
        self.conclude();
    }

    /// Use what is known by now.
    fn conclude(&mut self) {
        let (mut wanted, mut anew) = (self.supposed, false);
        if let Some((delay, known)) = self.whole.best().filter(|(_, known)| *known < KNOWN) {
            anew |= (delay - wanted.0).abs() > LEFT.max(known * 3.0);
            wanted.0 = delay;
            self.found = true;
        }
        if let (Some((upper, upper_known)), Some((lower, lower_known))) = (self.upper.best(), self.lower.best()) {
            // The middles of the halves are half a picture apart.
            let known = 2.0 * upper_known.hypot(lower_known);
            if known < READOUT_KNOWN {
                let more = 2.0 * (upper - lower);
                anew |= more.abs() > LEFT.max(known * 3.0);
                wanted.1 = (wanted.1 + more).clamp(-MOST_READOUT, MOST_READOUT);
            }
        }
        if anew {
            self.supposed = wanted;
            (self.whole, self.upper, self.lower) = Default::default();
        }
        let towards = |now: f64, wanted: f64| now + (wanted - now).clamp(-GLIDE, GLIDE);
        self.delay = towards(self.delay, wanted.0);
        self.readout = towards(self.readout, wanted.1);
        self.has_readout = self.readout.abs() >= LEAST_READOUT[usize::from(self.has_readout)];
        self.used_readout = towards(self.used_readout, if self.has_readout { self.readout } else { 0.0 });
    }
}

fn angle(turn: Quat) -> f32 {
    short(turn).length()
}

/// A turn as its axis times its angle, the shorter way.
fn short(turn: Quat) -> Vec3 {
    let turn = if turn.w < 0.0 { -turn } else { turn };
    turn.to_scaled_axis()
}
