//! Render models of the connected devices.
//!
//! Which model a device has is written in its properties; the files are in
//! the user's SteamVR install, its drivers or the pack made of them.  When a
//! device names none, or one that isn't there, SteamVR's generic model for
//! its kind stands in, as in SteamVR.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use openvrx_assets::generic::generic_model;
use openvrx_assets::icons::IconKind;
use openvrx_assets::library::{AssetLibrary, Slot};
use openvrx_core::device::{DeviceClass, Handedness};
use openvrx_core::properties::id::RENDER_MODEL_NAME;
use openvrx_core::registry::{DeviceEntry, DeviceRegistry};
use openvrx_ipc::shared::MAX_DEVICES;

use super::paint::models::GpuModel;
use crate::gpu::Gpu;

/// Keeps the models of the connected devices on the graphics card.
pub struct Models {
    library: Option<Arc<AssetLibrary>>,
    registry: Arc<DeviceRegistry>,
    /// Models on the card by name; `None` for those that can't be used.
    uploaded: HashMap<String, Option<Arc<GpuModel>>>,
    /// Names of the models the devices had last, as far as they are shown.
    shown: BTreeMap<u32, String>,
}

/// SteamVR's generic model for a kind of device; `None` for what isn't
/// drawn: the headset is worn, so nobody sees it.
fn stand_in(class: DeviceClass, hand: Option<Handedness>, name: Option<&str>) -> Option<&'static str> {
    generic_model(match class {
        DeviceClass::Controller if hand == Some(Handedness::Right) => IconKind::RightController,
        DeviceClass::Controller => IconKind::LeftController,
        DeviceClass::GenericTracker => IconKind::Tracker,
        DeviceClass::TrackingReference if name.is_some_and(|n| n.to_ascii_lowercase().contains("gen2")) => IconKind::BaseStation2,
        DeviceClass::TrackingReference => IconKind::BaseStation,
        _ => return None,
    })
}

impl Models {
    /// Without a library, no device is drawn.
    pub fn new(library: Option<Arc<AssetLibrary>>, registry: Arc<DeviceRegistry>) -> Self {
        Self { library, registry, uploaded: HashMap::new(), shown: BTreeMap::new() }
    }

    /// The graphics device is another one: nothing is uploaded any more.
    pub fn forget(&mut self) {
        self.uploaded.clear();
        self.shown.clear();
    }

    /// Look which devices there are and what they look like.  Returns their
    /// models when anything has changed.
    pub fn look(&mut self, gpu: &Gpu) -> Option<BTreeMap<u32, Arc<GpuModel>>> {
        let mut shown = BTreeMap::new();
        let mut models = BTreeMap::new();
        // The headset is worn, so nobody sees it.
        for index in 1..MAX_DEVICES as u32 {
            let Some(entry) = self.registry.get_by_index(index).filter(|e| e.connected()) else { continue };
            if let Some((name, model)) = self.model_of(gpu, &entry) {
                shown.insert(index, name);
                models.insert(index, model);
            }
        }
        if shown == self.shown {
            return None;
        }
        // Models nobody has any more can go.
        self.uploaded.retain(|name, model| model.is_none() || shown.values().any(|s| s == name));
        self.shown = shown;
        Some(models)
    }

    fn model_of(&mut self, gpu: &Gpu, entry: &DeviceEntry) -> Option<(String, Arc<GpuModel>)> {
        let descriptor = entry.descriptor();
        let property = entry.property(RENDER_MODEL_NAME);
        let name = property.as_ref().and_then(|p| p.as_str()).map(str::to_owned).or(descriptor.appearance.render_model);
        let stand_in = stand_in(descriptor.class, descriptor.handedness, name.as_deref())?;
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            if let Some(model) = self.load(gpu, &name) {
                return Some((name, model));
            }
        }
        self.load(gpu, stand_in).map(|model| (stand_in.to_owned(), model))
    }

    /// A model by its name, as soon as it is there.
    fn load(&mut self, gpu: &Gpu, name: &str) -> Option<Arc<GpuModel>> {
        if let Some(known) = self.uploaded.get(name) {
            return known.clone();
        }
        let loaded = match &self.library {
            None => return None,
            Some(library) => match library.model(name) {
                Slot::Loading => return None,
                Slot::Ready(model) => model,
                Slot::Missing(why) => {
                    tracing::info!("SteamVR's generic model is drawn instead of {name}: {why}");
                    self.uploaded.insert(name.to_owned(), None);
                    return None;
                }
            },
        };
        let uploaded = match GpuModel::new(gpu, &loaded) {
            Ok(model) if !model.is_empty() => Some(Arc::new(model)),
            Ok(_) => {
                tracing::info!("render model {name} has nothing to draw");
                None
            }
            Err(e) => {
                tracing::warn!("render model {name} can't be put on the graphics card: {e}");
                None
            }
        };
        self.uploaded.insert(name.to_owned(), uploaded.clone());
        uploaded
    }
}
