//! As the VR View sees it: there is no driver on Linux that takes the pictures.

use std::path::PathBuf;
use std::sync::OnceLock;

use openvrx_config::OutputChoice;
use openvrx_core::display::{HeadsetDisplay, HeadsetOutput};
use openvrx_core::time::{shared_now_ns, Timestamp};
use openvrx_ipc::descriptors::{fetch, pass, Contents, Offers};
use openvrx_ipc::finished::Finished;
use openvrx_ipc::shared::{MirrorRequest, MIRROR_BOTH};
use openvrx_vulkan::announcer::Announcer;
use openvrx_vulkan::share;

use super::*;
use crate::gpu::{AdapterChoice, Gpu};
use crate::renderer::paint::tests::bench::Pixels;

/// A headset that only says what it is like.
struct Screen(Arc<DisplayGeometry>);

impl HeadsetDisplay for Screen {
    fn geometry(&self) -> Arc<DisplayGeometry> {
        Arc::clone(&self.0)
    }

    fn output(&self) -> HeadsetOutput {
        HeadsetOutput::Display
    }

    fn last_vsync(&self) -> Option<Timestamp> {
        None
    }
}

/// What the VR View got.
pub struct Taken {
    /// One for each eye.
    pub pixels: [Pixels; 2],
}

/// The compositor, a headset and a VR View.
pub struct House {
    pub renderer: Arc<Renderer>,
    view: Arc<SharedBlock<MirrorBlock>>,
    pub events: Receiver<CompositorEvent>,
}

impl House {
    /// Whether something shows its pictures.
    pub const PRESENTS: bool = false;

    pub fn fast() -> Self {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let name = format!("Local\\OpenVRX.house.view.{}.{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed));
        let view = Arc::new(SharedBlock::<MirrorBlock>::create(&name).expect("shared memory for the VR View"));
        view.publish();
        let (services, events) = services(Some(Arc::clone(&view)));
        let options = RendererOptions { adapter: AdapterChoice::Software, assets: None, debug: true };
        let renderer = Renderer::start(services, options).expect("the compositor starts");
        let mut config = RuntimeConfig { output: OutputChoice::Nothing, ..RuntimeConfig::default() };
        // Loading one takes a while, for nothing.
        config.environment.background = String::new();
        renderer.configure(&config);
        let house = Self { renderer, view, events };
        house.connect(display());
        house
    }

    /// Wait for a picture that is as wanted.
    #[track_caller]
    pub fn see(&self, what: &str, mut wanted: impl FnMut(&Taken) -> bool) -> Taken {
        let (asked_ns, start) = (shared_now_ns(), Instant::now());
        let (mut rgba, mut seen) = (Vec::new(), 0);
        while start.elapsed() < LONG {
            let now_ns = shared_now_ns();
            let block: &MirrorBlock = &self.view;
            block.watch(MirrorRequest { view: MIRROR_BOTH, width: SIDE * 2, height: SIDE, fps: 240, ..MirrorRequest::default() }, now_ns);
            if let Some(info) = block.read(seen, now_ns, &mut rgba) {
                seen = info.number;
                if [info.width, info.height] == [SIDE * 2, SIDE] && info.at_ns > asked_ns {
                    let texels = rgba.as_chunks::<4>().0;
                    let half = |eye: usize| texels.chunks_exact(SIDE as usize).skip(eye).step_by(2).flatten().copied().collect();
                    let taken = Taken { pixels: [0, 1].map(|eye| Pixels { size: [SIDE; 2], data: half(eye) }) };
                    if wanted(&taken) {
                        return taken;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("never seen: {what}");
    }

    /// Wait until the compositor says something about itself.
    #[track_caller]
    pub fn hear(&self, what: &str, wanted: impl Fn(&CompositorStatus) -> bool) {
        hear(&self.renderer, what, wanted);
    }

    /// The headset has another display now.
    pub fn connect(&self, geometry: DisplayGeometry) {
        self.renderer.set_headset(Some(Headset { name: "Fake".into(), display: Arc::new(Screen(Arc::new(geometry))) }));
    }
}

/// Get what the compositor has packed under this number, as a program does.
fn fetched(number: u64) -> Contents {
    static OFFERS: OnceLock<(PathBuf, Offers)> = OnceLock::new();
    let (endpoint, _) = OFFERS.get_or_init(|| {
        let endpoint = std::env::temp_dir().join(format!("openvrx-house-{}.sock", std::process::id()));
        let offers = Offers::open_for_runtime(&endpoint).expect("a socket");
        (endpoint, offers)
    });
    let remote = pass(std::process::id(), number).expect("it is offered");
    fetch(endpoint, remote, LONG).expect("it arrives")
}

/// What a program draws with.
pub struct Brush {
    gpu: Gpu,
    announcer: Announcer,
    signalled: Mutex<u64>,
}

impl Brush {
    /// For a program with this fence.
    pub fn new(fence: u64) -> Self {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("a device");
        let finished = Finished::open(fetched(fence).descriptor).expect("the fence opens");
        let announcer = Announcer::new(&gpu.device, finished).expect("an announcer");
        Self { gpu, announcer, signalled: Mutex::new(0) }
    }

    /// Fill a texture of the compositor with a colour.
    pub fn fill(&self, number: u64, color: [u8; 3]) {
        let image = share::open(&self.gpu.device, fetched(number)).expect("the texture opens");
        let [red, green, blue] = color.map(|c| f32::from(c) / 255.0);
        self.gpu.context.fill(&image, [red, green, blue, 1.0]);
    }

    /// Hand everything over.  Returns the number the fence reaches then.
    pub fn signal(&self) -> u64 {
        self.gpu.context.flush().expect("the card has it");
        let mut signalled = lock(&self.signalled);
        *signalled += 1;
        self.announcer.signal(*signalled).expect("the fence can be signalled");
        *signalled
    }
}

#[test]
fn programs_get_tickets_at_the_pace_of_the_headset_without_any_display() {
    let house = House::fast();
    house.see("a picture", |_| true);
    let guest = Guest::enter(&house.renderer, 1, AppKind::Overlay).expect("a session");
    let tickets = guest.count_tickets(Duration::from_secs(1));
    assert!((75..=100).contains(&tickets), "{tickets} tickets in a second, at 90 Hz");
    let start = Instant::now();
    house.renderer.shutdown();
    let took = start.elapsed();
    assert!(took < Duration::from_secs(2), "shutting down took {took:?}");
}
