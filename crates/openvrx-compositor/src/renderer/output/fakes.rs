//! Made-up drivers for tests that do what real ones do: they have a graphics
//! device of their own, open textures by their old shared handles, and take
//! turns with the compositor through the keyed mutex.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openvrx_core::display::{
    DisplayGeometry, DriverDirectMode, DriverFrameTiming, DriverLayerEye, HeadsetDisplay, HeadsetOutput, SwapTextureDesc, SwapTextureSet,
    VirtualDisplay,
};
use openvrx_core::time::{shared_now_ns, Timestamp};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_RESOURCE_MISC_SHARED, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIKeyedMutex, IDXGIResource};

use crate::gpu::{handle, AdapterChoice, Gpu};
use crate::renderer::paint::tests::bench::{read, Pixels};
use crate::renderer::reports::lock;

/// A headset whose driver takes pictures this way.
pub struct Screen {
    geometry: Arc<DisplayGeometry>,
    /// How it takes them at the moment.
    pub output: Mutex<HeadsetOutput>,
    /// The last refresh it has reported.
    pub vsync: Mutex<Option<Timestamp>>,
    /// The graphics card its driver asks for.
    pub card: Mutex<Option<u64>>,
}

impl Screen {
    /// One that reports no refreshes.
    pub fn new(geometry: Arc<DisplayGeometry>, output: HeadsetOutput) -> Arc<Self> {
        Arc::new(Self { geometry, output: Mutex::new(output), vsync: Mutex::default(), card: Mutex::default() })
    }
}

impl HeadsetDisplay for Screen {
    fn geometry(&self) -> Arc<DisplayGeometry> {
        Arc::clone(&self.geometry)
    }

    fn output(&self) -> HeadsetOutput {
        lock(&self.output).clone()
    }

    fn last_vsync(&self) -> Option<Timestamp> {
        *lock(&self.vsync)
    }

    fn graphics_card(&self) -> Option<u64> {
        *lock(&self.card)
    }
}

/// Take a texture's mutex like ALVR's driver does.  That waits for at most
/// 10 ms and leaves the picture out then; this one is more patient, because
/// the software renderer is slow when the PC is busy.
fn with_texture<T>(gpu: &Gpu, name: u64, work: impl FnOnce(&ID3D11Texture2D) -> T) -> Option<T> {
    let mut opened: Option<ID3D11Texture2D> = None;
    unsafe { gpu.device.OpenSharedResource(handle(name), &mut opened) }.expect("the driver's device opens the texture");
    let texture = opened.expect("a texture");
    let mutex: IDXGIKeyedMutex = texture.cast().expect("it has a keyed mutex");
    let code = unsafe { (Interface::vtable(&mutex).AcquireSync)(Interface::as_raw(&mutex), 0, 2000) };
    (code.0 == 0).then(|| {
        let result = work(&texture);
        unsafe { mutex.ReleaseSync(0) }.expect("it was taken");
        result
    })
}

#[derive(Default)]
struct Textures {
    /// Set and place of every texture by its handle.
    places: HashMap<u64, (usize, usize)>,
    sets: HashMap<usize, (Vec<ID3D11Texture2D>, u32)>,
    made: usize,
}

/// What the driver got with one picture, and when.
pub struct Taken {
    /// When it got it.
    pub at_ns: u64,
    /// What it was told about it.
    pub layer: [DriverLayerEye; 2],
    /// What was in the textures.
    pub pixels: [Pixels; 2],
}

/// A driver that shows pictures itself.
pub struct Direct {
    gpu: Mutex<Gpu>,
    textures: Mutex<Textures>,
    layer: Mutex<Option<(u64, [DriverLayerEye; 2])>>,
    taken: Mutex<Sender<Taken>>,
    /// `PostPresent` waits for this; nothing waits when it is closed.
    refresh: Mutex<Receiver<()>>,
    heard: AtomicU32,
}

impl Direct {
    /// The driver, its pictures, and what makes its display refresh.
    pub fn new(choice: AdapterChoice) -> (Arc<Self>, Receiver<Taken>, Sender<()>) {
        let (taken, pictures) = channel();
        let (refresh, waits) = channel();
        let gpu = Gpu::new(choice, false).expect("a second device");
        let driver = Self {
            gpu: Mutex::new(gpu),
            textures: Mutex::default(),
            layer: Mutex::default(),
            taken: Mutex::new(taken),
            refresh: Mutex::new(waits),
            heard: AtomicU32::default(),
        };
        (Arc::new(driver), pictures, refresh)
    }

    /// Sets of textures it has ever made.
    pub fn made(&self) -> usize {
        lock(&self.textures).made
    }

    /// Textures it has made and not got back, in sets.
    pub fn sets(&self) -> usize {
        lock(&self.textures).sets.len()
    }

    /// Pictures it was told about.
    pub fn heard(&self) -> u32 {
        self.heard.load(Ordering::Acquire)
    }
}

impl DriverDirectMode for Direct {
    fn create_textures(&self, pid: u32, desc: SwapTextureDesc) -> Option<SwapTextureSet> {
        assert_eq!((pid, desc.sample_count), (std::process::id(), 1));
        let gpu = lock(&self.gpu);
        let mut textures = lock(&self.textures);
        textures.made += 1;
        let number = textures.made;
        let mut handles = [0; 3];
        let mut set = Vec::new();
        for (i, name) in handles.iter_mut().enumerate() {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: desc.width,
                Height: desc.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT(desc.format as i32),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
                ..Default::default()
            };
            let mut texture = None;
            unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture)) }.ok()?;
            let texture: ID3D11Texture2D = texture?;
            *name = unsafe { texture.cast::<IDXGIResource>().ok()?.GetSharedHandle() }.ok()?.0 as u64;
            textures.places.insert(*name, (number, i));
            set.push(texture);
        }
        textures.sets.insert(number, (set, 0));
        Some(SwapTextureSet { handles, flags: 0 })
    }

    fn destroy_textures(&self, name: u64) {
        let mut textures = lock(&self.textures);
        let (set, _) = textures.places[&name];
        textures.places.retain(|_, (of, _)| *of != set);
        textures.sets.remove(&set);
    }

    fn destroy_all_textures(&self, _: u32) {
        panic!("there may be others of this process");
    }

    fn next_texture(&self, names: [u64; 2]) -> [u32; 2] {
        let mut textures = lock(&self.textures);
        names.map(|name| {
            let (set, _) = textures.places[&name];
            let (_, index) = textures.sets.get_mut(&set).expect("a set that exists");
            *index = (*index + 1) % 3;
            *index
        })
    }

    fn submit_layer(&self, eyes: [DriverLayerEye; 2]) {
        self.heard.fetch_add(1, Ordering::AcqRel);
        *lock(&self.layer) = Some((shared_now_ns(), eyes));
    }

    fn present(&self, sync: u64) {
        let gpu = lock(&self.gpu);
        let (at_ns, layer) = lock(&self.layer).take().expect("a layer comes first");
        let pixels = with_texture(&gpu, sync, |_| {
            let textures = lock(&self.textures);
            layer.map(|eye| {
                let (set, place) = textures.places[&eye.texture];
                read(&gpu, &textures.sets[&set].0[place])
            })
        });
        // Nobody looks any more at the end of a test.
        let _ = lock(&self.taken).send(Taken { at_ns, layer, pixels: pixels.expect("the compositor is done with the textures") });
    }

    fn post_present(&self, frames_to_throttle: u32, _: u32) {
        assert_eq!(frames_to_throttle, 0);
        // An error says that nobody makes it wait any more.
        let _ = lock(&self.refresh).recv();
    }

    fn frame_timing(&self) -> DriverFrameTiming {
        DriverFrameTiming::default()
    }
}

/// A driver that passes the finished picture on.
pub struct Passing {
    gpu: Mutex<Gpu>,
    taken: Mutex<Sender<(Pixels, u64, f64)>>,
    heard: AtomicU32,
}

impl Passing {
    /// The driver, and its pictures: the pixels, the number, and the time in
    /// seconds.
    pub fn new(choice: AdapterChoice) -> (Arc<Self>, Receiver<(Pixels, u64, f64)>) {
        let (taken, pictures) = channel();
        let gpu = Gpu::new(choice, false).expect("a second device");
        (Arc::new(Self { gpu: Mutex::new(gpu), taken: Mutex::new(taken), heard: AtomicU32::default() }), pictures)
    }

    /// Pictures it was told about.
    pub fn heard(&self) -> u32 {
        self.heard.load(Ordering::Acquire)
    }
}

impl VirtualDisplay for Passing {
    fn present(&self, image: u64, number: u64, vsync_time_secs: f64) {
        self.heard.fetch_add(1, Ordering::AcqRel);
        let gpu = lock(&self.gpu);
        let pixels = with_texture(&gpu, image, |texture| read(&gpu, texture)).expect("the compositor is done with it");
        // Nobody looks any more at the end of a test.
        let _ = lock(&self.taken).send((pixels, number, vsync_time_secs));
    }

    fn wait_for_present(&self) {
        std::thread::sleep(Duration::from_millis(2));
    }

    fn time_since_last_vsync(&self) -> Option<(f32, u64)> {
        Some((0.001, 7))
    }
}
