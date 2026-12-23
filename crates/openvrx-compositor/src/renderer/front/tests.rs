//! The whole compositor, but without the session manager: the tests play its
//! part, that of the programs, and that of a driver that takes the pictures.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use openvrx_config::OutputChoice;
use openvrx_core::display::HeadsetOutput;
use openvrx_core::events::EventBus;
use openvrx_core::registry::DeviceRegistry;
use openvrx_ipc::session::{AppKind, OverlayAnchor};
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::shared::{
    DevicePose, FrameSubmission, ImageRef, Layer, LayerView, NamedEvent, Placement, RuntimeBlock, SessionBlock, SessionState, SharedBlock, DEVICE_ACTIVE,
    DEVICE_CONNECTED, DEVICE_POSE_VALID, LAYER_PROJECTION,
};
use windows::Win32::Graphics::Direct3D11::{ID3D11Fence, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;

use super::*;
use crate::api::{CompositorEvent, OverlayLayer};
use crate::gpu::{cards, handle, AdapterChoice};
use crate::ledger::tests::setup;
use crate::renderer::output::fakes::{Direct, Screen, Taken};
use crate::renderer::output::first_monitor;
use crate::renderer::paint::tests::bench::{close, display, facing, SIDE};
use crate::renderer::paint::tools::target_view;

const LONG: Duration = Duration::from_secs(10);
const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];

/// The compositor and a headset whose driver takes its pictures.
struct House {
    renderer: Arc<Renderer>,
    /// Where the devices are.
    runtime: Arc<SharedBlock<RuntimeBlock>>,
    screen: Arc<Screen>,
    driver: Arc<Direct>,
    pictures: Receiver<Taken>,
    /// Every refresh of the driver's display.  It doesn't wait for any when
    /// this is gone.
    refresh: Option<Sender<()>>,
    events: Receiver<CompositorEvent>,
}

/// What the session manager would give the compositor, and what that says.
fn services() -> (CompositorServices, Receiver<CompositorEvent>) {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let name = format!("Local\\OpenVRX.house.{}.{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed));
    let (sender, events) = channel();
    let sender = Mutex::new(sender);
    let services = CompositorServices {
        runtime: Arc::new(SharedBlock::<RuntimeBlock>::create(&name).expect("shared memory")),
        mirror: None,
        registry: Arc::new(DeviceRegistry::new(EventBus::new())),
        // Nobody listens any more at the end of a test.
        events: Arc::new(move |event| drop(lock(&sender).send(event))),
    };
    (services, events)
}

impl House {
    fn new() -> Self {
        Self::with(AdapterChoice::Software, None)
    }

    /// The compositor starts on the software renderer, the driver works with
    /// this card, and says that it is the one with the LUID `named`.
    fn with(card: AdapterChoice, named: Option<u64>) -> Self {
        let (services, events) = services();
        let runtime = Arc::clone(&services.runtime);
        let options = RendererOptions { adapter: AdapterChoice::Software, assets: None, debug: true };
        let renderer = Renderer::start(services, options).expect("the compositor starts");
        let (driver, pictures, refresh) = Direct::new(card);
        let screen = Screen::new(Arc::new(display()), HeadsetOutput::DriverDirect(Arc::clone(&driver) as _));
        *lock(&screen.card) = named;
        renderer.set_headset(Some(Headset { name: "Fake".into(), display: Arc::clone(&screen) as _ }));
        Self { renderer, runtime, screen, driver, pictures, refresh: Some(refresh), events }
    }

    /// With a driver that never waits for its display.
    fn fast() -> Self {
        let mut house = Self::new();
        house.refresh = None;
        house
    }

    /// Wait for a picture that is as wanted.
    #[track_caller]
    fn see(&self, what: &str, wanted: impl FnMut(&Taken) -> bool) -> Taken {
        see(&self.pictures, what, wanted)
    }

    /// Wait until the compositor says something about itself.
    #[track_caller]
    fn hear(&self, what: &str, wanted: impl Fn(&CompositorStatus) -> bool) {
        hear(&self.renderer, what, wanted);
    }
}

#[track_caller]
fn hear(renderer: &Renderer, what: &str, wanted: impl Fn(&CompositorStatus) -> bool) {
    let start = Instant::now();
    while !wanted(&renderer.status()) {
        assert!(start.elapsed() < LONG, "never heard: {what}; {:?}", renderer.status());
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[track_caller]
fn see(pictures: &Receiver<Taken>, what: &str, mut wanted: impl FnMut(&Taken) -> bool) -> Taken {
    let end = Instant::now() + LONG;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let taken = pictures.recv_timeout(left).unwrap_or_else(|_| panic!("never seen: {what}"));
        if wanted(&taken) {
            return taken;
        }
    }
}

/// A program with a graphics device of its own.
struct Guest {
    id: u32,
    gpu: Gpu,
    fence: ID3D11Fence,
    block: Arc<SharedBlock<SessionBlock>>,
    frame_event: Arc<NamedEvent>,
}

impl Guest {
    fn enter(renderer: &Renderer, id: u32, kind: AppKind) -> Result<Self, ApiError> {
        let setup = setup(id, kind);
        let (block, frame_event) = (Arc::clone(&setup.block), Arc::clone(&setup.frame_event));
        block.state.store(SessionState::Visible as u32, Ordering::Release);
        let name = renderer.open_session(setup)?;
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("a device");
        let mut fence = None;
        // SAFETY: plain COM call with the handle of a fence that exists as
        // long as the session does.
        unsafe { gpu.device.OpenSharedFence(handle(name), &mut fence) }.expect("the fence opens");
        Ok(Self { id, gpu, fence: fence.expect("a fence"), block, frame_event })
    }

    /// Swapchains of one image, each filled with a colour.  Returns the value
    /// the fence reaches when all are.
    fn paint(&self, renderer: &Renderer, chains: impl IntoIterator<Item = (u32, [u8; 3])>) -> u64 {
        for (number, color) in chains {
            let request = SwapchainRequest { images: 1, ..SwapchainRequest::new(8, 8, 1, formats::RGBA8_SRGB) };
            let images = renderer.create_swapchain(self.id, number, &request).expect("a swapchain");
            let [red, green, blue] = color.map(|c| f32::from(c) / 255.0);
            // SAFETY: plain COM calls; the handle exists as long as the
            // swapchain does.
            unsafe {
                let texture: ID3D11Texture2D = self.gpu.device.OpenSharedResource1(handle(images.handles[0])).expect("the texture opens");
                let view = target_view(&self.gpu, &texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1).expect("a view");
                self.gpu.context.ClearRenderTargetView(&view, &[red, green, blue, 1.0]);
            }
        }
        // SAFETY: plain COM calls on the context of this thread.
        unsafe {
            let value = self.fence.GetCompletedValue() + 1;
            self.gpu.context.Signal(&self.fence, value).expect("the fence can be signalled");
            self.gpu.context.Flush();
            value
        }
    }

    /// A square one metre ahead of somebody who stands in the middle of the
    /// room, `size` pixels wide, with its middle at this pixel.
    fn panel(&self, renderer: &Renderer, id: u32, middle: [f32; 2], size: f32) {
        let name = format!("panel.{id}");
        renderer.create_overlay(OverlaySetup { id, session: self.id, key: name.clone(), name, layer: OverlayLayer::Application });
        self.move_panel(renderer, id, middle, size);
    }

    fn move_panel(&self, renderer: &Renderer, id: u32, [x, y]: [f32; 2], size: f32) {
        // A pixel is a hundredth of the distance.
        let half = SIDE as f32 / 2.0;
        let transform = [[1.0, 0.0, 0.0, (x - half) / 100.0], [0.0, 1.0, 0.0, 1.6 + (half - y) / 100.0], [0.0, 0.0, 1.0, -1.0]];
        let anchor = OverlayAnchor::Room { transform, seated: false };
        renderer.set_overlay(id, OverlayState { visible: true, width_m: size / 100.0, anchor, ..OverlayState::default() });
    }

    /// Deliver a frame that shows a swapchain to both eyes, drawn for eyes
    /// at `eye`.
    fn submit(&self, swapchain: u32, fence_value: u64, eye: Placement) {
        let image = ImageRef { swapchain, ..ImageRef::default() };
        let view = LayerView { image, bounds: [0.0, 0.0, 1.0, 1.0], fov: [-1.0, 1.0, 1.0, -1.0], pose: eye, ..LayerView::default() };
        let mut submission = FrameSubmission { fence_value, ..FrameSubmission::default() };
        submission.push(Layer { kind: LAYER_PROJECTION, views: [view; 2], color_scale: [1.0; 4], ..Layer::default() });
        self.block.submit(submission);
    }

    fn show(&self, renderer: &Renderer, overlay: u32, swapchain: u32, fence_value: u64, update: u64) {
        let image = OverlayImage { swapchain, image: 0, slice: 0, fence_value, update };
        renderer.set_overlay_image(overlay, image).expect("the picture is taken");
    }

    /// Begin frames as they come, for a while.  Returns how many came.
    fn count_tickets(&self, time: Duration) -> u64 {
        let (start, first) = (Instant::now(), self.block.ticket.load().index);
        let mut last = first;
        while start.elapsed() < time {
            self.frame_event.wait(Duration::from_millis(50));
            last = self.block.ticket.load().index;
            self.block.begun.store(last, Ordering::Release);
        }
        last - first
    }
}

/// A headset whose driver takes the pictures turns them itself, and has to
/// know what they were drawn for, not where the head is by now.
#[test]
fn a_driver_is_told_the_pose_a_frame_was_drawn_for() {
    let house = House::fast();
    let renderer = &house.renderer;
    let now = facing(0.5, 0.0);
    let headset = &house.runtime.devices[0];
    headset.class.store(1, Ordering::Release);
    let flags = DEVICE_CONNECTED | DEVICE_ACTIVE | DEVICE_POSE_VALID;
    headset.pose.store(DevicePose { timestamp_ns: shared_now_ns(), placement: now, flags, ..DevicePose::default() });
    let told = |taken: &Taken, pose: &Placement| taken.layer.iter().all(|eye| Placement::from_rows(&eye.head_pose).rotation().angle_between(pose.rotation()) < 1e-3);
    house.see("the head without any program", |taken| told(taken, &now));

    let guest = Guest::enter(renderer, 1, AppKind::Scene).expect("a session");
    renderer.show_scene(Some(1));
    let drawn = guest.paint(renderer, [(1, GREEN)]);
    let earlier = facing(0.4, 0.1);
    // Its image isn't turned here: the headset does that.  The program goes
    // on drawing, because a single frame leads only for a moment, which a
    // busy computer can miss.
    house.see("the frame with its own pose", |taken| {
        guest.submit(1, drawn, earlier);
        told(taken, &earlier)
    });
    // The program stops: what moves with the head has to move again.
    let start = Instant::now();
    house.see("the newest pose again", |taken| told(taken, &now));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn hundreds_of_overlays_are_all_seen_and_can_all_change() {
    const COLUMNS: u32 = 20;
    const ROWS: u32 = 15;
    const ALL: u32 = COLUMNS * ROWS;
    let house = House::fast();
    let renderer = &house.renderer;
    let guest = Guest::enter(renderer, 1, AppKind::Overlay).expect("a session");
    // Every colour but black, and never the same next to each other.
    let color = |i: u32| [1, 2, 4].map(|bit| if (i % 7 + 1) & bit != 0 { 255 } else { 0 });
    let middle = |i: u32| [5 + i % COLUMNS * 10, 6 + i / COLUMNS * 13];
    let drawn = guest.paint(renderer, (0..ALL + 7).map(|i| (i + 1, color(i))));
    for i in 0..ALL {
        guest.panel(renderer, i + 1, middle(i).map(|p| p as f32 + 0.5), 8.0);
        guest.show(renderer, i + 1, i + 1, drawn, u64::from(i) + 1);
    }
    let count = |taken: &Taken, shift: u32| {
        let right = |eye: usize, i: u32| {
            let [x, y] = middle(i);
            taken.pixels[eye].at(x, y) == color(i + shift)
        };
        (0..ALL).filter(|i| right(0, *i) && right(1, *i)).count() as u32
    };
    house.see("every overlay", |taken| count(taken, 0) == ALL);
    // All of them get other pictures at once, some of them twice.
    for i in 0..ALL {
        if i % 10 == 0 {
            guest.show(renderer, i + 1, i + 1, drawn, u64::from(ALL + i) + 1);
        }
        guest.show(renderer, i + 1, ALL + i % 7 + 1, drawn, u64::from(ALL + i) + 1);
    }
    let changed = |taken: &Taken| {
        let [x, y] = middle(0);
        taken.pixels[0].at(x, y) != color(0)
    };
    let taken = house.see("other pictures", |taken| changed(taken) && count(taken, 0) == 0);
    for i in 0..ALL {
        let [x, y] = middle(i);
        close(taken.pixels[1].at(x, y), color(ALL + i % 7), 0);
    }
    let start = Instant::now();
    while guest.block.overlays_latched.load(Ordering::Acquire) != u64::from(2 * ALL) {
        assert!(start.elapsed() < LONG, "the program never hears that the old pictures are free");
        std::thread::sleep(Duration::from_millis(2));
    }
    // For whoever wants to know; the software renderer is no measure.
    let timings = renderer.frame_timing(0).0;
    let mut times: Vec<f32> = timings.iter().rev().take(10).map(|t| t.compositor_cpu_ms).collect();
    times.sort_by(f32::total_cmp);
    // On a busy machine no frame may have been timed yet.
    match times.get(times.len() / 2) {
        Some(middle) => eprintln!("{ALL} overlays: {middle:.2} ms of the processor's time"),
        None => eprintln!("{ALL} overlays: no frame has been timed yet"),
    }
}

/// Covers a small corner of the desktop for about two seconds.
#[test]
fn a_monitor_sets_the_pace_also_when_the_headset_says_something_else() {
    let Some((monitor, refresh_ns)) = first_monitor() else { return eprintln!("skipped: there is no monitor") };
    let (services, _events) = services();
    let renderer = match Renderer::start(services, RendererOptions::default()) {
        Ok(renderer) => renderer,
        Err(error) => return eprintln!("skipped: there is no graphics card to try it on ({error})"),
    };
    renderer.configure(&RuntimeConfig { output: OutputChoice::Monitor(monitor.clone()), ..RuntimeConfig::default() });
    // Never the rate of the monitor.
    let geometry = DisplayGeometry { refresh_hz: (0.8e9 / refresh_ns as f64) as f32, ..display() };
    renderer.set_headset(Some(Headset { name: "Fake".into(), display: Screen::new(Arc::new(geometry), HeadsetOutput::Display) }));
    hear(&renderer, "that the monitor shows it", |status| status.presenting);
    let status = renderer.status();
    let hz = 1e9 / refresh_ns as f64;
    assert_eq!(status.output, format!("Monitor {monitor}"));
    assert!((f64::from(status.refresh_hz) - hz).abs() < 0.1, "{status:?}");

    std::thread::sleep(Duration::from_nanos(refresh_ns * 200));
    let timings = renderer.frame_timing(0).0;
    let last = &timings[timings.len().saturating_sub(100)..];
    // Refreshes from one picture to the next; a busy PC skips some.
    let steps: Vec<f64> = last.windows(2).map(|t| (t[1].at_ms - t[0].at_ms) * hz / 1000.0).collect();
    let even = steps.iter().filter(|s| (*s - s.round()).abs() < 0.05).count();
    let mut ages: Vec<f32> = last.iter().map(|t| t.pose_age_ms).collect();
    ages.sort_by(f32::total_cmp);
    eprintln!(
        "{} refreshes at {hz:.2} Hz, {even} of them evenly, {} missed, head poses usually {:.1} ms old",
        steps.len(),
        last.iter().map(|t| t.missed).sum::<u32>(),
        ages[ages.len() / 2],
    );
    assert!(steps.len() > 50 && even * 10 > steps.len() * 9, "it doesn't work at the rate of the monitor: {steps:.3?}");
}

#[test]
fn a_driver_that_hangs_holds_nobody_up_and_is_named() {
    let mut house = House::new();
    let guest = Guest::enter(&house.renderer, 1, AppKind::Overlay).expect("a session");
    house.see("the first picture", |_| true);
    // Its display never refreshes again.
    house.hear("that the driver hangs", |status| status.problem.as_ref().is_some_and(|p| p.contains("The driver of the Fake doesn't answer")));
    assert!(!house.renderer.status().presenting);
    let tickets = guest.count_tickets(Duration::from_secs(1));
    assert!((75..=100).contains(&tickets), "{tickets} tickets in a second, at 90 Hz");
    let start = Instant::now();
    house.renderer.shutdown();
    let took = start.elapsed();
    assert!(took < Duration::from_secs(2), "shutting down took {took:?}");
    house.refresh = None;
}

/// Its display refreshes as the driver wants, whatever the user has chosen.
#[test]
fn a_driver_keeps_its_textures_when_another_refresh_rate_is_chosen() {
    let house = House::fast();
    house.see("the first picture", |_| true);
    let geometry = DisplayGeometry { refresh_hz: 72.0, wanted_hz: Some(144.0), ..display() };
    let (other, pictures, refresh) = Direct::new(AdapterChoice::Software);
    drop(refresh);
    let headset = |output| Headset { name: "Fake".into(), display: Screen::new(Arc::new(geometry.clone()), output) };
    house.renderer.set_headset(Some(headset(HeadsetOutput::DriverDirect(Arc::clone(&house.driver) as _))));
    house.hear("the new rate", |status| status.refresh_hz == 72.0);
    // Everything about the display happens in order, so what came before is
    // done once another driver gets the pictures.
    house.renderer.set_headset(Some(headset(HeadsetOutput::DriverDirect(Arc::clone(&other) as _))));
    see(&pictures, "a picture at the other one", |_| true);
    assert_eq!(house.driver.made(), 2, "one set for each eye, made once");
}

#[test]
fn a_driver_that_starts_over_is_followed() {
    let house = House::fast();
    house.see("the first picture", |_| true);
    let (other, pictures, refresh) = Direct::new(AdapterChoice::Software);
    drop(refresh);
    *lock(&house.screen.output) = HeadsetOutput::DriverDirect(Arc::clone(&other) as _);
    see(&pictures, "a picture at the new one", |_| true);
    assert_eq!((house.driver.sets(), other.sets()), (0, 2), "the old one has its textures back");
    house.renderer.set_headset(None);
    house.hear("that the headset is gone", |status| status.problem.as_deref() == Some("No headset is connected."));
    let start = Instant::now();
    while other.sets() != 0 {
        assert!(start.elapsed() < LONG, "it never gets them back");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The software renderer and a graphics card stand for the two cards of a
/// laptop: neither can open what the other has made.
#[test]
fn the_compositor_draws_on_the_card_of_the_drivers_textures_whatever_card_it_names() {
    let cards = cards().expect("Windows lists the cards");
    let Some(card) = cards.iter().find(|card| !card.made_up) else { return eprintln!("skipped: there is no graphics card") };
    let gets_pictures = |on: AdapterChoice, named: Option<u64>| {
        let mut house = House::with(on, named);
        house.refresh = None;
        house.see("a picture", |_| true);
        house.hear("that all is well", |status| status.presenting && status.problem.is_none());
    };
    // Its textures are where the compositor draws already.
    gets_pictures(AdapterChoice::Software, Some(card.luid));
    // They are on another card, and it names that one, another one or none.
    let others = cards.iter().map(|card| Some(card.luid));
    others.chain([None]).for_each(|named| gets_pictures(AdapterChoice::Luid(card.luid), named));
}

#[test]
fn a_display_too_large_for_the_graphics_card_is_named() {
    let house = House::fast();
    house.see("the first picture", |_| true);
    let connect = |display: Arc<Screen>| house.renderer.set_headset(Some(Headset { name: "Fake".into(), display }));
    // Wider than any texture can be.
    let huge = DisplayGeometry { recommended_size: [20_000, 1000], ..display() };
    connect(Screen::new(Arc::new(huge), HeadsetOutput::DriverDirect(Arc::clone(&house.driver) as _)));
    house.hear("what is wrong", |status| status.problem.as_ref().is_some_and(|p| p.contains("no room for images of 20000x1000 pixels")));
    assert!(!house.renderer.status().presenting);
    connect(Arc::clone(&house.screen));
    house.hear("that all is well", |status| status.presenting && status.problem.is_none());
}

#[test]
fn everything_comes_back_after_the_graphics_device_was_lost() {
    let house = House::fast();
    let renderer = &house.renderer;
    let middle = |taken: &Taken| taken.pixels[0].at(SIDE / 2, SIDE / 2);
    let guest = Guest::enter(renderer, 1, AppKind::Overlay).expect("a session");
    let drawn = guest.paint(renderer, [(1, RED)]);
    guest.panel(renderer, 1, [100.0, 100.0], 40.0);
    guest.show(renderer, 1, 1, drawn, 1);
    house.see("the overlay", |taken| middle(taken) == RED);

    renderer.lose_device();
    let end = Instant::now() + LONG;
    let mut problems = Vec::new();
    let reason = loop {
        match house.events.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(CompositorEvent::SessionLost { session: 1, reason }) => break reason,
            Ok(_) => problems.extend(renderer.status().problem),
            Err(_) => panic!("nobody says that the session is lost"),
        }
    };
    assert!(reason.contains("graphics device was lost"), "{reason}");
    // Its textures went with the device, so it can't go on.
    let request = SwapchainRequest::new(8, 8, 1, formats::RGBA8_SRGB);
    let start = Instant::now();
    let error = loop {
        // Until everybody knows; a device that is really gone makes none.
        match renderer.create_swapchain(1, 2, &request) {
            Ok(_) => assert!(start.elapsed() < LONG, "the session goes on without its device"),
            Err(error) => break error,
        }
    };
    assert!(matches!(error.code, AppErrorCode::NoSession | AppErrorCode::NoCompositor), "{error:?}");
    renderer.close_session(1);

    // A new one finds everything as it was.
    let start = Instant::now();
    let guest = loop {
        match Guest::enter(renderer, 2, AppKind::Overlay) {
            Ok(guest) => break guest,
            Err(error) => assert_eq!(error.code, AppErrorCode::NoCompositor),
        }
        assert!(start.elapsed() < LONG, "there is never another device");
        std::thread::sleep(Duration::from_millis(2));
    };
    let drawn = guest.paint(renderer, [(1, GREEN)]);
    guest.panel(renderer, 2, [100.0, 100.0], 40.0);
    guest.show(renderer, 2, 1, drawn, 1);
    house.see("its overlay", |taken| middle(taken) == GREEN);
    house.hear("that all is well", |status| status.presenting && status.problem.is_none());
    assert_eq!(house.driver.sets(), 2, "it has the textures of the old device back");
    while let Ok(event) = house.events.try_recv() {
        assert!(!matches!(event, CompositorEvent::SessionLost { session: 2, .. }), "the new session has nothing to do with it");
    }
}
