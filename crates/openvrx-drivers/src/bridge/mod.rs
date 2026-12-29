//! Lines up the room of the base stations with that of a headset that tracks
//! itself, by a lighthouse device that is fixed to the headset.
//!
//! For SteamVR this takes a driver that changes the calls of other drivers.
//! OpenVRX is the host itself: [`Bridge::apply`] stands where a driver's pose
//! becomes the published one, before the tracking filters.  Off, which is the
//! default, it hands the pose back untouched without taking a lock.  On, it
//! takes note of the poses of the headset and the mounted device, and moves
//! those of every device that base stations track: place, rotation and
//! velocities, base stations too.  The headset and the devices of its own
//! driver are never touched.  The arithmetic is in
//! [`openvrx_tracking::bridge`].
//!
//! Base stations are reported once and then never again, and a controller
//! that is laid down may stay silent for long.  So the last pose of each
//! device is kept as its driver sent it, and [`Bridge::look_after`] moves the
//! silent ones along when the rooms shift, and back when it is turned off.
//!
//! How the device is fixed is learnt from the same poses, for as long as this
//! is on.  That is worked out on a thread of its own: it takes too long for a
//! driver to wait.

mod status;
mod view;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use openvrx_core::device::DeviceId;
use openvrx_core::time::Timestamp;
use openvrx_core::Pose;
use openvrx_tracking::bridge::{Fit, Follower, Job, Known, Learner, Lost, Movement, Observed, Outcome, Refusal, Rigid};

pub use self::status::{BridgeCalibration, BridgeDevice, BridgeRefusal, BridgeSettings, BridgeState, BridgeStatus};
use self::view::View;
use crate::driver::Shared;
use crate::status::HostEvent;
use crate::sync::lock;

/// How long what is known about the devices counts.
const LOOK_AGAIN: f64 = 0.1;
/// How often the devices that say nothing are looked after.
const LOOK_AFTER: f64 = 0.1;
/// A device that says nothing for this long is silent.
const SILENT: f64 = 0.2;
/// Silent devices aren't moved for less than this.
const WORTH_RADIANS: f64 = 0.0005;
const WORTH_METRES: f64 = 0.0005;
/// A calibration that got better is reported, so that it is kept, when it
/// changed by more than this, and not more often than that.
const NEWS_METRES: f64 = 0.002;
const NEWS_DEGREES: f64 = 0.3;
const NEWS_EVERY: f64 = 20.0;
/// The same when it is this much surer.
const NEWS_SURER: f64 = 1.5;

/// The bridge of a host.
#[derive(Debug, Default)]
pub(crate) struct Bridge {
    /// Whether poses are looked at: it is on, or a calibration runs.  Only
    /// changed with `inner` locked.
    active: AtomicBool,
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    settings: BridgeSettings,
    view: View,
    /// When that was looked at.
    looked: Option<Timestamp>,
    /// What is done with the device on the headset, while there is anything
    /// to do.
    work: Option<Work>,
    /// Counts them, so that what comes of a job that is no longer wanted is
    /// thrown away.
    works: u64,
    problem: Option<String>,
    /// The last pose of each lighthouse device.
    last: HashMap<DeviceId, Last>,
    looked_after: Option<Timestamp>,
}

/// Lining up the rooms by one device on one headset.
#[derive(Debug)]
struct Work {
    number: u64,
    /// The tracking system of the headset; empty until one was seen.
    headset_system: String,
    /// Works out the space, once it is known how the device is fixed.
    follower: Follower,
    /// Finds that out, and gets better at it.
    learner: Learner,
    /// What it found out last.
    fit: Option<Fit>,
    /// It is known well enough to be used.
    is_known: bool,
    /// The user wants it found anew.  What was known is used until then.
    is_anew: bool,
    /// When a calibration was last reported.
    reported: Option<Timestamp>,
}

impl Work {
    fn new(number: u64, headset_system: String, known: Option<Known>) -> Self {
        Self {
            number,
            headset_system,
            follower: Follower::new(known.map(|known| known.mounting)),
            learner: Learner::new(known),
            fit: None,
            is_known: known.is_some(),
            is_anew: false,
            reported: None,
        }
    }

    fn see(&mut self, is_headset: bool, pose: &Pose, now: Timestamp) {
        let Some(seen) = Observed::new(pose) else { return };
        if is_headset {
            self.follower.see_headset(seen, now);
        } else {
            self.follower.see_device(seen, now);
        }
        if let Some(pair) = self.follower.pair() {
            self.learner.add(pair);
        }
    }
}

/// The last pose of a device.
#[derive(Debug, Clone, Copy)]
struct Last {
    /// As its driver sent it.
    raw: Pose,
    /// When it came.
    came: Timestamp,
    /// What it was moved by when it was published.
    moved_by: Option<Rigid>,
}

impl Bridge {
    /// A pose a driver reported for a device, as it goes on to the filters.
    pub fn apply(&self, shared: &Shared, id: DeviceId, pose: Pose, now: Timestamp) -> Pose {
        if !self.active.load(Ordering::Acquire) {
            return pose;
        }
        let mut inner = lock(&self.inner);
        // Turned off meanwhile.
        if !self.active.load(Ordering::Acquire) {
            return pose;
        }
        let old = inner.looked.is_none_or(|at| now.diff_secs(at) > LOOK_AGAIN);
        if old || !inner.view.known.contains(&id) {
            inner.look(shared, now);
            // It may be gone already; then once is enough too.
            inner.view.known.insert(id);
        }
        inner.take(id, pose, now)
    }

    /// Use these settings from the next pose on.  The same ones again change
    /// nothing.
    pub fn set(&self, shared: &Shared, settings: BridgeSettings) {
        let mut inner = lock(&self.inner);
        if inner.settings == settings {
            return;
        }
        if inner.settings.enabled != settings.enabled {
            tracing::info!(on = settings.enabled, "the headset tracker was turned {}", if settings.enabled { "on" } else { "off" });
        }
        inner.settings = settings;
        inner.work = None;
        inner.problem = None;
        inner.looked = None;
        self.update_active(shared, inner);
    }

    /// Find out anew how this device is fixed, and use it.
    pub fn calibrate(&self, shared: &Shared, serial: &str) -> Result<(), BridgeRefusal> {
        let view = View::new(shared);
        view::check(shared, &view, serial)?;
        tracing::info!(device = serial, "the headset tracker is calibrated anew");
        let mut inner = lock(&self.inner);
        let is_same = inner.settings.device.as_deref() == Some(serial);
        if !is_same {
            inner.settings.device = Some(serial.to_owned());
            inner.settings.calibration = None;
        }
        inner.settings.enabled = true;
        inner.problem = None;
        let known = inner.settings.calibration.as_ref().filter(|made| made.headset_system == view.headset_system).map(|made| made.known.mounting);
        // What is lined up already stays so until there is something better.
        let follower = inner.work.take().filter(|work| is_same && work.is_known).map(|work| work.follower);
        inner.works += 1;
        let mut work = Work::new(inner.works, view.headset_system, None);
        work.follower = follower.unwrap_or_else(|| Follower::new(known));
        work.is_anew = true;
        inner.work = Some(work);
        inner.looked = None;
        self.update_active(shared, inner);
        Ok(())
    }

    /// Go on with what was known before [`calibrate`](Self::calibrate).
    /// Without that there is nothing to go on with, and it is turned off.
    pub fn cancel(&self, shared: &Shared) {
        let mut inner = lock(&self.inner);
        if !inner.is_calibrating() {
            return;
        }
        tracing::info!("the calibration of the headset tracker was given up");
        inner.problem = None;
        inner.works += 1;
        let number = inner.works;
        let Inner { settings, work, .. } = &mut *inner;
        let before = work.as_mut().and_then(|work| Some((settings.calibration.as_ref().filter(|made| made.headset_system == work.headset_system)?, work)));
        match before {
            // The rooms stay lined up as they are.
            Some((made, work)) => {
                work.follower.set_mounting(made.known.mounting);
                work.learner = Learner::new(Some(made.known));
                (work.number, work.fit, work.is_known, work.is_anew) = (number, None, true, false);
            }
            None => (settings.enabled, *work) = (false, None),
        }
        inner.looked = None;
        self.update_active(shared, inner);
    }

    /// Look at poses from now on, or don't any more.  What was moved then
    /// goes back.
    fn update_active(&self, shared: &Shared, mut inner: MutexGuard<'_, Inner>) {
        let active = inner.settings.enabled;
        self.active.store(active, Ordering::Release);
        if active {
            return;
        }
        let last = std::mem::take(&mut inner.last);
        inner.work = None;
        inner.looked = None;
        drop(inner);
        for (_, run, device) in view::devices(shared) {
            let Some(last) = last.get(&device.id).filter(|last| last.moved_by.is_some()) else { continue };
            // The others say where they are within milliseconds.
            if run.context.now().diff_secs(last.came) > SILENT {
                device.move_silent(&run, |_| last.raw);
            }
        }
    }

    /// One round of the drivers' thread: have the calibration worked out when
    /// there is something new, and take the silent devices along.
    pub fn look_after(&self, shared: &Arc<Shared>, now: Timestamp) {
        if !self.active.load(Ordering::Acquire) {
            return;
        }
        let mut inner = lock(&self.inner);
        let job = inner.work.as_mut().and_then(|work| Some((work.number, work.learner.job(now)?)));
        if let Some((number, job)) = job {
            drop(inner);
            work_out(shared, job, number);
            inner = lock(&self.inner);
        }
        if inner.looked_after.is_some_and(|at| now.diff_secs(at) < LOOK_AFTER) {
            return;
        }
        inner.looked_after = Some(now);
        inner.look(shared, now);
        let space = inner.space();
        // Published without the lock: the device's own comes first
        // everywhere else.
        let mut silent = Vec::new();
        for (_, run, device) in view::devices(shared) {
            if !device.active() || device.entry.pose_updates() == 0 || !inner.view.lighthouse.contains_key(&device.id) {
                continue;
            }
            // Its driver said where it is before this was turned on.
            let last = inner.last.entry(device.id).or_insert_with(|| Last {
                raw: device.entry.pose(),
                came: device.entry.last_update(),
                moved_by: None,
            });
            if now.diff_secs(last.came) > SILENT && is_worth_it(last.moved_by, space) {
                last.moved_by = space;
                silent.push((run, device));
            }
        }
        drop(inner);
        for (run, device) in silent {
            // Turned off meanwhile, or its driver spoke: then what is
            // published now counts.
            device.move_silent(&run, |published| match lock(&self.inner).last.get(&device.id) {
                Some(last) => last.moved_by.map_or(last.raw, |space| space.move_pose(&last.raw)),
                None => published,
            });
        }
    }

    /// Use what came of a job.
    fn finish(&self, shared: &Shared, number: u64, outcome: Outcome) {
        let now = shared.now();
        let mut inner = lock(&self.inner);
        let Inner { work, settings, problem, .. } = &mut *inner;
        let Some(work) = work.as_mut().filter(|work| work.number == number) else { return };
        let lesson = match work.learner.take(outcome) {
            Ok(lesson) => lesson,
            Err(refusal) => {
                // More movement is asked for anyway.
                let is_news = !matches!(refusal, Refusal::TooFewPairs | Refusal::TooLittleMovement(_));
                if is_news && problem.is_none() {
                    tracing::warn!(device = settings.device, "the headset tracker isn't calibrated: {refusal}");
                }
                *problem = is_news.then(|| refusal.to_string());
                return;
            }
        };
        *problem = None;
        let is_first = !work.is_known || work.is_anew;
        let moved = lesson.is_some_and(|lesson| lesson.moved);
        if let Some(lesson) = lesson {
            work.follower.set_mounting(lesson.fit.known.mounting);
            (work.fit, work.is_known, work.is_anew) = (Some(lesson.fit), true, false);
        }
        // Also what was found earlier, and too soon after the last one.
        let Some(fit) = work.fit else { return };
        let is_different = settings.calibration.as_ref().is_none_or(|made| {
            let (radians, metres) = made.known.mounting.mount.apart(&fit.known.mounting.mount);
            let is_surer = made.known.unsure_mm > NEWS_SURER * fit.known.unsure_mm;
            made.headset_system != work.headset_system || is_surer || metres > NEWS_METRES || radians.to_degrees() > NEWS_DEGREES
        });
        let is_time = work.reported.zip(now).is_none_or(|(at, now)| now.diff_secs(at) >= NEWS_EVERY);
        if !(is_first || moved || is_different && is_time) {
            return;
        }
        work.reported = now;
        tracing::info!(
            device = settings.device,
            headset_system = work.headset_system,
            error_mm = fit.error_mm,
            error_degrees = fit.error_degrees,
            unsure_mm = fit.known.unsure_mm,
            delay_ms = fit.known.mounting.delay * 1000.0,
            used = fit.used,
            of = fit.total,
            "the headset tracker {}",
            if is_first { "is calibrated" } else if moved { "sits differently now and was calibrated again" } else { "is calibrated better" }
        );
        settings.calibration = Some(BridgeCalibration {
            known: fit.known,
            headset_system: work.headset_system.clone(),
            error_mm: fit.error_mm,
            error_degrees: fit.error_degrees,
        });
        let settings = settings.clone();
        drop(inner);
        shared.report(HostEvent::BridgeCalibrated { settings });
    }

    /// A driver that does the same work and runs, which is why this can't be
    /// turned on.
    pub fn refusal(&self, shared: &Shared) -> Option<BridgeRefusal> {
        view::other_driver(shared).map(BridgeRefusal::OtherDriver)
    }

    /// Everything there is to know.
    pub fn status(&self, shared: &Shared) -> BridgeStatus {
        let now = shared.now();
        let view = View::new(shared);
        let devices = view::candidates(shared, &view);
        let inner = lock(&self.inner);
        BridgeStatus {
            state: inner.state(&view, now),
            is_for_this_headset: inner.settings.calibration.as_ref().is_some_and(|made| view.headset_system.is_empty() || made.headset_system == view.headset_system),
            settings: inner.settings.clone(),
            devices,
            disagreement: inner.work.as_ref().and_then(|work| work.follower.disagreement()),
            problem: inner.problem.clone(),
        }
    }

    /// The device is gone.
    pub fn forget(&self, id: DeviceId) {
        lock(&self.inner).last.remove(&id);
    }
}

impl Inner {
    /// It doesn't know yet, or no longer, how the device is fixed.
    fn is_calibrating(&self) -> bool {
        match &self.work {
            Some(work) => work.is_anew || !work.is_known,
            // No driver runs yet.
            None => self.settings.enabled && self.settings.device.is_some() && self.settings.calibration.is_none(),
        }
    }

    /// See which devices there are, and what is to be done with them.
    fn look(&mut self, shared: &Shared, now: Timestamp) {
        self.view = View::new(shared);
        self.looked = Some(now);
        let is_wanted = self.settings.enabled && self.settings.device.is_some();
        if !is_wanted || self.view.other_driver.is_some() || self.view.has_lighthouse_headset() {
            (self.work, self.problem) = (None, None);
            return;
        }
        // A headset that is away for a moment is held like one that isn't
        // tracked, and one that hasn't said what it is may be the same.
        let system = &self.view.headset_system;
        if let Some(work) = self.work.as_mut().filter(|work| system.is_empty() || work.headset_system.is_empty() || work.headset_system == *system) {
            if work.headset_system.is_empty() {
                work.headset_system.clone_from(system);
            }
            return;
        }
        // On another headset the device sits differently.
        let made = self.settings.calibration.as_ref().filter(|made| system.is_empty() || made.headset_system == *system);
        let system = made.map_or(system, |made| &made.headset_system).clone();
        self.works += 1;
        self.problem = None;
        self.work = Some(Work::new(self.works, system, made.map(|made| made.known)));
    }

    /// What takes the base stations' room to the headset's, once it is known.
    fn space(&self) -> Option<Rigid> {
        self.work.as_ref().and_then(|work| work.follower.space())
    }

    /// Take note of a pose, and move it if it is a lighthouse device's.
    fn take(&mut self, id: DeviceId, pose: Pose, now: Timestamp) -> Pose {
        let is_headset = self.view.headset == Some(id);
        if let Some(work) = self.work.as_mut().filter(|_| is_headset || self.view.is(id, self.settings.device.as_deref())) {
            work.see(is_headset, &pose, now);
        }
        if is_headset || !self.view.lighthouse.contains_key(&id) {
            return pose;
        }
        let space = self.space();
        self.last.insert(id, Last { raw: pose, came: now, moved_by: space });
        space.map_or(pose, |space| space.move_pose(&pose))
    }

    fn state(&self, view: &View, now: Option<Timestamp>) -> BridgeState {
        if let Some(driver) = &view.other_driver {
            return BridgeState::OtherDriver { driver: driver.clone() };
        }
        if view.has_lighthouse_headset() {
            return BridgeState::NotNeeded;
        }
        if !self.settings.enabled {
            return BridgeState::Off;
        }
        if self.settings.device.is_none() {
            return BridgeState::NeedsDevice;
        }
        // Without a driver there are no poses, and nothing has begun.
        let waiting = view.headset.is_none().then_some(Lost::Headset);
        let (Some(work), Some(now)) = (&self.work, now) else {
            return if self.settings.calibration.is_some() {
                BridgeState::LiningUp { waiting_for: waiting }
            } else {
                BridgeState::Calibrating { progress: 0.0, missing: Movement::ALL.to_vec(), waiting_for: waiting }
            };
        };
        let lost = work.follower.lost(now);
        if self.is_calibrating() {
            let learner = &work.learner;
            return BridgeState::Calibrating { progress: learner.progress() as f32, missing: learner.missing(), waiting_for: lost };
        }
        match (work.follower.space(), lost) {
            (None, waiting_for) => BridgeState::LiningUp { waiting_for },
            (Some(_), Some(lost)) => BridgeState::Holding { lost },
            (Some(_), None) => BridgeState::Working,
        }
    }
}

/// Whether a silent device has to be published anew.
fn is_worth_it(moved_by: Option<Rigid>, space: Option<Rigid>) -> bool {
    match (moved_by, space) {
        (None, None) => false,
        (Some(before), Some(now)) => {
            // At the origin and a few metres from it.
            let far = Rigid::new(glam::DQuat::IDENTITY, glam::DVec3::new(3.0, 2.0, 3.0));
            let (angle, metres) = before.apart(&now);
            angle > WORTH_RADIANS || metres > WORTH_METRES || (before * far).apart(&(now * far)).1 > WORTH_METRES
        }
        _ => true,
    }
}

/// Work out a calibration without holding up the drivers.
fn work_out(shared: &Arc<Shared>, job: Job, number: u64) {
    let job = Arc::new(job);
    let (theirs, their_job) = (Arc::clone(shared), Arc::clone(&job));
    let work = move || theirs.bridge.finish(&theirs, number, their_job.run());
    if let Err(error) = std::thread::Builder::new().name("headset tracker".into()).spawn(work) {
        tracing::warn!(%error, "the drivers wait while the calibration is worked out");
        shared.bridge.finish(shared, number, job.run());
    }
}
