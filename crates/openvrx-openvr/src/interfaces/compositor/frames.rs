//! The frame loop: poses to draw with, and the pictures drawn for them.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openvrx_client::foveation::{EyeArea, Report};
use openvrx_client::space::Space;
use openvrx_client::views::ViewSetup;
use openvrx_client::{ClientError, Session};
use openvrx_core::display::Eye;
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::session::AppRequest;
use openvrx_ipc::shared::{DevicePose, FrameSubmission, FrameTicket, Placement, SessionState};

use super::timing::{History, Record};
use super::CompositorError;
use crate::abi::{In, Out};
use crate::program::{lock, ApplicationType, Program};
use crate::textures::{flags, Canvas, Device, Given, Painted, Problem, Slice, PATIENCE};
use crate::types::{Matrix34, Texture, TextureBounds, TrackedPose, DEVICE_COUNT, NO_DEVICE};

/// How long `WaitGetPoses` takes in a program that isn't shown: it shouldn't
/// take the PC's power away from the one that is.
const WITHOUT_FOCUS: Duration = Duration::from_millis(100);
/// How often a wait looks whether the program wants to leave.
const SLICE: Duration = Duration::from_millis(20);
/// A frame is due every few milliseconds, whether or not there is a display.
/// If none is for this long, the compositor has a problem, and the program
/// should at least go on.
///
/// This is for a program that has started.  One that loads
/// ([`Session::is_hurried`]) does so a little with every frame, so it never
/// waits longer than for a refresh.
const LONGEST_WAIT: Duration = Duration::from_secs(1);
/// Time between two frames while there is no display.
const DEFAULT_PERIOD_NS: u64 = 1_000_000_000 / 90;
/// After this time nobody draws the picture any more.
const MOMENT_LASTS_NS: u64 = 100_000_000;
/// The headset's device index.
const HEADSET: u32 = 0;
/// `VREvent_SceneApplicationUsingWrongGraphicsAdapter`.
const WRONG_GRAPHICS_CARD: u32 = 408;

/// Where every device was at one moment.  All poses that are handed out
/// together come from the same one.
pub(super) struct Moment {
    devices: Vec<Option<DevicePose>>,
    /// When the picture drawn for it lights up.
    pub shown_ns: u64,
    /// The same for the picture after that.
    pub next_ns: u64,
}

/// What a pose is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    /// To draw the next picture.
    Render,
    /// To think about the one after that.
    Game,
}

impl Moment {
    fn new(program: &Program, shown_ns: u64, period_ns: u64) -> Self {
        let devices = (0..DEVICE_COUNT).map(|device| (program.class(device) != 0).then(|| program.link().device_pose(device)));
        Self { devices: devices.collect(), shown_ns, next_ns: shown_ns.saturating_add(period_ns) }
    }

    /// For the next picture that could be shown.
    fn now(program: &Program) -> Self {
        let clock = program.link().block().display.load();
        let now = shared_now_ns();
        match clock.since_vsync(now) {
            Some((seconds, _)) => {
                let vsync_ns = now - (f64::from(seconds) * 1e9) as u64 + clock.refresh_ns;
                Self::new(program, vsync_ns + clock.vsync_to_photons_ns, clock.refresh_ns)
            }
            None => Self::new(program, now, DEFAULT_PERIOD_NS),
        }
    }

    /// The same, but later than one that lit up at `last_ns`: time never goes back
    /// for a program that draws.
    fn after(program: &Program, last_ns: u64) -> Self {
        let now = Self::now(program);
        if now.shown_ns > last_ns {
            return now;
        }
        let period_ns = now.next_ns - now.shown_ns;
        Self::new(program, last_ns + period_ns / 4, period_ns)
    }

    fn time(&self, purpose: Purpose) -> u64 {
        match purpose {
            Purpose::Render => self.shown_ns,
            Purpose::Game => self.next_ns,
        }
    }

    /// Where the headset really is when the picture lights up.
    fn head(&self) -> Placement {
        self.devices[HEADSET as usize].map(|pose| pose.predict(self.shown_ns)).unwrap_or_default()
    }

    /// The poses as the program sees them now: it may have changed its
    /// origin since.
    fn poses<'a>(&'a self, program: &Program, purpose: Purpose) -> impl Iterator<Item = TrackedPose> + 'a {
        let (tracking, space) = (program.tracking(), program.states.compositor.space());
        let time_ns = self.time(purpose);
        self.devices.iter().map(move |pose| pose.map_or(TrackedPose::NONE, |pose| TrackedPose::new(&pose, time_ns, &tracking, space)))
    }

    /// One of them, from any origin.
    fn pose(&self, program: &Program, device: u32, space: Space) -> TrackedPose {
        let pose = self.devices.get(device as usize).copied().flatten();
        pose.map_or(TrackedPose::NONE, |pose| TrackedPose::new(&pose, self.shown_ns, &program.tracking(), space))
    }

    fn write(&self, program: &Program, out: Out<TrackedPose>, count: u32, purpose: Purpose) {
        if out.is_wanted() {
            out.write_all(self.poses(program, purpose), count as usize);
        }
    }
}

/// A finished picture for an eye.
struct Picture {
    painted: Painted,
    /// Where the head was, if it isn't where the program was told.
    head: Option<Placement>,
}

/// How many pictures in a row a program that loads may lose without waiting
/// for a free image: about those of one refresh.  Then it waits, because
/// nothing else holds it to the speed of its graphics card.
const MOST_LOST: u32 = 4;

struct Drawing {
    /// The program has asked for poses, which is how it gets the focus.
    asked: bool,
    /// The last ticket.  Its number is 0 if none came in time.
    ticket: FrameTicket,
    /// The program loads, and gets its tickets faster than the display
    /// refreshes.
    hurried: bool,
    /// Where the headset really is when the picture lights up.
    head: Placement,
    canvases: [Canvas; 2],
    /// Pictures in a row for which no image was free, of each eye.
    lost: [u32; 2],
    /// `Submit` was called for this eye, whatever came of it.
    submitted: [bool; 2],
    pictures: [Option<Picture>; 2],
    /// What went wrong with the last texture.
    problem: Option<Problem>,
    /// What became of fixed foveated rendering.
    foveation: Report,
}

impl Default for Drawing {
    fn default() -> Self {
        Self {
            asked: false,
            ticket: FrameTicket::default(),
            // Until the compositor knows better.
            hurried: true,
            head: Placement::default(),
            canvases: [Canvas::for_frames(), Canvas::for_frames()],
            lost: [0; 2],
            submitted: [false; 2],
            pictures: [None, None],
            problem: None,
            foveation: Report::default(),
        }
    }
}

/// What the frame loop remembers.
#[derive(Default)]
pub(super) struct Frames {
    last: Mutex<Option<Arc<Moment>>>,
    drawing: Mutex<Drawing>,
    pub history: Mutex<History>,
}

impl Frames {
    /// What `WaitGetPoses` returned last, or what it would return now.
    fn last(&self, program: &Program) -> Arc<Moment> {
        let last = lock(&self.last).clone();
        last.unwrap_or_else(|| Arc::new(Moment::now(program)))
    }

    /// Where a device is in the picture that the program draws now.
    pub fn pose(&self, program: &Program, device: u32, space: Space) -> TrackedPose {
        let last = self.last(program);
        // Programs that don't draw scenes may have asked once, long ago.
        if last.shown_ns.saturating_add(MOMENT_LASTS_NS) < shared_now_ns() {
            return Moment::now(program).pose(program, device, space);
        }
        last.pose(program, device, space)
    }

    /// The program has handed over a picture.
    pub fn has_shown_something(&self) -> bool {
        lock(&self.history).submits() > 0
    }
}

/// Somebody sees what the program draws.
fn is_seen(session: &Session) -> bool {
    matches!(session.state(), SessionState::Visible | SessionState::Focused)
}

/// Whether the program is the one that draws the world.
pub(super) fn has_focus(program: &Program, session: &Session) -> bool {
    // It may have only just begun, be about to end, or there is no display:
    // then it goes on as always, unless there is another one.
    is_seen(session) || program.link().is_alive() && program.scene_application().pid == std::process::id()
}

/// Sleep, but not longer than the program uses VR.
fn pause(program: &Program, time: Duration) {
    let until = Instant::now() + time;
    while !program.is_ending() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(SLICE));
    }
}

/// The time between two refreshes.
fn refresh_ns(program: &Program) -> u64 {
    Some(program.link().block().display.load().refresh_ns).filter(|refresh_ns| *refresh_ns != 0).unwrap_or(DEFAULT_PERIOD_NS)
}

/// Wait until the program should begin its next picture.  `None` if it loads and
/// should rather go on without a ticket.
fn wait_for_ticket(program: &Program, session: &Session) -> Result<Option<FrameTicket>, CompositorError> {
    let hurried = lock(&program.states.compositor.frames.drawing).hurried;
    let deadline = Instant::now() + if hurried { Duration::from_nanos(refresh_ns(program)) } else { LONGEST_WAIT };
    loop {
        if program.is_ending() {
            return Err(CompositorError::DO_NOT_HAVE_FOCUS);
        }
        match session.wait_frame(SLICE.min(deadline.saturating_duration_since(Instant::now()))) {
            Ok(ticket) => {
                session.begin_frame(ticket.index);
                return Ok(Some(ticket));
            }
            Err(ClientError::Timeout) if Instant::now() < deadline => {}
            Err(ClientError::Timeout) if hurried => return Ok(None),
            Err(error) => {
                tracing::warn!("no frame is due: {error}");
                return Err(CompositorError::REQUEST_FAILED);
            }
        }
    }
}

pub(super) fn wait_get_poses(
    program: &Program,
    render: Out<TrackedPose>,
    renders: u32,
    game: Out<TrackedPose>,
    games: u32,
) -> CompositorError {
    if program.application_type() != ApplicationType::Scene {
        return CompositorError::IS_NOT_SCENE_APPLICATION;
    }
    let Some(session) = program.session() else { return CompositorError::DO_NOT_HAVE_FOCUS };
    let (called_ns, state) = (shared_now_ns(), &program.states.compositor);
    session.set_running(true);
    let ticket = if state.suspended.load(Ordering::Acquire) {
        Err(CompositorError::DO_NOT_HAVE_FOCUS)
    } else if !has_focus(program, &session) {
        pause(program, WITHOUT_FOCUS);
        Err(CompositorError::DO_NOT_HAVE_FOCUS)
    } else {
        let wait = || wait_for_ticket(program, &session);
        match wait() {
            // The program may want the compositor to fill in every other picture.
            Ok(Some(ticket)) if state.every_other.load(Ordering::Acquire) && !session.is_hurried(&ticket) => wait(),
            ticket => ticket,
        }
    };
    let moment = Arc::new(match &ticket {
        Ok(Some(ticket)) => Moment::new(program, ticket.display_time_ns, ticket.period_ns),
        Ok(None) => Moment::after(program, lock(&state.frames.last).as_ref().map_or(0, |last| last.shown_ns)),
        Err(_) => Moment::now(program),
    });
    *lock(&state.frames.last) = Some(Arc::clone(&moment));
    moment.write(program, render, renders, Purpose::Render);
    moment.write(program, game, games, Purpose::Game);
    let ticket = match ticket {
        // Nobody has planned this picture, so it has no number.
        Ok(ticket) => ticket.unwrap_or(FrameTicket { display_time_ns: moment.shown_ns, ..FrameTicket::default() }),
        Err(code) => return code,
    };
    {
        let mut drawing = lock(&state.frames.drawing);
        drawing.asked = true;
        drawing.hurried = ticket.index == 0 || session.is_hurried(&ticket);
        drawing.ticket = ticket;
        drawing.head = moment.head();
        drawing.submitted = [false; 2];
        // One without the other is never shown.
        drawing.pictures = [None, None];
    }
    let head = moment.poses(program, Purpose::Render).next().unwrap_or(TrackedPose::NONE);
    let clock = program.link().block().display.load();
    lock(&state.frames.history).begin(Record::new(&ticket, &clock, head, called_ns, shared_now_ns()), session.stats());
    CompositorError::NONE
}

pub(super) fn get_last_poses(
    program: &Program,
    render: Out<TrackedPose>,
    renders: u32,
    game: Out<TrackedPose>,
    games: u32,
) -> CompositorError {
    let last = program.states.compositor.frames.last(program);
    last.write(program, render, renders, Purpose::Render);
    last.write(program, game, games, Purpose::Game);
    CompositorError::NONE
}

pub(super) fn get_last_pose_for_tracked_device_index(
    program: &Program,
    device: u32,
    render: Out<TrackedPose>,
    game: Out<TrackedPose>,
) -> CompositorError {
    if device >= DEVICE_COUNT {
        return CompositorError::INDEX_OUT_OF_RANGE;
    }
    let last = program.states.compositor.frames.last(program);
    for (out, purpose) in [(render, Purpose::Render), (game, Purpose::Game)] {
        out.write(last.poses(program, purpose).nth(device as usize).unwrap_or(TrackedPose::NONE));
    }
    CompositorError::NONE
}

/// The number of the refresh at which a picture lights up.  It only means
/// something in comparison.
fn refresh_number(program: &Program, shown_ns: u64) -> u32 {
    let clock = program.link().block().display.load();
    if clock.refresh_ns == 0 {
        return 0;
    }
    let vsync_ns = shown_ns as i64 - clock.vsync_to_photons_ns as i64;
    let refreshes = (vsync_ns - clock.vsync_ns as i64) as f64 / clock.refresh_ns as f64;
    clock.vsync_index.wrapping_add_signed(refreshes.round() as i64) as u32
}

pub(super) fn get_last_pose_prediction_ids(program: &Program, render: Out<u32>, game: Out<u32>) -> CompositorError {
    let last = lock(&program.states.compositor.frames.last).clone();
    let number = |time_ns: Option<u64>| time_ns.map_or(0, |time_ns| refresh_number(program, time_ns));
    render.write(number(last.as_ref().map(|last| last.shown_ns)));
    game.write(number(last.as_ref().map(|last| last.next_ns)));
    CompositorError::NONE
}

/// The newest that is known about the poses at a refresh.
pub(super) fn get_poses_for_frame(program: &Program, number: u32, poses: Out<TrackedPose>, count: u32) -> CompositorError {
    let refresh_ns = program.link().block().display.load().refresh_ns;
    let last = program.states.compositor.frames.last(program);
    let ahead = number.wrapping_sub(refresh_number(program, last.shown_ns)) as i32;
    let time_ns = last.shown_ns.saturating_add_signed(i64::from(ahead).saturating_mul(refresh_ns as i64));
    Moment::new(program, time_ns, refresh_ns).write(program, poses, count, Purpose::Render);
    CompositorError::NONE
}

/// Valve's rule.  Edges may be the wrong way round, which mirrors.
fn are_usable(bounds: &TextureBounds) -> bool {
    let TextureBounds { u_min, v_min, u_max, v_max } = *bounds;
    u_min != u_max && v_min != v_max && [u_min, v_min, u_max, v_max].iter().all(|edge| (-100.0..=100.0).contains(edge))
}

pub(super) fn submit(program: &Program, eye: i32, texture: In<Texture>, bounds: In<TextureBounds>, flags: i32) -> CompositorError {
    hand_in(program, eye, texture, Slice::OfEye(eye as u32), bounds, flags)
}

pub(super) fn submit_with_array_index(
    program: &Program,
    eye: i32,
    texture: In<Texture>,
    slice: u32,
    bounds: In<TextureBounds>,
    flags: i32,
) -> CompositorError {
    hand_in(program, eye, texture, Slice::Number(slice), bounds, flags)
}

/// `Submit`.  The order of the checks is Valve's: programs get used to which
/// error comes first.
fn hand_in(
    program: &Program,
    eye: i32,
    texture: In<Texture>,
    slice: Slice,
    bounds: In<TextureBounds>,
    flags: i32,
) -> CompositorError {
    if program.application_type() != ApplicationType::Scene {
        return CompositorError::IS_NOT_SCENE_APPLICATION;
    }
    let bounds = bounds.read().unwrap_or_default();
    if !are_usable(&bounds) {
        // Some games begin like that.
        tracing::debug!(?bounds, "the program hands over no part of a texture");
        return CompositorError::INVALID_BOUNDS;
    }
    let (called_ns, state) = (shared_now_ns(), &program.states.compositor);
    let Some(session) = program.session().filter(|session| has_focus(program, session)) else {
        return CompositorError::DO_NOT_HAVE_FOCUS;
    };
    let mut drawing = lock(&state.frames.drawing);
    if !drawing.asked {
        // That is how programs get the focus.
        return CompositorError::DO_NOT_HAVE_FOCUS;
    }
    if state.suspended.load(Ordering::Acquire) {
        return CompositorError::NONE;
    }
    let Ok(eye @ 0..=1) = usize::try_from(eye) else { return CompositorError::REQUEST_FAILED };
    if std::mem::replace(&mut drawing.submitted[eye], true) {
        return CompositorError::ALREADY_SUBMITTED;
    }
    let result = picture_of(program, &session, &mut drawing, eye, texture, slice, &bounds, flags).and_then(|picture| {
        drawing.pictures[eye] = picture;
        show(program, &session, &mut drawing)
    });
    lock(&state.frames.history).submitted(called_ns, shared_now_ns(), drawing.submitted == [true; 2]);
    let Err(problem) = result else {
        drawing.problem = None;
        return CompositorError::NONE;
    };
    let code = CompositorError::from(&problem);
    // Programs go on and make the same mistake with every picture.
    if drawing.problem.as_ref() != Some(&problem) {
        tracing::error!(eye, flags, code = code.0, "{problem}");
        if problem == Problem::WrongDevice {
            program.events.add(WRONG_GRAPHICS_CARD, NO_DEVICE, 0, [u64::from(std::process::id()), 0, 0, 0, 0, 0]);
        }
        drawing.problem = Some(problem);
    }
    code
}

/// Copy what the program hands over.  `None` when nobody would see it.
#[allow(clippy::too_many_arguments)]
fn picture_of(
    program: &Program,
    session: &Arc<Session>,
    drawing: &mut Drawing,
    eye: usize,
    texture: In<Texture>,
    slice: Slice,
    bounds: &TextureBounds,
    flags: i32,
) -> Result<Option<Picture>, Problem> {
    let given = texture.read().ok_or_else(|| Problem::Missing("the program passed nothing".into()))?;
    if flags & flags::DISTORTED != 0 {
        return Err(Problem::Unsupported("the picture is corrected for the lenses already"));
    }
    // SAFETY: the program says with the flag that the pose follows.
    let seen = (flags & flags::WITH_POSE != 0).then(|| unsafe { texture.address().add(1).cast::<Matrix34>().read_unaligned() });
    let space = program.states.compositor.space();
    let head = seen.and_then(|seen| seen.placement()).map(|seen| program.tracking().from_app(space, &seen));
    // SAFETY: that is what the program promises.
    let given = unsafe { program.textures.look_at(program, session, &given, flags, slice) }?;
    foveate(program, session, drawing, eye, &given, bounds);
    if !is_seen(session) {
        return Ok(None);
    }
    // Nobody misses a picture of a program that loads, but it should go on.
    let patience = if drawing.hurried && drawing.lost[eye] < MOST_LOST { Duration::ZERO } else { PATIENCE };
    match drawing.canvases[eye].paint_within(patience, session, &given, bounds) {
        Ok(painted) => {
            drawing.lost[eye] = 0;
            Ok(Some(Picture { painted, head }))
        }
        // The compositor shows the last picture a little longer.
        Err(Problem::Busy) => {
            drawing.lost[eye] = drawing.lost[eye].saturating_add(1);
            tracing::debug!(eye, "no image was free");
            Ok(None)
        }
        Err(problem) => Err(problem),
    }
}

/// Have the edges of the next pictures shaded coarser, as far as the user
/// wants it and the program's graphics device can.  It applies to what the
/// program draws from now on into textures of this one's size.
fn foveate(program: &Program, session: &Session, drawing: &mut Drawing, eye: usize, given: &Given, bounds: &TextureBounds) {
    let Some(views) = program.drawn_views() else { return };
    let bounds = [bounds.u_min, bounds.v_min, bounds.u_max, bounds.v_max];
    let area = EyeArea::new(eye, given.size(), bounds, &views.fov[eye]);
    let outcome = given.device().graphics().foveate(session.limits().fixed_foveated, area);
    drawing.foveation.note(outcome);
}

/// When both pictures are there, give them to the compositor.
fn show(program: &Program, session: &Arc<Session>, drawing: &mut Drawing) -> Result<(), Problem> {
    let [Some(left), Some(right)] = &drawing.pictures else { return Ok(()) };
    let signal = |device: &Device| session.signal(device.graphics()).map_err(|error| Problem::NotShared(error.to_string()));
    if !Arc::ptr_eq(&left.painted.device, &right.painted.device) {
        signal(&left.painted.device)?;
    }
    let fence_value = signal(&right.painted.device)?;
    let Some(views) = program.drawn_views() else { return Ok(()) };
    let mut submission = FrameSubmission {
        frame: drawing.ticket.index,
        display_time_ns: drawing.ticket.display_time_ns,
        fence_value,
        ..FrameSubmission::default()
    };
    fill(&mut submission, &views, [left, right], &drawing.head);
    let number = session.submit(submission);
    tracing::trace!(number, frame = drawing.ticket.index, "a picture is on its way");
    drawing.pictures = [None, None];
    let state = &program.states.compositor;
    if state.cleared.swap(false, Ordering::AcqRel) {
        super::tell(program, AppRequest::ShowSurroundings { visible: state.covers_itself(), seconds: 0.0 });
    }
    Ok(())
}

/// Describe both pictures.
fn fill(submission: &mut FrameSubmission, views: &ViewSetup, pictures: [&Picture; 2], head: &Placement) {
    let [left, right] = pictures.map(|picture| &picture.painted);
    let mut layer = views.projection_layer([left.image, right.image], [left.bounds, right.bounds], head, left.layer_flags);
    for eye in Eye::BOTH {
        if let Some(head) = &pictures[eye.index()].head {
            layer.views[eye.index()].pose = views.eye_pose(eye, head);
        }
    }
    if left.layer_flags == right.layer_flags {
        submission.push(layer);
        return;
    }
    // Flags are for a whole layer, so each eye gets its own.
    for (eye, picture) in [(1, left), (2, right)] {
        layer.eye = eye;
        layer.flags = picture.layer_flags;
        submission.push(layer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_are_judged_as_steamvr_does() {
        let bounds = |u_min, v_min, u_max, v_max| TextureBounds { u_min, v_min, u_max, v_max };
        assert!(are_usable(&TextureBounds::default()));
        assert!(are_usable(&bounds(1.0, 1.0, 0.0, 0.0)), "mirrored");
        assert!(are_usable(&bounds(-100.0, 0.0, 100.0, 0.5)));
        // What some games send at first.
        assert!(!are_usable(&bounds(0.5, 0.5, 0.0, 0.5)));
        assert!(!are_usable(&bounds(0.0, 0.0, 0.0, 0.0)));
        assert!(!are_usable(&bounds(0.0, 0.0, 100.5, 1.0)));
        assert!(!are_usable(&bounds(0.0, f32::NAN, 1.0, 1.0)));
        assert!(!are_usable(&bounds(0.0, 0.0, f32::INFINITY, 1.0)));
    }
}
