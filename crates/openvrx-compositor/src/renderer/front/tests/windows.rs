//! With a driver that takes the pictures, or a monitor.

use openvrx_config::OutputChoice;
use openvrx_core::display::HeadsetOutput;
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::shared::{
    DevicePose, FrameSubmission, ImageRef, Layer, LayerView, Placement, DEVICE_ACTIVE, DEVICE_CONNECTED, DEVICE_POSE_VALID, LAYER_PROJECTION,
};
use windows::Win32::Graphics::Direct3D11::{ID3D11Fence, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;

use super::*;
use crate::gpu::{cards, handle, AdapterChoice, Gpu};
use crate::renderer::output::fakes::{Direct, Screen};
use crate::renderer::output::first_monitor;
use crate::renderer::paint::tests::bench::facing;
use crate::renderer::paint::tools::target_view;

pub use crate::renderer::output::fakes::Taken;

/// The compositor and a headset whose driver takes its pictures.
pub struct House {
    pub renderer: Arc<Renderer>,
    /// Where the devices are.
    runtime: Arc<SharedBlock<RuntimeBlock>>,
    screen: Arc<Screen>,
    pub driver: Arc<Direct>,
    pictures: Receiver<Taken>,
    /// Every refresh of the driver's display.  It doesn't wait for any when
    /// this is gone.
    refresh: Option<Sender<()>>,
    pub events: Receiver<CompositorEvent>,
}

impl House {
    /// Whether something shows its pictures.
    pub const PRESENTS: bool = true;

    fn new() -> Self {
        Self::with(AdapterChoice::Software, None)
    }

    /// The compositor starts on the software renderer, the driver works with
    /// this card, and says that it is the one with the LUID `named`.
    fn with(card: AdapterChoice, named: Option<u64>) -> Self {
        let (services, events) = services(None);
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
    pub fn fast() -> Self {
        let mut house = Self::new();
        house.refresh = None;
        house
    }

    /// Wait for a picture that is as wanted.
    #[track_caller]
    pub fn see(&self, what: &str, wanted: impl FnMut(&Taken) -> bool) -> Taken {
        see(&self.pictures, what, wanted)
    }

    /// Wait until the compositor says something about itself.
    #[track_caller]
    pub fn hear(&self, what: &str, wanted: impl Fn(&CompositorStatus) -> bool) {
        hear(&self.renderer, what, wanted);
    }

    /// The headset has another display now.
    pub fn connect(&self, geometry: DisplayGeometry) {
        let display = Screen::new(Arc::new(geometry), HeadsetOutput::DriverDirect(Arc::clone(&self.driver) as _));
        self.renderer.set_headset(Some(Headset { name: "Fake".into(), display }));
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

/// What a program draws with.
pub struct Brush {
    gpu: Gpu,
    fence: ID3D11Fence,
}

impl Brush {
    /// For a program with this fence.
    pub fn new(name: u64) -> Self {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("a device");
        let mut fence = None;
        // SAFETY: plain COM call with the handle of a fence that exists as
        // long as the session does.
        unsafe { gpu.device.OpenSharedFence(handle(name), &mut fence) }.expect("the fence opens");
        Self { gpu, fence: fence.expect("a fence") }
    }

    /// Fill a texture of the compositor with a colour.
    pub fn fill(&self, name: u64, color: [u8; 3]) {
        let [red, green, blue] = color.map(|c| f32::from(c) / 255.0);
        // SAFETY: plain COM calls; the handle exists as long as the swapchain
        // does.
        unsafe {
            let texture: ID3D11Texture2D = self.gpu.device.OpenSharedResource1(handle(name)).expect("the texture opens");
            let view = target_view(&self.gpu, &texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1).expect("a view");
            self.gpu.context.ClearRenderTargetView(&view, &[red, green, blue, 1.0]);
        }
    }

    /// Hand everything over.  Returns the value the fence reaches then.
    pub fn signal(&self) -> u64 {
        // SAFETY: plain COM calls on the context of this thread.
        unsafe {
            let value = self.fence.GetCompletedValue() + 1;
            self.gpu.context.Signal(&self.fence, value).expect("the fence can be signalled");
            self.gpu.context.Flush();
            value
        }
    }
}

impl Guest {
    /// Deliver a frame that shows a swapchain to both eyes, drawn for eyes
    /// at `eye`.
    fn submit(&self, swapchain: u32, fence_value: u64, eye: Placement) {
        let image = ImageRef { swapchain, ..ImageRef::default() };
        let view = LayerView { image, bounds: [0.0, 0.0, 1.0, 1.0], fov: [-1.0, 1.0, 1.0, -1.0], pose: eye, ..LayerView::default() };
        let mut submission = FrameSubmission { fence_value, ..FrameSubmission::default() };
        submission.push(Layer { kind: LAYER_PROJECTION, views: [view; 2], color_scale: [1.0; 4], ..Layer::default() });
        self.block.submit(submission);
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

/// Covers a small corner of the desktop for about two seconds.
#[test]
fn a_monitor_sets_the_pace_also_when_the_headset_says_something_else() {
    let Some((monitor, refresh_ns)) = first_monitor() else { return eprintln!("skipped: there is no monitor") };
    let (services, _events) = services(None);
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
