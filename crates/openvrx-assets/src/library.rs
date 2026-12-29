//! A cache of icons and render models that loads in the background.
//!
//! Front-ends ask for an asset every frame; the first request queues a load
//! on a worker thread and returns [`Slot::Loading`].  When the load finishes
//! the waker (for example egui's `request_repaint`) is called, and later
//! requests return [`Slot::Ready`] or [`Slot::Missing`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, RwLock};

use crate::icons::{IconRequest, IconSource};
use crate::model::RenderModel;
use crate::steamvr::SteamVrInstall;
use crate::Rgba;

/// State of a requested asset.
#[derive(Debug, Clone)]
pub enum Slot<T> {
    /// Queued or loading.
    Loading,
    /// Loaded.
    Ready(Arc<T>),
    /// Not available, with the reason.
    Missing(String),
}

impl<T> Slot<T> {
    /// The asset, if loaded.
    pub fn ready(&self) -> Option<&Arc<T>> {
        match self {
            Slot::Ready(t) => Some(t),
            _ => None,
        }
    }
}

/// A decoded, resized status icon.
#[derive(Debug, Clone)]
pub struct IconImage {
    /// Pixels at the requested height.
    pub image: Rgba,
    /// The file it came from.
    pub source: IconSource,
    /// Size of the source file in pixels.
    pub source_size: (u32, u32),
    /// It is the picture the user chose, and not an icon of a driver.
    pub own: bool,
}

type IconKey = (IconRequest, u32);

enum Job {
    Icon(IconKey),
    Model(String),
}

type Waker = Box<dyn Fn() + Send + Sync>;

struct Shared {
    install: RwLock<Arc<SteamVrInstall>>,
    icons: Mutex<HashMap<IconKey, Slot<IconImage>>>,
    models: Mutex<HashMap<String, Slot<RenderModel>>>,
    waker: RwLock<Option<Waker>>,
    generation: AtomicU64,
}

impl Shared {
    fn wake(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        if let Ok(w) = self.waker.read() {
            if let Some(w) = w.as_ref() {
                w();
            }
        }
    }
}

/// The asset cache.
pub struct AssetLibrary {
    shared: Arc<Shared>,
    icon_jobs: Sender<Job>,
    model_jobs: Sender<Job>,
}

fn load_icon(install: &SteamVrInstall, key: &IconKey) -> Slot<IconImage> {
    let (req, height) = key;
    if let Some(picture) = &req.own {
        match crate::own_picture::load(picture, (*height).clamp(8, 512)) {
            Ok(image) => {
                let source_size = (image.width, image.height);
                let source = IconSource { path: picture.path.clone(), state: req.state, origin: "user".into() };
                return Slot::Ready(Arc::new(IconImage { image, source, source_size, own: true }));
            }
            // The driver's stands in, so that the device doesn't disappear.
            Err(why) => tracing::warn!(error = %why, "the user's picture for a device can't be shown"),
        }
    }
    let Some(source) = install.find_icon(req) else {
        return Slot::Missing(format!(
            "no {:?} icon for driver {:?}",
            req.kind,
            req.driver.as_deref().unwrap_or("-")
        ));
    };
    let h = (*height).clamp(8, 512);
    // At the size an icon was drawn for, its ordinary file is sharper than a
    // shrunken high-resolution one.
    if let Some(path) = source.plain_variant(&install.files) {
        if let Some(img) = install.files.image(&path).ok().filter(|img| img.height == h) {
            let source_size = (img.width, img.height);
            return Slot::Ready(Arc::new(IconImage { image: img, source: IconSource { path, ..source }, source_size, own: false }));
        }
    }
    match install.files.image(&source.path) {
        Ok(img) => {
            let w =
                ((img.width as f32 * h as f32 / img.height.max(1) as f32).round() as u32).max(1);
            let source_size = (img.width, img.height);
            Slot::Ready(Arc::new(IconImage {
                image: img.resized(w, h),
                source,
                source_size,
                own: false,
            }))
        }
        Err(e) => Slot::Missing(e.to_string()),
    }
}

fn load_model(install: &SteamVrInstall, name: &str) -> Slot<RenderModel> {
    let Some((folder, bare)) = install.find_render_model(name) else {
        return Slot::Missing(format!("render model {name} is not installed"));
    };
    match install.files.model(&folder, &bare) {
        Ok(m) => {
            for w in &m.warnings {
                tracing::warn!("render model {name}: {w}");
            }
            Slot::Ready(Arc::new(m))
        }
        Err(e) => {
            tracing::warn!("render model {name}: {e}");
            Slot::Missing(e.to_string())
        }
    }
}

impl AssetLibrary {
    /// A library over `install`, with worker threads for icons (one) and
    /// render models (up to four: big textures take a while to decode).
    pub fn new(install: SteamVrInstall) -> AssetLibrary {
        let shared = Arc::new(Shared {
            install: RwLock::new(Arc::new(install)),
            icons: Mutex::new(HashMap::new()),
            models: Mutex::new(HashMap::new()),
            waker: RwLock::new(None),
            generation: AtomicU64::new(0),
        });
        let spawn = |name: &str, threads: usize| {
            let (tx, rx) = channel::<Job>();
            let rx = Arc::new(Mutex::new(rx));
            let mut started = 0;
            for i in 0..threads {
                let shared = shared.clone();
                let rx = rx.clone();
                let spawned = std::thread::Builder::new()
                    .name(format!("{name}-{i}"))
                    .spawn(move || loop {
                        // Hold the queue only while taking a job, not while loading it.
                        let job = match rx.lock() {
                            Ok(rx) => rx.recv(),
                            Err(_) => break,
                        };
                        let Ok(job) = job else { break };
                        {
                            let install =
                                shared.install.read().map(|i| i.clone()).unwrap_or_default();
                            match job {
                                Job::Icon(key) => {
                                    let slot = load_icon(&install, &key);
                                    if let Ok(mut m) = shared.icons.lock() {
                                        m.insert(key, slot);
                                    }
                                }
                                Job::Model(name) => {
                                    let slot = load_model(&install, &name);
                                    if let Ok(mut m) = shared.models.lock() {
                                        m.insert(name, slot);
                                    }
                                }
                            }
                            shared.wake();
                        }
                    });
                match spawned {
                    Ok(_) => started += 1,
                    Err(e) => tracing::error!("cannot start asset loader thread: {e}"),
                }
            }
            if started == 0 {
                tracing::error!(
                    "no {name} loader thread could start; those assets will be reported missing"
                );
            }
            tx
        };
        let model_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(1, 4);
        let icon_jobs = spawn("openvrx-icons", 1);
        let model_jobs = spawn("openvrx-models", model_threads);
        AssetLibrary {
            shared,
            icon_jobs,
            model_jobs,
        }
    }

    /// Call `waker` whenever an asset finishes loading.
    pub fn set_waker(&self, waker: impl Fn() + Send + Sync + 'static) {
        if let Ok(mut w) = self.shared.waker.write() {
            *w = Some(Box::new(waker));
        }
    }

    /// Increases every time an asset finishes loading.
    pub fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::Relaxed)
    }

    /// The SteamVR install being used.
    pub fn install(&self) -> Arc<SteamVrInstall> {
        self.shared
            .install
            .read()
            .map(|i| i.clone())
            .unwrap_or_default()
    }

    /// Replace the install (after a rescan) and forget everything cached.
    pub fn set_install(&self, install: SteamVrInstall) {
        if let Ok(mut i) = self.shared.install.write() {
            *i = Arc::new(install);
        }
        if let Ok(mut m) = self.shared.icons.lock() {
            m.clear();
        }
        if let Ok(mut m) = self.shared.models.lock() {
            m.clear();
        }
        self.shared.wake();
    }

    /// A status icon scaled to `height_px` (aspect ratio kept).
    pub fn icon(&self, req: &IconRequest, height_px: u32) -> Slot<IconImage> {
        let key = (req.clone(), height_px);
        let Ok(mut map) = self.shared.icons.lock() else {
            return Slot::Missing("asset cache unavailable".into());
        };
        if let Some(slot) = map.get(&key) {
            return slot.clone();
        }
        map.insert(key.clone(), Slot::Loading);
        drop(map);
        if self.icon_jobs.send(Job::Icon(key)).is_err() {
            return Slot::Missing("asset loader stopped".into());
        }
        Slot::Loading
    }

    /// A render model by name: `{driver}name`, `{driver}/rendermodels/name`,
    /// a bare SteamVR model name or the full path of a model's folder.
    pub fn model(&self, name: &str) -> Slot<RenderModel> {
        let Ok(mut map) = self.shared.models.lock() else {
            return Slot::Missing("asset cache unavailable".into());
        };
        if let Some(slot) = map.get(name) {
            return slot.clone();
        }
        map.insert(name.to_owned(), Slot::Loading);
        drop(map);
        if self.model_jobs.send(Job::Model(name.to_owned())).is_err() {
            return Slot::Missing("asset loader stopped".into());
        }
        Slot::Loading
    }

    /// Block until `name` is loaded (tests and command-line tools).
    pub fn model_blocking(&self, name: &str) -> Slot<RenderModel> {
        load_model(&self.install(), name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::{IconKind, IconState};

    #[test]
    fn loads_in_the_background_and_wakes() {
        let lib = AssetLibrary::new(SteamVrInstall::default());
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        lib.set_waker(move || {
            let _ = tx.lock().unwrap().send(());
        });
        // OpenVRX has no models of its own: their old names are unknown too.
        for name in ["no_such_model", "openvrx_tracker"] {
            assert!(matches!(lib.model(name), Slot::Loading));
            while matches!(lib.model(name), Slot::Loading) {
                rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            }
            assert!(matches!(lib.model(name), Slot::Missing(_)), "{name}");
        }
        let req = IconRequest {
            driver: None,
            key: None,
            kind: IconKind::Headset,
            state: IconState::Ready,
            named: Vec::new(),
            own: None,
        };
        let _ = lib.icon(&req, 64);
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(matches!(lib.icon(&req, 64), Slot::Missing(_)));
    }
}
