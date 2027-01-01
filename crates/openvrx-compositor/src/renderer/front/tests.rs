//! The whole compositor, but without the session manager: the tests play its
//! part and that of the programs.  On Windows they also play a driver that takes
//! the pictures; on Linux they see them as the VR View does.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use openvrx_config::ColorConfig;
use openvrx_core::events::EventBus;
use openvrx_core::registry::DeviceRegistry;
use openvrx_ipc::session::{AppKind, OverlayAnchor};
use openvrx_ipc::shared::{MirrorBlock, NamedEvent, RuntimeBlock, SessionBlock, SessionState, SharedBlock};

use super::*;
use crate::api::{CompositorEvent, OverlayLayer};
use crate::ledger::tests::setup;
use crate::renderer::paint::grade::Grade;
use crate::renderer::paint::tests::bench::{byte, close, display, SIDE};

#[cfg_attr(windows, path = "tests/windows.rs")]
#[cfg_attr(target_os = "linux", path = "tests/linux.rs")]
mod system;

use system::{Brush, House, Taken};

const LONG: Duration = Duration::from_secs(10);
const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];

/// What the session manager would give the compositor, and what that says.
fn services(mirror: Option<Arc<SharedBlock<MirrorBlock>>>) -> (CompositorServices, Receiver<CompositorEvent>) {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let name = format!("Local\\OpenVRX.house.{}.{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed));
    let (sender, events) = channel();
    let sender = Mutex::new(sender);
    let services = CompositorServices {
        runtime: Arc::new(SharedBlock::<RuntimeBlock>::create(&name).expect("shared memory")),
        mirror,
        registry: Arc::new(DeviceRegistry::new(EventBus::new())),
        // Nobody listens any more at the end of a test.
        events: Arc::new(move |event| drop(lock(&sender).send(event))),
    };
    (services, events)
}

#[track_caller]
fn hear(renderer: &Renderer, what: &str, wanted: impl Fn(&CompositorStatus) -> bool) {
    let start = Instant::now();
    while !wanted(&renderer.status()) {
        assert!(start.elapsed() < LONG, "never heard: {what}; {:?}", renderer.status());
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A program with a graphics device of its own.
struct Guest {
    id: u32,
    brush: Brush,
    block: Arc<SharedBlock<SessionBlock>>,
    frame_event: Arc<NamedEvent>,
}

impl Guest {
    fn enter(renderer: &Renderer, id: u32, kind: AppKind) -> Result<Self, ApiError> {
        let setup = setup(id, kind);
        let (block, frame_event) = (Arc::clone(&setup.block), Arc::clone(&setup.frame_event));
        block.state.store(SessionState::Visible as u32, Ordering::Release);
        let name = renderer.open_session(setup)?;
        Ok(Self { id, brush: Brush::new(name), block, frame_event })
    }

    /// Swapchains of one image, each filled with a colour.  Returns the value
    /// the fence reaches when all are.
    fn paint(&self, renderer: &Renderer, chains: impl IntoIterator<Item = (u32, [u8; 3])>) -> u64 {
        for (number, color) in chains {
            let request = SwapchainRequest { images: 1, ..SwapchainRequest::new(8, 8, 1, formats::RGBA8_SRGB) };
            let images = renderer.create_swapchain(self.id, number, &request).expect("a swapchain");
            self.brush.fill(images.handles[0], color);
        }
        self.brush.signal()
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

/// From the settings all the way to what shows the picture.
#[test]
fn the_users_colors_are_in_the_next_pictures() {
    let house = House::fast();
    let renderer = &house.renderer;
    let guest = Guest::enter(renderer, 1, AppKind::Overlay).expect("a session");
    let drawn = guest.paint(renderer, [(1, GREEN)]);
    guest.panel(renderer, 1, [100.0, 100.0], 40.0);
    guest.show(renderer, 1, 1, drawn, 1);
    let middles = |taken: &Taken| [0, 1].map(|eye| taken.pixels[eye].at(SIDE / 2, SIDE / 2));
    let mut config = RuntimeConfig::default();
    // Loading one takes a while, for nothing.
    config.environment.background = String::new();
    if !House::PRESENTS {
        config.output = openvrx_config::OutputChoice::Nothing;
    }
    // Twice would be another colour than once.
    for color in [ColorConfig::NEUTRAL, ColorConfig { brightness: 0.8, saturation: 0.5, ..ColorConfig::NEUTRAL }, ColorConfig::NEUTRAL] {
        config.compositor.color = color;
        renderer.configure(&config);
        let wanted = Grade::of(&color).map_or(GREEN, |grade| grade.applied_to([0.0, 1.0, 0.0]).map(byte));
        let near = |found: [u8; 3]| found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 1);
        house.see(&format!("{wanted:?}"), |taken| middles(taken).into_iter().all(near));
    }
}

#[test]
fn a_display_too_large_for_the_graphics_card_is_named() {
    let house = House::fast();
    house.see("the first picture", |_| true);
    // Wider than any texture can be.
    house.connect(DisplayGeometry { recommended_size: [20_000, 1000], ..display() });
    house.hear("what is wrong", |status| status.problem.as_ref().is_some_and(|p| p.contains("no room for images of 20000x1000 pixels")));
    assert!(!house.renderer.status().presenting);
    house.connect(display());
    house.hear("that all is well", |status| status.presenting == House::PRESENTS && status.problem.is_none());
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
    house.hear("that all is well", |status| status.presenting == House::PRESENTS && status.problem.is_none());
    #[cfg(windows)]
    assert_eq!(house.driver.sets(), 2, "it has the textures of the old device back");
    while let Ok(event) = house.events.try_recv() {
        assert!(!matches!(event, CompositorEvent::SessionLost { session: 2, .. }), "the new session has nothing to do with it");
    }
}
