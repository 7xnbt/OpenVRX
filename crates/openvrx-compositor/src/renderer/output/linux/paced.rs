//! Pictures for a display that shows each one at a refresh of its own: the
//! headset's panel, or a monitor that a window covers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openvrx_core::time::shared_now_ns;
use openvrx_vulkan::ash::{ext, khr};
use openvrx_vulkan::Context;

use super::chain::Chain;
use super::locked;
use super::refreshes::{measured_behind, Measured, PresentWait, Refreshes, Said, PATIENCE};
use super::traffic::{Behind, Traffic};
use crate::gpu::Gpu;
use crate::renderer::output::queue::Longest;
use crate::renderer::output::way::Way;
use crate::renderer::output::{Feedback, Moment, Refused, Shown};
use crate::renderer::paint::{Canvas, Painter};
use crate::renderer::wait::{Precedence, Signal};

/// Images to ask for: one is on the display, one waits for the next refresh, and
/// one is drawn to.
const IMAGES: u32 = 3;
/// Pictures that can be on their way at the same time.
pub const DEEPEST: u32 = IMAGES - 1;

/// What the frame loop and the thread that listens to the display share.
struct Shared {
    traffic: Mutex<Traffic>,
    /// A picture was handed over.
    news: Signal,
    stop: AtomicBool,
    /// The display only speaks of pictures.
    only_of_pictures: AtomicBool,
}

/// Tells how the display refreshes, until it is told to stop or the display has
/// gone.  `ways` are tried in order: one that fails before it has said anything
/// makes room for the next.
fn listen(shared: &Shared, mut ways: Vec<Box<dyn Refreshes>>, gone: &Sender<Refused>) {
    let _precedence = Precedence::take();
    let mut ways = ways.drain(..);
    let Some(mut way) = ways.next() else { return };
    let mut spoke = false;
    let begin = |way: &dyn Refreshes| shared.only_of_pictures.store(way.only_of_pictures(), Ordering::Relaxed);
    begin(&*way);
    while !shared.stop.load(Ordering::Relaxed) {
        let (awaited, given) = {
            let traffic = locked(&shared.traffic);
            (traffic.awaited(), traffic.last_given())
        };
        match way.wait(awaited, given) {
            Ok(said) => {
                if matches!(said, Said::Refreshed { .. } | Said::Shown { .. }) && !std::mem::replace(&mut spoke, true) {
                    tracing::info!("the display's refreshes are known from {}", way.name());
                }
                match said {
                    Said::Refreshed { at_ns } => locked(&shared.traffic).refresh(at_ns),
                    Said::Shown { number, at_ns } => locked(&shared.traffic).show(number, at_ns),
                    Said::LetGo { number } => locked(&shared.traffic).let_go(number, shared_now_ns()),
                    Said::Nothing => {}
                    Said::Idle => shared.news.wait(Some(PATIENCE)),
                }
            }
            Err(problem) => {
                let next = if spoke { None } else { ways.next() };
                let Some(next) = next else {
                    tracing::debug!(problem, "{} doesn't work any more", way.name());
                    // Nobody listens any more once the output is closed.
                    let _ = gone.send(Refused::for_now(problem));
                    return;
                };
                tracing::debug!(problem, "{} doesn't work here", way.name());
                way = next;
                begin(&*way);
            }
        }
    }
}

/// Notes when the graphics card has finished pictures, until nobody sends any
/// more.
fn time_the_card(context: &Context, pictures: &Receiver<(u64, u64, u64)>, shared: &Shared, longest: &Longest) {
    let _precedence = Precedence::take();
    while let Ok((number, work, given_ns)) = pictures.recv() {
        // The device says when it is lost where something is asked of it.
        if matches!(context.wait(work, Duration::from_secs(1)), Ok(true)) {
            let now_ns = shared_now_ns();
            longest.note(now_ns.saturating_sub(given_ns));
            locked(&shared.traffic).finish(number, now_ns);
        }
    }
}

/// Images to ask for on a panel, or on a monitor of the desktop, which may
/// keep a picture longer.  Where the refreshes have to be measured, every image
/// that isn't needed costs time.
pub fn images_for(gpu: &Gpu, through_desktop: bool) -> u32 {
    let numbered = gpu.device.has(khr::present_wait::NAME);
    match through_desktop {
        true if numbered => IMAGES + 1,
        false if numbered || gpu.device.has(ext::display_control::NAME) => IMAGES,
        _ => IMAGES - 1,
    }
}

/// How the display is.
pub struct About {
    /// Its name, in the middle of a sentence.
    pub name: String,
    /// Time between two of its refreshes, as its mode says.
    pub refresh_ns: u64,
    /// The desktop is in between and may take its time.
    pub through_desktop: bool,
}

/// Shows pictures at refreshes.
pub struct Paced {
    about: About,
    // In the order in which things have to go: the threads end when nobody sends
    // to them any more, and the images go with the last who has them.
    timing: Option<Sender<(u64, u64, u64)>>,
    shared: Arc<Shared>,
    gone: Receiver<Refused>,
    chain: Arc<Mutex<Chain>>,
    gpu: Gpu,
    longest: Longest,
    /// The refreshes are measured by a thread that takes the images.
    measured: bool,
    has_drawn: bool,
    number: u64,
}

impl Paced {
    /// Begin with images that show something already.  `also` are ways to know
    /// the refreshes besides those that work with every display.
    pub fn start(
        gpu: &Gpu,
        chain: Chain,
        about: About,
        also: impl FnOnce(&Arc<Mutex<Chain>>) -> Vec<Box<dyn Refreshes>>,
    ) -> Result<Self, Refused> {
        let images = chain.count();
        let chain = Arc::new(Mutex::new(chain));
        let mut ways: Vec<Box<dyn Refreshes>> = Vec::new();
        if let Some(way) = PresentWait::new(&gpu.device, &chain) {
            ways.push(Box::new(way));
        }
        ways.extend(also(&chain));
        // A way that takes the images can't be the second choice: the frame loop
        // has to know who does.
        let measured = ways.is_empty();
        if measured {
            ways.push(Box::new(Measured::new(Arc::clone(&chain), images)));
        }
        let behind = match (measured, about.through_desktop) {
            (true, _) => Behind::Fixed(measured_behind(images)),
            (false, true) => Behind::Learned(Way::new()),
            (false, false) => Behind::Fixed(0),
        };
        Self::with(gpu, chain, about, ways, behind, measured)
    }

    fn with(
        gpu: &Gpu,
        chain: Arc<Mutex<Chain>>,
        about: About,
        ways: Vec<Box<dyn Refreshes>>,
        behind: Behind,
        measured: bool,
    ) -> Result<Self, Refused> {
        let shared = Arc::new(Shared {
            traffic: Mutex::new(Traffic::new(about.refresh_ns, behind, shared_now_ns())),
            news: Signal::new()?,
            stop: AtomicBool::new(false),
            only_of_pictures: AtomicBool::new(true),
        });
        let no_thread = |e: std::io::Error| Refused::for_now(format!("no thread can be started: {e}"));
        let (tell, gone) = channel();
        let (timing, pictures) = channel();
        let longest = Longest::default();
        let this = Self {
            about,
            timing: Some(timing),
            shared: Arc::clone(&shared),
            gone,
            chain,
            gpu: gpu.clone(),
            longest: longest.clone(),
            measured,
            has_drawn: false,
            number: 0,
        };
        let (context, noted) = (Arc::clone(&gpu.context), Arc::clone(&shared));
        std::thread::Builder::new()
            .name("headset-card".into())
            .spawn(move || time_the_card(&context, &pictures, &noted, &longest))
            .map_err(no_thread)?;
        std::thread::Builder::new().name("headset-refreshes".into()).spawn(move || listen(&shared, ways, &tell)).map_err(no_thread)?;
        Ok(this)
    }

    /// As [`crate::renderer::output::Output::refresh_ns`].
    pub fn refresh_ns(&self) -> u64 {
        self.about.refresh_ns
    }

    /// As [`crate::renderer::output::Output::draw`].
    pub fn draw(&mut self, painter: &Painter, canvas: &Canvas, moment: &Moment) -> Result<(), Refused> {
        let mut chain = locked(&self.chain);
        // Where the refreshes are measured, an image is there once the display has
        // shown the picture before the last.
        let room = if self.measured {
            chain.has_image()
        } else {
            locked(&self.shared.traffic).has_room(moment.under_way.min(DEEPEST), moment.vsync)
        };
        self.has_drawn = room && chain.draw(painter, canvas)?;
        Ok(())
    }

    /// As [`crate::renderer::output::Output::present`].
    pub fn present(&mut self, moment: &Moment) -> Result<Shown, Refused> {
        if let Ok(refused) = self.gone.try_recv() {
            return Err(refused);
        }
        let begun_ns = shared_now_ns();
        if locked(&self.shared.traffic).is_silent(begun_ns, self.shared.only_of_pictures.load(Ordering::Relaxed)) {
            return Err(Refused::for_now(format!("The display of {} doesn't refresh any more.", self.about.name)));
        }
        if !std::mem::take(&mut self.has_drawn) {
            return Ok(Shown::Busy);
        }
        self.number += 1;
        let number = self.number;
        let work = self.gpu.context.submitted();
        // It is given before it is shown: the other thread may hear of it at
        // once.
        locked(&self.shared.traffic).give(number, moment.vsync, begun_ns);
        locked(&self.chain).show(number)?;
        locked(&self.shared.traffic).given(number, begun_ns, shared_now_ns());
        if let Some(timing) = &self.timing {
            // The thread only ends when this is dropped.
            let _ = timing.send((number, work, begun_ns));
        }
        self.shared.news.set();
        Ok(Shown::Yes)
    }

    /// As [`crate::renderer::output::Output::feedback`].
    pub fn feedback(&mut self) -> Option<Feedback> {
        let way_ns = self.longest.take();
        locked(&self.shared.traffic).feedback(way_ns)
    }
}

impl Drop for Paced {
    fn drop(&mut self) {
        self.timing = None;
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.news.set();
        // The thread ends at the next refresh, or after its patience.  If the
        // driver doesn't come back it stays behind, with everything it uses.
        while !matches!(self.gone.recv_timeout(2 * PATIENCE), Err(RecvTimeoutError::Disconnected | RecvTimeoutError::Timeout)) {}
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::mpsc::Receiver;

    use super::*;

    const PERIOD: u64 = 10_000_000;

    /// A way that says what it was told to.
    struct Fake {
        only_of_pictures: bool,
        says: VecDeque<Result<Said, String>>,
    }

    impl Refreshes for Fake {
        fn name(&self) -> &'static str {
            "a test"
        }

        fn only_of_pictures(&self) -> bool {
            self.only_of_pictures
        }

        fn wait(&mut self, _: Option<u64>, _: u64) -> Result<Said, String> {
            self.says.pop_front().unwrap_or(Err("it has ended".into()))
        }
    }

    fn fake(only_of_pictures: bool, says: impl IntoIterator<Item = Result<Said, String>>) -> Box<dyn Refreshes> {
        Box::new(Fake { only_of_pictures, says: says.into_iter().collect() })
    }

    fn shared() -> Arc<Shared> {
        Arc::new(Shared {
            traffic: Mutex::new(Traffic::new(PERIOD, Behind::Fixed(0), 0)),
            news: Signal::new().expect("a signal"),
            stop: AtomicBool::new(false),
            only_of_pictures: AtomicBool::new(false),
        })
    }

    fn listening(shared: &Arc<Shared>, ways: Vec<Box<dyn Refreshes>>) -> Receiver<Refused> {
        let (tell, gone) = channel();
        let shared = Arc::clone(shared);
        std::thread::spawn(move || listen(&shared, ways, &tell));
        gone
    }

    const LONGEST: Duration = Duration::from_secs(10);

    #[test]
    fn the_next_way_is_taken_when_the_first_never_works() {
        let shared = shared();
        let refreshes = (1..=5).map(|n| Ok(Said::Refreshed { at_ns: n * PERIOD }));
        let vsync = crate::timing::Vsync { index: 1, time_ns: PERIOD };
        locked(&shared.traffic).give(1, vsync, 0);
        locked(&shared.traffic).finish(1, 0);
        let gone = listening(&shared, vec![fake(true, [Err("no such thing".into())]), fake(false, refreshes)]);
        assert_eq!(gone.recv_timeout(LONGEST), Ok(Refused::for_now("it has ended")));
        assert!(!shared.only_of_pictures.load(Ordering::Relaxed));
        let mut traffic = locked(&shared.traffic);
        assert_eq!((traffic.awaited(), traffic.feedback(None).and_then(|f| f.vsync_ns)), (None, Some(5 * PERIOD)));
    }

    #[test]
    fn a_way_that_has_worked_is_not_replaced() {
        let shared = shared();
        let first = [Ok(Said::Refreshed { at_ns: PERIOD }), Ok(Said::Nothing), Err("unplugged".into())];
        let gone = listening(&shared, vec![fake(false, first), fake(false, [Ok(Said::Refreshed { at_ns: 9 * PERIOD })])]);
        assert_eq!(gone.recv_timeout(LONGEST), Ok(Refused::for_now("unplugged")));
        assert_eq!(locked(&shared.traffic).feedback(None).and_then(|f| f.vsync_ns), Some(PERIOD));
    }

    #[test]
    fn it_stops_when_it_is_told_to() {
        let shared = shared();
        let gone = listening(&shared, vec![fake(true, vec![Ok(Said::Idle); 3])]);
        shared.stop.store(true, Ordering::Relaxed);
        shared.news.set();
        assert_eq!(gone.recv_timeout(LONGEST), Err(RecvTimeoutError::Disconnected));
    }
}
