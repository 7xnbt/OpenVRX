//! Learns from the camera's pictures, on a thread that may take its time.
//!
//! How long the pictures are on their way ([`DelayFinder`]) and how far away
//! things are ([`Ranger`]) takes some milliseconds of work for a picture.
//! Nobody waits for that: the thread runs with low priority, gets a copy of
//! what it needs, and holds no lock that others want.  When it doesn't keep
//! up, pictures are left out, and what is known stays.

use std::sync::mpsc::{channel, sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::Instant;

use openvrx_core::camera::{CameraFrame, CameraInfo, HeadPath};

use super::delay::{DelayFinder, Picture, Told};
use super::distance::{Ground, Near, Ranger};

/// The pictures are compared with a driver's moments as if they were this
/// many milliseconds on their way, so that moments that are too early show
/// just as well.
pub(super) const SUPPOSED: f64 = 40.0;
/// By how much a delay (milliseconds) nobody has measured may be off, and one
/// that follows from what a driver says wrongly.
pub(crate) const GUESSED_OFF: f64 = 15.0;
const FOLLOWS_OFF: f64 = 2.0;
/// A driver whose moments the pictures contradict by more than this
/// (milliseconds) isn't believed.
pub(super) const CONTRADICTED: f64 = 5.0;
/// How often it looks how far away things are, in nanoseconds.
const LOOKS_NS: u64 = 500_000_000;
/// So many pictures wait at most.
const WAITING: usize = 4;

/// A picture to learn from.
pub(super) struct Lesson {
    pub frame: Arc<CameraFrame>,
    pub info: CameraInfo,
    /// When it came, by the clock that is used.
    pub came_ns: u64,
    /// That follows from when the driver says it was taken.
    pub by_driver: bool,
    /// It is the first of a stream and has nothing to do with the last one.
    pub anew: bool,
    /// Pictures between the last one and this were left out.
    pub gap: bool,
    /// Where the floor was when it was taken, if that is known.
    pub ground: Option<Ground>,
    /// Where the head was since a while before the last picture was taken.
    pub path: HeadPath,
}

/// What was learned by now.
#[derive(Debug, Clone, Copy)]
pub(super) struct Learnt {
    /// How long pictures are on their way.
    pub told: Told,
    /// By how many milliseconds the driver's moments are too late, once the
    /// pictures have told that.
    pub driver_off: Option<f64>,
    /// How near the walls and most things are, if it looked just now.
    pub near: Option<Option<f32>>,
    /// Milliseconds of work.
    pub took_ms: f32,
}

/// Does the learning.
pub(super) struct Student {
    finder: DelayFinder,
    /// The same with the moments a driver says, while they count.
    check: DelayFinder,
    ranger: Option<Ranger>,
    /// These cameras don't tell distances.
    without_ranger: Option<(CameraInfo, [u32; 2])>,
    looked_ns: Option<u64>,
    /// How often it looks for that.
    pub looks_ns: u64,
    /// How near what the cameras see was then.
    near: Option<f32>,
}

impl Student {
    /// Begin with a delay that may be off by `off`, and a readout, in
    /// milliseconds.
    pub fn new(delay: f64, off: f64, readout: f64) -> Self {
        Self {
            finder: DelayFinder::new(delay, off, readout),
            check: DelayFinder::new(SUPPOSED, GUESSED_OFF, 0.0),
            ranger: None,
            without_ranger: None,
            looked_ns: None,
            looks_ns: LOOKS_NS,
            near: None,
        }
    }

    pub fn learn(&mut self, lesson: &Lesson) -> Learnt {
        let start = Instant::now();
        if lesson.anew || lesson.gap {
            self.finder.interrupted();
            self.check.interrupted();
        }
        // Not after a gap: looking takes longest, and on a busy PC it would
        // make the next gap itself.
        if lesson.anew {
            (self.looked_ns, self.near) = (None, None);
        }
        let (frame, info) = (&lesson.frame, &lesson.info);
        let due = self.looked_ns.is_none_or(|last| frame.received_ns.saturating_sub(last) >= self.looks_ns);
        let near = due.then(|| {
            self.looked_ns = Some(frame.received_ns);
            let Near { seen, walls } = self.ranger(info, frame.size).map(|ranger| ranger.look(&frame.rgba, lesson.ground)).unwrap_or_default();
            self.near = seen;
            walls
        });
        let picture = Picture { size: frame.size, rgba: &frame.rgba, info, near: self.near, came_ns: lesson.came_ns };
        let finder = if lesson.by_driver { &mut self.check } else { &mut self.finder };
        finder.look(&picture, |at_ns| lesson.path.at(at_ns));
        let checked = self.check.told();
        let driver_off = checked.found.then_some(checked.delay - SUPPOSED);
        if let Some(off) = driver_off.filter(|off| lesson.by_driver && *off > CONTRADICTED) {
            // The moments are even, only late: that is where to begin.
            self.finder = DelayFinder::new(off, FOLLOWS_OFF, 0.0);
        }
        Learnt { told: self.finder.told(), driver_off, near, took_ms: start.elapsed().as_secs_f32() * 1000.0 }
    }

    /// What tells distances from the pictures of these cameras.
    fn ranger(&mut self, info: &CameraInfo, size: [u32; 2]) -> Option<&Ranger> {
        if self.without_ranger.as_ref().is_some_and(|(other, of)| other == info && *of == size) {
            return None;
        }
        if self.ranger.as_ref().is_none_or(|ranger| !ranger.fits(info, size)) {
            self.ranger = Ranger::new(info, size);
            self.without_ranger = self.ranger.is_none().then(|| (info.clone(), size));
        }
        self.ranger.as_ref()
    }
}

/// The thread.
pub(super) struct Study {
    lessons: SyncSender<Lesson>,
    learnt: Receiver<Learnt>,
    /// Pictures were left out since the last one that was given, and one of
    /// them was the first of a stream.
    left_out: bool,
    anew: bool,
    /// The thread has ended, and that was said.
    gone: bool,
}

impl Study {
    /// `calm`: what the thread does about its priority.  It ends on its own
    /// soon after this is dropped.
    pub fn start(mut student: Student, calm: impl FnOnce() + Send + 'static) -> std::io::Result<Self> {
        let (lessons, given) = sync_channel::<Lesson>(WAITING);
        let (tell, learnt) = channel();
        std::thread::Builder::new().name("openvrx-camera-study".into()).spawn(move || {
            calm();
            for lesson in given {
                if tell.send(student.learn(&lesson)).is_err() {
                    return;
                }
            }
        })?;
        Ok(Self { lessons, learnt, left_out: false, anew: false, gone: false })
    }

    /// Learn from this picture too, if there is time.
    pub fn give(&mut self, mut lesson: Lesson) {
        lesson.gap |= self.left_out;
        lesson.anew |= self.anew;
        match self.lessons.try_send(lesson) {
            Ok(()) => (self.left_out, self.anew) = (false, false),
            Err(TrySendError::Full(lesson)) => (self.left_out, self.anew) = (true, lesson.anew),
            Err(TrySendError::Disconnected(_)) if !self.gone => {
                self.gone = true;
                tracing::error!("nothing more is learned from the camera's pictures: the thread for that has ended");
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    /// What was learned from the next picture, if it is done.
    pub fn next(&self) -> Option<Learnt> {
        self.learnt.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use openvrx_core::pose::Pose;

    use super::super::clock::tests::Dice;
    use super::super::room::{Pair, Room, START};
    use super::*;

    #[test]
    fn a_picture_that_was_left_out_doesnt_make_it_look_for_the_distance_again() {
        let (pair, room) = (Pair::new(8, 1), Room { smooth: true, ..Room::new() });
        let head = Pose { position: glam::Vec3::Y * 1.6, ..Pose::identity_valid() };
        let rgba = pair.film(&room, &head, &mut Dice(1));
        let lesson = |n: u64, anew| {
            let received_ns = START + n * 33_000_000;
            let frame = CameraFrame { size: pair.size, rgba: rgba.clone(), sequence: 0, received_ns, taken_ns: received_ns, heads: None, distance: None };
            Lesson {
                frame: Arc::new(frame),
                info: pair.info.clone(),
                came_ns: received_ns,
                by_driver: false,
                anew,
                gap: false,
                ground: None,
                path: HeadPath::default(),
            }
        };
        // The thread has to wait, as on a busy PC, until some were left out.
        let (go, wait) = channel::<()>();
        let mut study = Study::start(Student::new(20.0, 5.0, 0.0), move || wait.recv().unwrap_or(())).unwrap();
        (0..WAITING as u64 + 2).for_each(|n| study.give(lesson(n, n == 0)));
        assert!(study.left_out);
        go.send(()).unwrap();
        let looks = |study: &Study| study.learnt.recv_timeout(std::time::Duration::from_secs(60)).expect("it learns").near.is_some();
        let looked: Vec<bool> = (0..WAITING).map(|_| looks(&study)).collect();
        assert_eq!(looked, [true, false, false, false], "once is enough for half a second");
        study.give(lesson(7, false));
        assert!(!study.left_out);
        assert!(!looks(&study), "nor after the gap");
        // Another stream begins: the head may be somewhere else.
        study.give(lesson(8, true));
        assert!(looks(&study));
    }
}
