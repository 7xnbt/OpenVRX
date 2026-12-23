//! The loop, one refresh at a time, on a graphics card that can be held up.

use std::sync::atomic::AtomicU32;
use std::sync::mpsc::channel;
use std::time::Instant;

use openvrx_config::RuntimeConfig;
use openvrx_core::events::EventBus;
use openvrx_core::registry::DeviceRegistry;
use openvrx_ipc::formats::RGBA8_SRGB;
use openvrx_ipc::session::{AppKind, OverlayAnchor, OverlayState, SwapchainRequest};
use openvrx_ipc::shared::{FrameSubmission, ImageRef, Layer, LayerView, Placement, RuntimeBlock, SessionBlock, SharedBlock, LAYER_PROJECTION};

use super::*;
use crate::api::{OverlayLayer, OverlaySetup};
use crate::gpu::{AdapterChoice, Gpu};
use crate::ledger::tests::setup;
use crate::renderer::command::{Change, Opened};
use crate::renderer::images::Chain;
use crate::renderer::output::{Feedback, Output, Refused};
use crate::renderer::overlays::Overlay;
use crate::renderer::paint::shaders::Compiled;
use crate::renderer::paint::tests::bench::display;
use crate::renderer::paint::tests::brake::Brake;
use crate::renderer::paint::{Canvas, Painter};
use crate::renderer::sessions::Session;

const REFRESH: u64 = 11_111_111;
const SESSION: u32 = 7;
const CHAIN: u32 = 3;
const PANEL: u32 = 9;

/// An output that takes every picture.
struct Sink(Gpu);

impl Output for Sink {
    fn name(&self) -> String {
        "A test".into()
    }

    fn draw(&mut self, _: &Painter, _: &Canvas, _: &Moment) -> Result<(), Refused> {
        Ok(())
    }

    fn present(&mut self, _: &Moment) -> Result<Shown, Refused> {
        // SAFETY: plain COM call on the context of this thread.
        unsafe { self.0.context.Flush() };
        Ok(Shown::Yes)
    }

    fn feedback(&mut self, _: u64) -> Option<Feedback> {
        None
    }
}

/// A loop with a program that shows a frame and an overlay.
struct Desk {
    // The other threads' ends come first, so that the loop outlives nobody.
    frame_loop: FrameLoop,
    brake: Brake,
    chain: Chain,
    block: Arc<SharedBlock<SessionBlock>>,
    index: u64,
    commands: Sender<Command>,
    _jobs: Receiver<Job>,
    _notes: Receiver<Note>,
}

impl Desk {
    fn new() -> Self {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let name = format!("Local\\OpenVRX.loop.{}.{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed));
        let gpu = Gpu::new(AdapterChoice::Software, true).expect("the software renderer works everywhere");
        let (commands, received) = channel();
        let (jobs, orders) = channel();
        let (notes, said) = channel();
        let wiring = Wiring {
            services: CompositorServices {
                runtime: Arc::new(SharedBlock::<RuntimeBlock>::create(&name).expect("shared memory")),
                mirror: None,
                registry: Arc::new(DeviceRegistry::new(EventBus::new())),
                events: Arc::new(|_| {}),
            },
            commands: received,
            wake: Arc::new(Signal::new().expect("an event")),
            jobs,
            notes,
            reports: Arc::default(),
            courier: None,
        };
        let shaders = Compiled::get().expect("the shaders compile");
        let mut machine = Box::new(Machine::new(&gpu, 1, &shaders).expect("a machine"));
        let geometry = Arc::new(display());
        machine.canvas = Some(Canvas::new(&gpu, &geometry).expect("a canvas"));
        machine.output = Some(Opened { number: 1, output: Box::new(Sink(gpu.clone())) });
        let mut frame_loop = FrameLoop::new(wiring, machine, Settings::from(&RuntimeConfig::default()));
        frame_loop.set_panel(Some(Panel { geometry }));

        let setup = setup(SESSION, AppKind::Scene);
        let block = Arc::clone(&setup.block);
        let chain = Chain::new(&gpu, &SwapchainRequest::new(32, 32, 1, RGBA8_SRGB)).expect("a swapchain");
        let views = Arc::clone(chain.views.as_ref().expect("views"));
        let image = views.get(0, 0, false).expect("an image").clone();
        let fence = gpu.create_shared_fence().expect("a fence");
        let overlay = OverlaySetup { id: PANEL, session: SESSION, key: "panel".into(), name: "panel".into(), layer: OverlayLayer::Application };
        let ahead = OverlayAnchor::Room { transform: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 1.6], [0.0, 0.0, 1.0, -1.0]], seated: false };
        let state = OverlayState { visible: true, anchor: ahead, ..OverlayState::default() };
        for command in [
            Change::Open(1, Box::new(Session::new(setup, fence))),
            Change::Scene(Some(SESSION)),
            Change::AddChain { session: SESSION, number: CHAIN, views },
            Change::AddOverlay(Box::new(Overlay::new(&overlay))),
            Change::SetOverlay(PANEL, Box::new(state)),
            Change::OverlayImage { overlay: PANEL, image, fence_value: 0, update: 1 },
        ] {
            assert!(commands.send(command.into()).is_ok(), "the loop listens");
        }
        let brake = Brake::new(&gpu);
        Self { frame_loop, brake, chain, block, index: 1, commands, _jobs: orders, _notes: said }
    }

    /// The program submits a frame that is drawn already.
    fn submit(&self, image: u32) -> u64 {
        let view = LayerView {
            image: ImageRef { swapchain: CHAIN, image, ..Default::default() },
            bounds: [0.0, 0.0, 1.0, 1.0],
            fov: [-1.0, 1.0, 1.0, -1.0],
            pose: Placement::default(),
            ..Default::default()
        };
        let mut submission = FrameSubmission::default();
        submission.push(Layer { kind: LAYER_PROJECTION, views: [view; 2], color_scale: [1.0; 4], ..Default::default() });
        self.block.submit(submission)
    }

    /// Its overlay gets another picture.
    fn replace_panel(&self, image: u32, update: u64) {
        let image = self.chain.views.as_ref().expect("views").get(image, 0, false).expect("an image").clone();
        let command = Change::OverlayImage { overlay: PANEL, image, fence_value: 0, update };
        assert!(self.commands.send(command.into()).is_ok(), "the loop listens");
    }

    /// The loop works for one refresh.
    fn refresh(&mut self) {
        self.index += 1;
        let now_ns = shared_now_ns();
        let turn = Turn { vsync: Vsync { index: self.index, time_ns: now_ns + REFRESH }, start_ns: now_ns, skipped: 0 };
        self.frame_loop.refresh(&turn, now_ns);
        // The software renderer alone can need a while on a busy PC.
        let took = Duration::from_nanos(shared_now_ns() - now_ns);
        assert!(took < Brake::PATIENCE / 2, "it waits for nobody, also not for the card: {took:?}");
    }

    /// Pictures the card was told to draw so far.
    fn pictures(&self) -> u64 {
        self.frame_loop.machine.as_ref().expect("a machine").progress.submitted()
    }

    /// Frames and changes of overlays the program has been told are done.
    fn given_back(&self) -> [u64; 2] {
        [&self.block.latched, &self.block.overlays_latched].map(|n| n.load(Ordering::Acquire))
    }

    /// Wait until the card has drawn every picture it was given.
    #[track_caller]
    fn until_idle(&self) {
        let start = Instant::now();
        let progress = &self.frame_loop.machine.as_ref().expect("a machine").progress;
        while progress.done() < progress.submitted() {
            assert!(start.elapsed() < Duration::from_secs(5), "the card never gets done");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Go on until the program has been told this.
    #[track_caller]
    fn until_given_back(&mut self, expected: [u64; 2]) {
        let start = Instant::now();
        while self.given_back() != expected {
            assert!(start.elapsed() < Duration::from_secs(5), "{:?} instead of {expected:?}", self.given_back());
            self.refresh();
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn images_are_given_back_when_the_card_has_read_them_for_the_last_time_and_not_before() {
    let mut desk = Desk::new();
    let first = desk.submit(0);
    // Nothing was shown before these, so nothing is read any more.
    desk.until_given_back([first, 1]);
    // The software renderer may still have pictures to draw; with as many as
    // the loop allows waiting, it would draw no new one to get stuck in.
    desk.until_idle();
    // The card gets stuck in the next picture, which shows the first frame
    // and the overlay's first picture once more.
    desk.brake.hold();
    let before = desk.pictures();
    desk.refresh();
    let second = desk.submit(1);
    desk.replace_panel(1, 2);
    for _ in 0..20 {
        desk.refresh();
        std::thread::sleep(Duration::from_millis(2));
    }
    let stats = desk.block.stats.load();
    assert_eq!(stats.shown, second, "it was taken over");
    assert_eq!(desk.given_back(), [first, 1], "the card isn't done with the older ones");
    assert!(desk.pictures() - before <= MOST_PENDING, "a card that is stuck gets no more and more to do");
    desk.brake.release();
    desk.until_given_back([second, 2]);
}

/// A program with as much to draw as fits into a refresh would wait for them.
#[test]
fn images_do_not_wait_for_the_next_refresh_to_be_given_back() {
    let mut desk = Desk::new();
    let first = desk.submit(0);
    desk.until_given_back([first, 1]);
    desk.until_idle();
    desk.brake.hold();
    desk.refresh();
    let second = desk.submit(1);
    desk.refresh();
    assert_eq!(desk.given_back(), [first, 1], "the card isn't done with the first one");
    desk.brake.release();
    let block = Arc::clone(&desk.block);
    let given_back = std::thread::spawn(move || {
        let start = Instant::now();
        while block.latched.load(Ordering::Acquire) != second {
            if start.elapsed() > Duration::from_secs(5) {
                return u64::MAX;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        shared_now_ns()
    });
    // The next refresh is far away.
    let next_ns = shared_now_ns() + 2_000_000_000;
    desk.frame_loop.sleep_until(next_ns);
    let given_back_ns = given_back.join().expect("it only looks");
    assert!(given_back_ns < next_ns - 500_000_000, "it came back {} ms before the refresh", next_ns.saturating_sub(given_back_ns) / 1_000_000);
}
