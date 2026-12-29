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
//! later than the other; by how much is the delay.  How large they are may
//! differ a little, because what is near the camera moves more than the turn
//! alone would make it.
//!
//! Not every turn tells it.  One that goes on evenly looks the same however
//! late it is, and what moves in front of a camera, or is very near, looks
//! like a turn that never was.  So what was seen is put together in parts of
//! some twenty pairs of pictures.  A part whose pictures fit the head badly
//! counts less, and how well the delay is known follows from how much it
//! changes when one part or another is left out: what only a single quick turn
//! says isn't believed.  Two cameras have to agree about each turn.
//!
//! The same is done for the upper and the lower half of the pictures: a
//! sensor that is read out row by row sees the lower one later.  Which rows
//! show a turn best depends on where the camera looks, so the first answer is
//! only near.  The pictures are then compared with a head that is seen row by
//! row just so, which leaves less to find; and so on until nothing is left.
//!
//! What was known before the first picture counts as well, as much as it was
//! worth.  A new answer that is hardly another one changes nothing, and
//! whoever uses it goes there slowly, so nothing ever jumps.

use std::collections::VecDeque;

use glam::{Quat, Vec3};
use openvrx_core::camera::CameraInfo;
use openvrx_core::pose::Pose;

use super::sight::{Grey, Sight, Turned};

/// Delays are looked for up to this one, in milliseconds.
const LONGEST: f64 = 110.0;
/// Milliseconds between the delays that are tried.
const STEP: f64 = 2.0;
const TRIED: usize = (LONGEST / STEP) as usize + 1;
/// The peak is measured this many steps to either side.
const PEAK: usize = 2;
/// A part is so many pairs of pictures, and so many parts are kept: the last
/// half minute of turning at 30 pictures a second.
const PAIRS: u32 = 20;
const PARTS: usize = 45;
/// So few parts say nothing yet.
const FEWEST: usize = 6;
/// At most this part of the turns may be left unexplained.
const UNLIKE: f64 = 0.36;
/// The pictures may show turns that are larger or smaller by this part.
const LARGER: f64 = 0.1;
/// The delay is found once it is known this well, in milliseconds.
const KNOWN: f64 = 1.0;
/// It is never known better than this, whatever the numbers say.
const BEST_KNOWN: f64 = 0.3;
/// Knowing it worse than this is no better than not at all.
const HARDLY_KNOWN: f64 = 3.0;
/// Another answer that is nearer than this (milliseconds) is the same.
const SAME: f64 = 0.4;
/// The same as [`KNOWN`] for the time from the first row to the last.
const READOUT_KNOWN: f64 = 2.0;
/// A readout shorter than the first (milliseconds) isn't told apart from
/// none.  Once one is used, only one shorter than the second isn't any more:
/// what is found wavers, and the picture's edges must not.
const LEAST_READOUT: [f64; 2] = [4.0, 2.0];
/// The longest there can be: a picture's time at 30 a second.
const MOST_READOUT: f64 = 33.0;
/// More than this (milliseconds) of the readout left to find, and all is
/// looked for anew from there.
const LEFT: f64 = 1.0;
/// Beginning with a readout takes this many times what it may be off by, and
/// coming closer to it takes the second.
const SURE: [f64; 2] = [3.0, 1.5];
/// From picture to picture the head has to turn by at least this, in
/// radians: about eight degrees a second.
const LEAST_TURN: f32 = 0.003;
/// A turn that differs by more than this from the head's isn't one: something
/// large moved in front of the camera.
const MOST_APART: f32 = 0.1;
/// A head that moves further than this between two pictures, in metres, was
/// moved by its tracking.
const MOST_MOVED: f32 = 0.3;
/// By how much two cameras may see a turn differently, in radians, and as a
/// part of it.
const AGREE: [f32; 2] = [0.004, 0.2];
/// A camera that moved this far between two pictures, in metres, sees things
/// shift about as much as a turn can be off otherwise: such a pair counts
/// half, and one that moved further less.  Near things move otherwise than far
/// ones then, and nobody knows which is which.
const SHIFTS: f32 = 0.008;
/// Pictures further apart than this (nanoseconds) aren't compared.
const PAIR_NS: u64 = 80_000_000;

/// How alike two turns are for every delay, over some pairs of pictures.
#[derive(Clone)]
struct Part {
    seen: f64,
    both: [f64; TRIED],
    head: [f64; TRIED],
    pairs: u32,
    /// How much they count together.
    weight: f64,
}

impl Default for Part {
    fn default() -> Self {
        Self { seen: 0.0, both: [0.0; TRIED], head: [0.0; TRIED], pairs: 0, weight: 0.0 }
    }
}

impl Part {
    /// The pictures show the turn `seen`; the head turned by `head`, for each
    /// delay.  It counts `weight` times.
    fn add(&mut self, seen: Vec3, head: &[Vec3; TRIED], weight: f64) {
        self.pairs += 1;
        self.weight += weight;
        self.seen += weight * f64::from(seen.length_squared());
        for (i, head) in head.iter().enumerate() {
            self.both[i] += weight * f64::from(seen.dot(*head));
            self.head[i] += weight * f64::from(head.length_squared());
        }
    }

    /// Count another part so many times.
    fn count(&mut self, other: &Self, times: f64) {
        self.seen += other.seen * times;
        for i in 0..TRIED {
            self.both[i] += other.both[i] * times;
            self.head[i] += other.head[i] * times;
        }
    }

    /// How much larger the turns in the pictures are than the head's with this
    /// delay: hardly, or it isn't the right one.
    fn times(&self, i: usize) -> f64 {
        (self.both[i] / self.head[i].max(1e-30)).clamp(1.0 - LARGER, 1.0 + LARGER)
    }

    /// What of the turns in the pictures the head's, so many times as large,
    /// don't explain.
    fn apart(&self, i: usize, times: f64) -> f64 {
        self.seen - 2.0 * times * self.both[i] + times * times * self.head[i]
    }

    /// The delay (in steps) at which they are most alike.
    fn peak(&self) -> Option<f64> {
        let apart = |i: usize| self.apart(i, self.times(i));
        let top = (0..TRIED).min_by(|a, b| apart(*a).total_cmp(&apart(*b)))?;
        // At an edge the real one may be beyond it.
        if top < PEAK || top + PEAK >= TRIED {
            return None;
        }
        let (before, at, after) = (apart(top - PEAK), apart(top), apart(top + PEAK));
        // How quickly they get less alike beside the peak.  A head that turns
        // evenly has no peak, and tells nothing.
        let bend = before + after - 2.0 * at;
        if at > UNLIKE * self.seen || bend <= 1e-12 {
            return None;
        }
        let width = PEAK as f64;
        Some(top as f64 + ((before - after) / (2.0 * bend) * width).clamp(-width, width))
    }

    /// How badly the pictures fit the head for each pair, if the delay is that
    /// (in steps) and they show turns as large as `times` the head's.
    fn unfit(&self, delay: usize, times: f64) -> f64 {
        self.apart(delay, times).max(0.0) / self.weight.max(1e-9)
    }
}

/// The last parts, oldest first, and the one that isn't complete yet.
#[derive(Default)]
struct Alike {
    parts: VecDeque<Part>,
    next: Part,
}

impl Alike {
    /// Add a pair of pictures.  Returns whether that completes a part.
    fn add(&mut self, seen: Vec3, head: &[Vec3; TRIED], weight: f64) -> bool {
        self.next.add(seen, head, weight);
        if self.next.pairs < PAIRS {
            return false;
        }
        if self.parts.len() == PARTS {
            self.parts.pop_front();
        }
        self.parts.push_back(std::mem::take(&mut self.next));
        true
    }

    /// The delay at which they are most alike, and how well that is known,
    /// both in milliseconds.
    fn best(&self) -> Option<(f64, f64)> {
        if self.parts.len() < FEWEST {
            return None;
        }
        let mut all = Part::default();
        self.parts.iter().for_each(|part| all.count(part, 1.0));
        let near = all.peak()?.round() as usize;
        let times = all.times(near);
        // Parts that fit worse than usual count less.
        let unfit: Vec<f64> = self.parts.iter().map(|part| part.unfit(near, times)).collect();
        let mut sorted = unfit.clone();
        let middle = sorted.len() / 2;
        let usual = sorted.select_nth_unstable_by(middle, f64::total_cmp).1.max(1e-12);
        let counts: Vec<f64> = unfit.iter().map(|unfit| (usual / unfit.max(1e-30)).min(1.0)).collect();
        let mut all = Part::default();
        self.parts.iter().zip(&counts).for_each(|(part, count)| all.count(part, *count));
        let best = all.peak()?;
        // Leave out one after the other.
        let (mut sum, mut squares) = (0.0, 0.0);
        for (part, count) in self.parts.iter().zip(&counts) {
            let mut others = all.clone();
            others.count(part, -count);
            let off = others.peak()? - best;
            sum += off;
            squares += off * off;
        }
        let parts = self.parts.len() as f64;
        let known = ((parts - 1.0) / parts * (squares - sum * sum / parts).max(0.0)).sqrt();
        // Few parts also say little about how well they agree.
        Some((best * STEP, (known * STEP * (1.0 + FEWEST as f64 / parts)).max(BEST_KNOWN)))
    }
}

/// The picture before, as each camera sent it.
struct Before {
    greys: Vec<Grey>,
    came_ns: u64,
}

/// What the pictures have told so far, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Told {
    /// From the middle of taking a picture to its arrival.
    pub delay: f64,
    /// From the first row to the last, 0 if that is too short to be told.
    pub readout: f64,
    /// The pictures have told the delay; it isn't only supposed.
    pub found: bool,
}

/// See the module.
pub(super) struct DelayFinder {
    told: Told,
    /// What was supposed at first, and by how much that may be off.
    start: (f64, f64),
    /// The delay and the readout with which the pictures are compared now.
    supposed: (f64, f64),
    /// One for each camera.
    sights: Vec<Sight>,
    before: Option<Before>,
    whole: Alike,
    upper: Alike,
    lower: Alike,
}

/// What a picture is compared with.
pub(super) struct Picture<'a> {
    pub size: [u32; 2],
    pub rgba: &'a [u8],
    /// The cameras that took it.
    pub info: &'a CameraInfo,
    /// How near what they see usually is, as one over metres, if known.
    pub near: Option<f32>,
    /// When it came, on an even clock.
    pub came_ns: u64,
}

impl DelayFinder {
    /// Begin with a delay that may be off by `off`, and a readout, all in
    /// milliseconds.
    pub fn new(delay: f64, off: f64, readout: f64) -> Self {
        let (delay, readout) = (delay.clamp(0.0, LONGEST), readout.clamp(-MOST_READOUT, MOST_READOUT));
        // One that is long enough was used the last time.
        let used = if readout.abs() >= LEAST_READOUT[1] { readout } else { 0.0 };
        Self {
            told: Told { delay, readout: used, found: false },
            start: (delay, off.max(BEST_KNOWN)),
            supposed: (delay, readout),
            sights: Vec::new(),
            before: None,
            whole: Alike::default(),
            upper: Alike::default(),
            lower: Alike::default(),
        }
    }

    /// What is known by now.
    pub fn told(&self) -> Told {
        self.told
    }

    /// The pictures that come next have nothing to do with the last ones.
    pub fn interrupted(&mut self) {
        self.before = None;
    }

    /// Learn from another picture.  `head`: where the head was at a moment.
    pub fn look(&mut self, picture: &Picture<'_>, head: impl Fn(u64) -> Option<Pose>) {
        let at = |ns: u64, early: f64| head(ns.saturating_add_signed((early * -1e6) as i64));
        // How the head turned between two moments, as itself sees it.
        let turned = |early: f64, from_ns: u64, to_ns: u64| {
            Some((at(to_ns, early)?.orientation.inverse() * at(from_ns, early)?.orientation).normalize())
        };
        // Whether the head turns: over the last picture's time, wherever the
        // last picture is.
        let about = turned(self.supposed.0, picture.came_ns.saturating_sub(20_000_000), picture.came_ns);
        if about.is_none_or(|turn| angle(turn) < LEAST_TURN) {
            self.before = None;
            return;
        }
        self.look_through(picture);
        if self.sights.is_empty() {
            return;
        }
        let greys = self.sights.iter().map(|sight| sight.small(picture.rgba, picture.size[0] as usize)).collect();
        let now = Before { greys, came_ns: picture.came_ns };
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
        let (Some(from), Some(to)) = (at(before.came_ns, delay), at(now.came_ns, delay)) else { return };
        let ways = [None, Some(0.0..0.5), Some(0.5..1.0)];
        let mut seen: [Vec<Vec3>; 3] = Default::default();
        let mut weight = 1.0f64;
        for (camera, sight) in self.sights.iter().enumerate() {
            let Some(to_head) = picture.info.to_head[camera].or((self.sights.len() == 1).then_some(glam::Affine3A::IDENTITY)) else { return };
            let (_, aligned, place) = to_head.to_scale_rotation_translation();
            let on_camera = |turn: Quat| aligned.inverse() * turn * aligned;
            // How the camera moved meanwhile, as it saw it before.
            let place = |head: &Pose| head.position + head.orientation * place;
            let moved = (from.orientation * aligned).inverse() * (place(&to) - place(&from));
            if !moved.is_finite() || moved.length() > MOST_MOVED {
                return;
            }
            weight = weight.min(1.0 / (1.0 + f64::from((moved.length() / SHIFTS).powi(2))));
            let mut whole: Option<Turned> = None;
            for (rows, seen) in ways.iter().zip(&mut seen) {
                let guess = [first, last].map(on_camera);
                let rows = rows.clone().unwrap_or(0.0..1.0);
                let turned = sight
                    .turn(&before.greys[camera], &now.greys[camera], guess, moved, rows, picture.near, whole)
                    .filter(|turned| angle(turned.otherwise) < MOST_APART);
                let Some(turned) = turned else {
                    if whole.is_none() {
                        break;
                    }
                    continue;
                };
                whole = whole.or(Some(turned));
                seen.push(aligned * short(on_camera(middle) * turned.otherwise));
            }
        }
        let mut complete = false;
        for (seen, alike) in seen.iter().zip([&mut self.whole, &mut self.upper, &mut self.lower]) {
            let Some(seen) = agreed(seen) else { continue };
            complete |= alike.add(seen, &heads, weight);
        }
        if complete {
            self.conclude();
        }
    }

    /// Make ready for the pictures of these cameras.
    fn look_through(&mut self, picture: &Picture<'_>) {
        let (info, size) = (picture.info, picture.size);
        let cameras = || (0..info.layout.cameras()).map_while(|camera| Some((info.lens[camera]?, info.layout.part(camera))));
        let fit = self.sights.len() == cameras().count() && self.sights.iter().zip(cameras()).all(|(sight, (lens, part))| sight.fits(&lens, size, part));
        if !fit {
            self.sights = cameras().map(|(lens, part)| Sight::new(lens, size, part)).collect::<Option<_>>().unwrap_or_default();
            self.before = None;
        }
    }

    /// Use what is known by now.
    fn conclude(&mut self) {
        if let Some((delay, known)) = self.whole.best().filter(|(_, known)| *known < HARDLY_KNOWN) {
            // Together with what was supposed before, each for what it is
            // worth.
            let (start, off) = self.start;
            // What is far from that shows that it was worth less.
            let off = off.max((delay - start).abs() / 2.0);
            let (new, old) = (1.0 / (known * known), 1.0 / (off * off));
            let delay = (delay * new + start * old) / (new + old);
            self.supposed.0 = delay;
            self.told.found |= known < KNOWN;
            if (delay - self.told.delay).abs() > SAME.max(known * 0.7) {
                self.told.delay = delay;
            }
        }
        if let (Some((upper, upper_known)), Some((lower, lower_known))) = (self.upper.best(), self.lower.best()) {
            // The middles of the halves are half a picture apart.
            let known = 2.0 * upper_known.hypot(lower_known);
            let more = 2.0 * (upper - lower);
            if known < READOUT_KNOWN && more.abs() > LEFT.max(known * SURE[usize::from(self.supposed.1 != 0.0)]) {
                self.supposed.1 = (self.supposed.1 + more).clamp(-MOST_READOUT, MOST_READOUT);
                // What was seen was compared with another one.
                self.start = (self.supposed.0, HARDLY_KNOWN);
                (self.whole, self.upper, self.lower) = Default::default();
            }
        }
        let used = self.told.readout != 0.0;
        self.told.readout = if self.supposed.1.abs() >= LEAST_READOUT[usize::from(used)] { self.supposed.1 } else { 0.0 };
    }
}

/// The turn that all cameras saw, if they saw the same.
fn agreed(seen: &[Vec3]) -> Option<Vec3> {
    match seen {
        [one] => Some(*one),
        [one, other] => {
            let both = (*one + *other) / 2.0;
            ((*one - *other).length() < AGREE[0] + AGREE[1] * both.length()).then_some(both)
        }
        _ => None,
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
