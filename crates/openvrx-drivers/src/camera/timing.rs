//! When a picture was taken, and where the head was then.
//!
//! The room stands still in a picture that is shown where the head was when
//! it was taken.  Drivers that know the moment say it.  For the others it is
//! an even clock through the arrivals ([`ArrivalClock`]) minus the time a
//! picture is on its way, which the pictures themselves tell while the head
//! turns ([`DelayFinder`]).  What was found is kept for the next time
//! ([`Learned`]).
//!
//! Some drivers file a time that isn't that of taking the picture: Oasis
//! writes down when it hands the picture over.  A time only a few
//! milliseconds before the arrival is taken for such a one, and what any
//! driver says is compared with the pictures all the same.
//!
//! Every half minute the log says what came of it, so that one run on a real
//! headset is enough to see where the time goes.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use glam::Affine3A;
use openvrx_core::camera::{CameraFeed, CameraFrame, CameraInfo};
use openvrx_core::pose::Pose;
use openvrx_core::time::{performance_counter_to_ns, shared_now_ns};

use super::clock::ArrivalClock;
use super::delay::{DelayFinder, Picture};

/// A driver's moment counts if it is at most this long before the picture's
/// arrival, in nanoseconds.
const PLAUSIBLE_NS: u64 = 300_000_000;
/// No camera has a picture ready this soon (nanoseconds) after taking it: a
/// moment nearer to the arrival is when the driver handed it over.  Once
/// that was so, only a moment further away than the second is another.
const HANDED_OVER_NS: [u64; 2] = [8_000_000, 12_000_000];
/// So many pictures decide what a driver's moments are.
const JUDGED: usize = 15;
/// The pictures are compared with a driver's moments as if they were this
/// many milliseconds on their way, so that moments that are too early show
/// just as well.
const SUPPOSED: f64 = 40.0;
/// A driver whose moments the pictures contradict by more than this
/// (milliseconds) isn't believed.
const CONTRADICTED: f64 = 5.0;
/// A delay that changed by less than this (milliseconds) isn't kept anew.
const SAME: f64 = 0.5;
/// How often the log tells how it goes.
const TOLD: Duration = Duration::from_secs(30);

/// Where the moments come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The driver says them.
    Driver,
    /// An even clock through the moments at which the driver handed the
    /// pictures over.
    HandOvers,
    /// An even clock through the arrivals.
    Clock,
    /// The arrivals as they are, until or because there is no even clock.
    Arrivals,
}

/// What a driver files as the time of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filed {
    /// When it was taken.
    Taken,
    /// When it was handed over, or another moment after that.
    HandedOver,
    /// Nothing that helps.
    Nonsense,
}

/// What the pictures of a camera told about it, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Learned {
    /// From the middle of taking a picture to its arrival.
    pub delay: f64,
    /// From its first row to its last.
    pub readout: f64,
}

/// Keeps what was learned about a camera for the next time.
pub(crate) type Keep = Box<dyn Fn(Learned) + Send>;

/// When a picture was taken, and when it came by the clock that was used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Taken {
    /// The middle of its exposure and of its rows, on the shared clock.
    pub ns: u64,
    came_ns: u64,
}

/// For the log: numbers since it was written last.
#[derive(Default)]
struct Told {
    /// Milliseconds each picture came after its even moment.
    late: Vec<f32>,
    /// Milliseconds from a picture's arrival until it could be shown.
    prepared: Vec<f32>,
    /// Milliseconds it took to learn from a picture.
    learned: Vec<f32>,
    /// Pictures for whose moment the head's pose isn't known.
    without_head: u32,
    /// Pictures that count as they came.
    uneven: u32,
    /// The longest time between two pictures, in nanoseconds.
    longest_gap_ns: u64,
}

/// See the module.
pub(super) struct Timing {
    clock: ArrivalClock,
    finder: DelayFinder,
    /// The same with the moments a driver says, while they count.
    check: DelayFinder,
    source: Option<Source>,
    filed: Filed,
    /// How long before the arrivals the driver's last moments were, in
    /// nanoseconds.
    before: VecDeque<u64>,
    /// A driver's moment that can't be was complained about.
    complained: bool,
    /// When the last picture arrived.
    last_ns: Option<u64>,
    keep: Option<Keep>,
    kept: Option<Learned>,
    told: Told,
    since: Instant,
}

impl Timing {
    /// For a camera of which this is supposed.  What its pictures tell goes
    /// to `keep`.
    pub fn new(supposed: Learned, keep: Option<Keep>) -> Self {
        Self {
            clock: ArrivalClock::default(),
            finder: DelayFinder::new(supposed.delay, supposed.readout),
            check: DelayFinder::new(SUPPOSED, 0.0),
            source: None,
            filed: Filed::Taken,
            before: VecDeque::new(),
            complained: false,
            last_ns: None,
            keep,
            kept: Some(supposed),
            told: Told::default(),
            since: Instant::now(),
        }
    }

    /// The camera starts.  What was learned about it still holds.
    pub fn restart(&mut self) {
        self.clock = ArrivalClock::default();
        self.finder.interrupted();
        self.check.interrupted();
        self.before.clear();
        (self.source, self.last_ns, self.told, self.since) = (None, None, Told::default(), Instant::now());
    }

    /// When the picture that came at `came_ns` was taken.  `ticks`: what the
    /// driver says about that, as a count of the performance counter.
    pub fn taken(&mut self, came_ns: u64, ticks: Option<i64>) -> Taken {
        let gap_ns = came_ns.saturating_sub(self.last_ns.replace(came_ns).unwrap_or(came_ns));
        self.told.longest_gap_ns = self.told.longest_gap_ns.max(gap_ns);
        let said = ticks.filter(|ticks| *ticks > 0).map(performance_counter_to_ns);
        let possible = said.filter(|ns| *ns <= came_ns && came_ns - ns <= PLAUSIBLE_NS);
        if let (Some(ns), None, false) = (said, possible, self.complained) {
            self.complained = true;
            let ahead_ms = (ns as f64 - came_ns as f64) / 1e6;
            tracing::warn!(ahead_ms, "the driver says a picture was taken when it can't have been; its arrival counts instead");
        }
        if let Some(ns) = possible {
            self.judge(came_ns - ns);
        }
        let handed_over = possible.filter(|_| self.filed == Filed::HandedOver);
        let came_ns = handed_over.unwrap_or(came_ns);
        let even = self.clock.arrived(came_ns);
        self.told.uneven += u32::from(even.is_none());
        self.told.late.push((came_ns as f64 - even.unwrap_or(came_ns) as f64) as f32 / 1e6);
        if let Some(ns) = possible.filter(|_| self.filed == Filed::Taken) {
            self.switch(Source::Driver);
            return Taken { ns, came_ns: ns + (SUPPOSED * 1e6) as u64 };
        }
        self.switch(match (even, handed_over) {
            // One picture that doesn't fit an even clock changes nothing.
            (None, _) if self.clock.rhythm().is_none() => Source::Arrivals,
            (_, None) => Source::Clock,
            (_, Some(_)) => Source::HandOvers,
        });
        let came_ns = even.unwrap_or(came_ns);
        Taken { ns: came_ns.saturating_sub((self.finder.now().0 * 1e6) as u64), came_ns }
    }

    /// Find out whether a driver's moments are those of taking the pictures.
    /// `before_ns`: how long before its arrival the last one was.
    fn judge(&mut self, before_ns: u64) {
        if self.before.len() == JUDGED {
            self.before.pop_front();
        }
        self.before.push_back(before_ns);
        let mut sorted: Vec<u64> = self.before.iter().copied().collect();
        sorted.sort_unstable();
        let usual_ns = sorted[sorted.len() / 2];
        let now = match self.filed {
            Filed::Taken if usual_ns < HANDED_OVER_NS[0] => Filed::HandedOver,
            // Not on the word of the first: that one may have waited.
            Filed::HandedOver if usual_ns > HANDED_OVER_NS[1] && sorted.len() == JUDGED && !self.check.found() => Filed::Taken,
            same => same,
        };
        if now != self.filed {
            self.filed = now;
            let before_ms = usual_ns as f64 / 1e6;
            tracing::info!(before_ms, "the times the driver files are {}", if now == Filed::Taken {
                "those at which the pictures were taken"
            } else {
                "too near to the arrivals to be those of taking the pictures; they count as arrivals"
            });
        }
    }

    /// The pictures tell the delay from the driver's moments: whether these
    /// are right.
    fn compare(&mut self) {
        let off = self.check.now().0 - SUPPOSED;
        if !self.check.found() || off.abs() <= CONTRADICTED {
            return;
        }
        tracing::warn!(off_ms = off, "the pictures contradict what the driver says about when they were taken; what they tell counts");
        if off > 0.0 {
            // The moments are even, only late.
            self.filed = Filed::HandedOver;
            self.finder = DelayFinder::new(off, 0.0);
        } else {
            self.filed = Filed::Nonsense;
        }
    }

    fn switch(&mut self, source: Source) {
        if self.source.replace(source) != Some(source) {
            let (delay_ms, found) = (self.finder.now().0, self.finder.found());
            match source {
                Source::Driver => tracing::info!("the driver says when the camera's pictures were taken"),
                Source::HandOvers => tracing::info!(delay_ms, found, "the camera's pictures are timed by when the driver handed them over"),
                Source::Clock => tracing::info!(delay_ms, found, "the camera's pictures are timed by an even clock through their arrivals"),
                Source::Arrivals => tracing::info!(delay_ms, found, "the camera's pictures are timed by their arrivals"),
            }
        }
    }

    /// Where the head was at the first and the last row of a picture.
    pub fn heads(&mut self, taken: Taken, feed: &CameraFeed) -> Option<[Pose; 2]> {
        // The driver's moment comes without a word about the rows.
        let readout = if self.source == Some(Source::Driver) { 0.0 } else { self.finder.now().1 };
        let half = (readout * 0.5e6) as i64;
        let heads = [-half, half].map(|early| feed.head_at(taken.ns.saturating_add_signed(early)));
        let heads = heads[0].zip(heads[1]).map(|(first, last)| [first, last]);
        self.told.without_head += u32::from(heads.is_none());
        heads
    }

    /// Learn from a picture that is already on its way to the user.
    pub fn learn(&mut self, taken: Taken, frame: &CameraFrame, info: &CameraInfo, feed: &CameraFeed) {
        let start_ns = shared_now_ns();
        self.told.prepared.push(start_ns.saturating_sub(frame.received_ns) as f32 / 1e6);
        // One camera tells it for both: they are in the same picture.
        let Some(lens) = info.lens[0] else { return };
        let to_head = info.to_head[0].unwrap_or(Affine3A::IDENTITY);
        let by_driver = self.source == Some(Source::Driver);
        let finder = if by_driver { &mut self.check } else { &mut self.finder };
        let found = finder.found();
        let picture =
            Picture { size: frame.size, rgba: &frame.rgba, part: info.layout.part(0), lens, to_head, came_ns: taken.came_ns };
        finder.look(&picture, |at_ns| feed.head_at(at_ns));
        self.told.learned.push(shared_now_ns().saturating_sub(start_ns) as f32 / 1e6);
        if by_driver {
            self.compare();
        } else if !found && self.finder.found() {
            tracing::info!("the pictures tell how long they are on their way; the delay follows that from now on");
        }
    }

    /// Keep what the pictures told, if that is new.
    fn keep(&mut self) {
        let (delay, readout) = self.finder.now();
        let new = |kept: Learned| (kept.delay - delay).abs() > SAME || (kept.readout - readout).abs() > SAME;
        if let Some(keep) = self.keep.as_ref().filter(|_| self.finder.found() && self.kept.is_none_or(new)) {
            let learned = Learned { delay, readout };
            keep(learned);
            self.kept = Some(learned);
        }
    }

    /// Write how it goes to the log, now and then.
    pub fn tell(&mut self, feed: &CameraFeed) {
        if self.since.elapsed() < TOLD {
            return;
        }
        self.report(feed);
    }

    /// Write how it went since the last time to the log.
    pub fn report(&mut self, feed: &CameraFeed) {
        self.since = Instant::now();
        self.keep();
        let mut told = std::mem::take(&mut self.told);
        let mut to_light = feed.take_lit();
        let pictures = told.late.len();
        if pictures == 0 {
            return;
        }
        let (delay_ms, readout_ms) = self.finder.now();
        let period_ms = self.clock.rhythm().map(|(period, _)| period / 1e6);
        tracing::info!(
            pictures,
            shown = to_light.len(),
            moments_from = ?self.source,
            period_ms,
            longest_gap_ms = told.longest_gap_ns as f64 / 1e6,
            rhythm_jumps = self.clock.jumps(),
            as_they_came = told.uneven,
            arrivals_late_ms = %spread(&mut told.late),
            delay_ms,
            delay_found = self.finder.found(),
            readout_ms,
            driver_off_ms = self.check.found().then(|| self.check.now().0 - SUPPOSED),
            prepared_ms = %spread(&mut told.prepared),
            learning_ms = %spread(&mut told.learned),
            taken_to_light_ms = %spread(&mut to_light),
            without_head = told.without_head,
            "the camera's timing"
        );
    }
}

/// The middle and the outer ones of some numbers, for the log.
fn spread(values: &mut [f32]) -> String {
    if values.is_empty() {
        return "none".into();
    }
    values.sort_unstable_by(f32::total_cmp);
    let at = |part: f32| values[((values.len() - 1) as f32 * part).round() as usize];
    format!("{:.1} (5 % below {:.1}, 5 % above {:.1}, most {:.1})", at(0.5), at(0.05), at(0.95), at(1.0))
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use glam::{Quat, Vec3};
    use openvrx_core::camera::{Bend, FrameLayout, Lens, StreamRequest};

    use super::super::clock::tests::Dice;
    use super::*;

    const S: u64 = 1_000_000_000;
    const START: u64 = 100 * S;

    /// A head that looks around, now quicker, now slower: up to about 120
    /// degrees a second.
    fn head(at_ns: u64) -> Quat {
        let t = (at_ns - START) as f32 / 1e9;
        let yaw = 0.35 * (TAU * 0.5 * t).sin() + 0.12 * (TAU * 1.3 * t + 1.0).sin();
        let pitch = 0.12 * (TAU * 0.8 * t).sin();
        Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch - 0.1)
    }

    fn pose(at_ns: u64) -> Pose {
        let (before, after) = (head(at_ns.saturating_sub(500_000).max(START)), head(at_ns + 500_000));
        let spin = (after * before.inverse()).to_scaled_axis() * 1000.0;
        Pose { orientation: head(at_ns), angular_velocity: spin, position: place(at_ns), ..Pose::identity_valid() }
    }

    /// Where that head is: on a neck, and swaying with up to 0.45 metres a
    /// second.
    fn place(at_ns: u64) -> Vec3 {
        let t = (at_ns - START) as f32 / 1e9;
        let step = Vec3::new(0.35 * (TAU * 0.2 * t).sin(), 0.01 * (TAU * 1.8 * t).sin(), 0.25 * (TAU * 0.13 * t).cos());
        Vec3::new(0.0, 1.5, 0.0) + step + head(at_ns) * Vec3::new(0.0, 0.12, -0.1)
    }

    /// The same in a room of four by four metres, with two controllers that
    /// move in front of the user.
    fn small_room(from: Vec3, d: Vec3, at_ns: u64) -> f32 {
        let t = (at_ns - START) as f32 / 1e9;
        for side in [-1.0f32, 1.0] {
            let to = Vec3::new(side * 0.25 + 0.2 * (TAU * 0.9 * t + side).sin(), 1.35 + 0.2 * (TAU * 0.7 * t).sin(), -0.5) - from;
            let along = to.dot(d);
            if along > 0.0 && (to - d * along).length() < 0.05 {
                return 70.0 + 40.0 * (d.x * 40.0).sin();
            }
        }
        let wall = |from: f32, d: f32, low: f32, high: f32| if d > 0.0 { (high - from) / d } else { (low - from) / d };
        let far = wall(from.x, d.x, -2.0, 2.0).min(wall(from.y, d.y, 0.0, 2.5)).min(wall(from.z, d.z, -2.0, 2.0));
        room((from + d * far) * 0.55)
    }

    /// How bright the room is in a direction: large and small things.
    fn room(d: Vec3) -> f32 {
        let waves = (d.x * 7.0 + d.y * 3.0).sin() + (d.y * 9.0 - d.z * 4.0).sin() + (d.x * 17.0 - d.y * 13.0 + 1.0).sin() * 0.6;
        128.0 + waves * 40.0
    }

    /// A camera like that of a Vive, in a smaller size: 136 by 100 pixels,
    /// of which two by two are the same, to be filmed quickly.
    struct Camera {
        info: CameraInfo,
        size: [u32; 2],
        rays: Vec<Vec3>,
        /// Milliseconds from the first row to the last.
        readout: f64,
        /// It films the small room instead of one that is far away.
        near: bool,
    }

    impl Camera {
        fn new(readout: f64) -> Self {
            let size = [136, 100];
            let lens = Lens::from_pixels([62.2; 2], [66.0, 52.0], size, Bend::Fisheye([0.0; 4])).unwrap();
            let ray = |at: u32| {
                let (x, y) = ((at % 68 * 2 + 1) as f32 - 66.0, 52.0 - (at / 68 * 2 + 1) as f32);
                let angle = x.hypot(y) / 62.2;
                let aside = angle.sin() / x.hypot(y).max(1e-6);
                Vec3::new(x * aside, y * aside, -angle.cos())
            };
            let to_head = Affine3A::from_rotation_translation(Quat::from_rotation_x(-0.44), Vec3::new(0.0, -0.038, -0.074));
            let info = CameraInfo { layout: FrameLayout::Mono, lens: [Some(lens), None], to_head: [Some(to_head), None] };
            Self { info, size, rays: (0..68 * 50).map(ray).collect(), readout, near: false }
        }

        /// The moment a row is taken: 0 is the first, 1 the last.
        fn row_ns(&self, taken_ns: u64, row: f64) -> u64 {
            taken_ns.saturating_add_signed(((row - 0.5) * self.readout * 1e6) as i64)
        }

        fn film(&self, taken_ns: u64, dice: &mut Dice) -> Vec<u8> {
            let (_, to_head, on_head) = self.info.to_head[0].unwrap().to_scale_rotation_translation();
            let mut rgba = Vec::with_capacity(136 * 100 * 4);
            for (y, rays) in self.rays.chunks_exact(68).enumerate() {
                let at_ns = self.row_ns(taken_ns, (y as f64 + 0.5) / 50.0);
                let turn = head(at_ns) * to_head;
                let from = place(at_ns) + head(at_ns) * on_head;
                let start = rgba.len();
                for ray in rays {
                    // The sensor's noise.
                    let light = if self.near { small_room(from, turn * *ray, at_ns) } else { room(turn * *ray) };
                    let light = light + (dice.roll() as f32 - 0.5) * 8.0;
                    let light = light.clamp(0.0, 255.0) as u8;
                    rgba.extend_from_slice(&[light, light, light, 255, light, light, light, 255]);
                }
                rgba.extend_from_within(start..);
            }
            rgba
        }
    }

    /// How far (degrees) the room is from where it belongs in each picture,
    /// at its first and its last row.
    struct Seen {
        now: Vec<f32>,
        /// The way it was done before: the arrival after the colours were
        /// made, a fixed 30 ms, and the poses predicted for each refresh.
        before: Vec<f32>,
        delay: f64,
        readout: f64,
        /// The readout that was used for each picture.
        readouts: Vec<f64>,
        kept: Vec<Learned>,
    }

    /// What the driver files as the time of a picture that was taken and that
    /// came at these moments.
    type Files = fn(u64, u64) -> Option<u64>;

    /// Film the room with a camera whose pictures are `delay` milliseconds on
    /// their way, and more when they are held up.
    fn film(camera: &Camera, delay: f64, start: f64, seconds: u64, files: Files) -> Seen {
        let feed = CameraFeed::default();
        feed.set_allowed(true, StreamRequest::default());
        feed.set_shown(true);
        let (sender, kept) = std::sync::mpsc::channel();
        let keep: Keep = Box::new(move |learned| sender.send(learned).unwrap());
        let (mut timing, mut dice) = (Timing::new(Learned { delay: start, readout: 0.0 }, Some(keep)), Dice(11));
        let (mut now, mut before, mut readouts) = (Vec::new(), Vec::new(), Vec::new());
        let mut reported = START;
        for n in 0..seconds * 60 {
            // Some are left out, as `lighthouse` does.
            if dice.roll() < 0.23 {
                continue;
            }
            let taken_ns = START + S / 2 + n * 16_666_667;
            let came_ns = taken_ns + (delay * 1e6) as u64 + dice.held_up();
            while reported < came_ns {
                feed.head_moved(reported, &pose(reported));
                reported += 2_000_000;
            }
            let rgba = camera.film(taken_ns, &mut dice);
            // Ten million a second is what Windows has everywhere.
            let said = files(taken_ns, came_ns).map(|ns| (ns / 100) as i64);
            let taken = timing.taken(came_ns, said);
            let heads = timing.heads(taken, &feed);
            let frame = CameraFrame { size: camera.size, rgba, sequence: n as u32, received_ns: came_ns, taken_ns: taken.ns, heads };
            timing.learn(taken, &frame, &camera.info, &feed);
            readouts.push(timing.finder.now().1);
            let heads = heads.expect("the head's poses are known");
            let rows = [0.0, 1.0].map(|row| head(camera.row_ns(taken_ns, row)));
            let off = |shown: [Quat; 2]| {
                (0..2).map(|i| apart(shown[i], rows[i])).fold(0.0f32, f32::max)
            };
            now.push(off(heads.map(|head| head.orientation)));
            // The old way: 90 refreshes a second, 11.2 ms ahead.
            let aimed = came_ns + 1_500_000 + (dice.roll() * 1.5e6) as u64 - 30_000_000;
            let refresh = 11_111_111;
            let earlier = aimed - (aimed - START) % refresh;
            let predicted = |lights_ns: u64| pose(lights_ns - 11_200_000).predict(0.0112).orientation;
            let part = (aimed - earlier) as f32 / refresh as f32;
            let old = predicted(earlier).slerp(predicted(earlier + refresh), part);
            before.push(off([old, old]));
        }
        println!("learning from a picture takes {} ms", spread(&mut timing.told.learned));
        timing.report(&feed);
        let (delay, readout) = timing.finder.now();
        Seen { now, before, delay, readout, readouts, kept: kept.try_iter().collect() }
    }

    /// Degrees between two turns, also where a cosine is too coarse.
    fn apart(a: Quat, b: Quat) -> f32 {
        2.0 * (a.inverse() * b).xyz().length().asin().to_degrees()
    }

    /// The average and the 95th of a hundred.
    fn numbers(off: &[f32]) -> (f32, f32) {
        let mut sorted = off.to_vec();
        sorted.sort_unstable_by(f32::total_cmp);
        (off.iter().sum::<f32>() / off.len() as f32, sorted[off.len() * 95 / 100])
    }

    #[test]
    fn the_room_stands_still_while_the_head_turns() {
        // The delay it starts from is wrong by 13 ms.
        let seen = film(&Camera::new(0.0), 43.0, 30.0, 20, |_, _| None);
        let settled = seen.now.len() / 2;
        let (now, before) = (numbers(&seen.now[settled..]), numbers(&seen.before[settled..]));
        println!("degrees off, average and 95 %: before {before:?}, now {now:?}; delay {:.2} ms", seen.delay);
        assert!(before.0 > 0.5, "the test is a hard one: {before:?}");
        assert!(now.1 < 0.1 && now.0 < 0.05, "{now:?}");
        // The next time it begins with that.
        assert_eq!(seen.kept, [Learned { delay: seen.delay, readout: 0.0 }]);
    }

    #[test]
    fn a_small_room_controllers_and_steps_dont_keep_the_delay_from_being_found() {
        let seen = film(&Camera { near: true, ..Camera::new(0.0) }, 55.0, 42.88, 20, |_, _| None);
        let now = numbers(&seen.now[seen.now.len() / 2..]);
        println!("degrees off, average and 95 %: {now:?}; delay {:.2} ms, readout {:.2} ms", seen.delay, seen.readout);
        assert!(now.1 < 0.1 && now.0 < 0.05, "{now:?}");
    }

    /// Whether this PC counts as the made-up numbers do.
    fn counts_as_usual() -> bool {
        let usual = performance_counter_to_ns(10_000_000) == S;
        if !usual {
            eprintln!("this PC counts differently, so the made-up counts would mean nothing");
        }
        usual
    }

    #[test]
    fn a_driver_that_files_another_moment_than_that_of_taking_the_picture_is_found_out() {
        if !counts_as_usual() {
            return;
        }
        let when_handed_over: Files = |_, came_ns| Some(came_ns - 500_000);
        let too_late: Files = |taken_ns, _| Some(taken_ns + 12_000_000);
        let too_early: Files = |taken_ns, _| Some(taken_ns - 12_000_000);
        for (what, files) in [("handed over", when_handed_over), ("too late", too_late), ("too early", too_early)] {
            let seen = film(&Camera::new(0.0), 35.0, 30.0, 20, files);
            let now = numbers(&seen.now[seen.now.len() / 2..]);
            println!("{what}: degrees off, average and 95 %: {now:?}; delay {:.2} ms", seen.delay);
            assert!(now.1 < 0.1 && now.0 < 0.05, "{what}: {now:?}");
        }
    }

    #[test]
    fn a_sensor_that_is_read_row_by_row_is_noticed() {
        let seen = film(&Camera::new(14.0), 43.0, 43.0, 30, |_, _| None);
        let settled = seen.now.len() * 3 / 4;
        let now = numbers(&seen.now[settled..]);
        let before = numbers(&seen.before[settled..]);
        println!("degrees off at the first and last row: before {before:?}, now {now:?}; delay {:.2} ms, readout {:.2} ms", seen.delay, seen.readout);
        assert!((seen.readout - 14.0).abs() < 1.5, "{}", seen.readout);
        assert!(now.1 < 0.12, "{now:?}");
    }

    #[test]
    fn a_short_readout_does_not_make_the_picture_s_edges_tremble() {
        for readout in [3.0, 4.0] {
            let seen = film(&Camera::new(readout), 43.0, 43.0, 25, |_, _| None);
            let switched = seen.readouts.windows(2).filter(|pair| (pair[0] == 0.0) != (pair[1] == 0.0)).count();
            let most = seen.readouts.windows(2).map(|pair| (pair[0] - pair[1]).abs()).fold(0.0, f64::max);
            println!("readout {readout} ms: used {:.2} ms in the end, switched {switched} times, {most:.2} ms at once", seen.readout);
            assert!(switched <= 2 && most < 0.3, "{readout} ms: {switched} times, {most} ms at once");
        }
    }

    #[test]
    fn what_the_driver_says_counts_and_nothing_is_guessed() {
        if !counts_as_usual() {
            return;
        }
        let seen = film(&Camera::new(0.0), 43.0, 30.0, 10, |taken_ns, _| Some(taken_ns));
        assert!(numbers(&seen.now).1 < 0.01, "{:?}", numbers(&seen.now));
        assert_eq!((seen.delay, seen.kept.len()), (30.0, 0), "nothing is learned");
        // A moment after the arrival, or long before it, can't be.
        let mut timing = Timing::new(Learned { delay: 30.0, readout: 0.0 }, None);
        let came_ns = 50 * S;
        for ticks in [510_000_000, 400_000_000, 0, -5] {
            assert_eq!(timing.taken(came_ns, Some(ticks)).ns, came_ns - 30_000_000, "{ticks}");
        }
    }

    #[test]
    fn a_head_at_rest_or_a_blank_wall_teaches_nothing() {
        let feed = CameraFeed::default();
        feed.set_allowed(true, StreamRequest::default());
        feed.set_shown(true);
        let camera = Camera::new(0.0);
        let mut dice = Dice(5);
        for turning in [false, true] {
            let mut timing = Timing::new(Learned { delay: 30.0, readout: 0.0 }, None);
            for n in 0..300u64 {
                let came_ns = START + S + n * 20_000_000;
                for step in 0..20 {
                    let at = came_ns - 20_000_000 + step * 1_000_000;
                    feed.head_moved(at, &if turning { pose(at) } else { Pose::identity_valid() });
                }
                let rgba = (0..136 * 100).flat_map(|_| [120, 120 + (dice.roll() * 8.0) as u8, 120, 255]).collect();
                let taken = timing.taken(came_ns, None);
                let frame =
                    CameraFrame { size: camera.size, rgba, sequence: 0, received_ns: came_ns, taken_ns: taken.ns, heads: None };
                timing.learn(taken, &frame, &camera.info, &feed);
            }
            assert_eq!((timing.finder.now(), timing.finder.found()), ((30.0, 0.0), false), "turning {turning}");
        }
    }
}
