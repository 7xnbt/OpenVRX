//! The displays of drivers that show pictures themselves, as core's traits.
//!
//! The compositor calls these from its own threads while the driver may be
//! told to stop on another.  Every call passes the run's gate, which is
//! closed and empty before the driver is cleaned up; afterwards the calls do
//! nothing.

use std::sync::Arc;

use openvrx_core::display::{DriverDirectMode, DriverFrameTiming, DriverLayerEye, SwapTextureDesc, SwapTextureSet, VirtualDisplay};

use crate::openvr::driver_side::call;
use crate::openvr::{
    self, DirectModeFrameTiming, DirectModeVtable, LayerEye007, LayerEye009, Pointer, PresentInfo, SwapTextureSetDesc, Throttling,
    VirtualDisplayVtable,
};
use crate::sync::Gate;

/// `EVSync::VSync_WaitRender`: show it with the next refresh.
const WITH_REFRESH: i32 = 1;

/// A driver that takes the eyes' images (`IVRDriverDirectModeComponent`).
pub(crate) struct DirectMode {
    pub object: Pointer<DirectModeVtable>,
    /// Of the interface: 7, 8 or 9.
    pub version: u32,
    pub gate: Arc<Gate>,
}

// SAFETY, for every `call!` in this file: the gate's pass proves that the
// driver hasn't been told to clean up, so its object is alive.  The
// interface is made to be called from a compositor's thread.  Everything
// pointed to lives on this stack for the duration of the call.
impl DriverDirectMode for DirectMode {
    fn create_textures(&self, pid: u32, desc: SwapTextureDesc) -> Option<SwapTextureSet> {
        let _pass = self.gate.enter()?;
        let wanted =
            SwapTextureSetDesc { width: desc.width, height: desc.height, format: desc.format, sample_count: desc.sample_count };
        let mut set = openvr::SwapTextureSet::default();
        unsafe { call!(self.object, create_swap_texture_set, pid, &wanted, &mut set) };
        if set.handles[0] == 0 {
            return None;
        }
        // Version 7 doesn't know the flags; whatever is there isn't one.
        Some(SwapTextureSet { handles: set.handles, flags: if self.version >= 8 { set.flags } else { 0 } })
    }

    fn destroy_textures(&self, handle: u64) {
        if let Some(_pass) = self.gate.enter() {
            unsafe { call!(self.object, destroy_swap_texture_set, handle) };
        }
    }

    fn destroy_all_textures(&self, pid: u32) {
        if let Some(_pass) = self.gate.enter() {
            unsafe { call!(self.object, destroy_all_swap_texture_sets, pid) };
        }
    }

    fn next_texture(&self, sets: [u64; 2]) -> [u32; 2] {
        let mut next = [0; 2];
        if let Some(_pass) = self.gate.enter() {
            unsafe { call!(self.object, get_next_swap_texture_set_index, sets.as_ptr(), next.as_mut_ptr()) };
        }
        // A set has three textures.
        next.map(|index| index.min(2))
    }

    fn submit_layer(&self, eyes: [DriverLayerEye; 2]) {
        let Some(_pass) = self.gate.enter() else {
            return;
        };
        let layer = eyes.map(|eye| LayerEye009 {
            base: LayerEye007 {
                texture: eye.texture,
                depth_texture: eye.depth,
                bounds: eye.bounds,
                projection: eye.projection,
                head_pose: eye.head_pose,
            },
            prediction_seconds: eye.prediction_secs,
        });
        if self.version >= 9 {
            unsafe { call!(self.object, submit_layer, layer.as_ptr().cast()) };
        } else {
            let layer = layer.map(|eye| eye.base);
            unsafe { call!(self.object, submit_layer, layer.as_ptr().cast()) };
        }
    }

    fn present(&self, sync: u64) {
        if let Some(_pass) = self.gate.enter() {
            unsafe { call!(self.object, present, sync) };
        }
    }

    fn post_present(&self, frames_to_throttle: u32, additional_frames_to_predict: u32) {
        if let Some(_pass) = self.gate.enter() {
            let throttling = Throttling { frames_to_throttle, additional_frames_to_predict };
            unsafe { call!(self.object, post_present, &throttling) };
        }
    }

    fn frame_timing(&self) -> DriverFrameTiming {
        let mut timing = DirectModeFrameTiming { size: size_of::<DirectModeFrameTiming>() as u32, ..DirectModeFrameTiming::default() };
        if let Some(_pass) = self.gate.enter() {
            unsafe { call!(self.object, get_frame_timing, &mut timing) };
        }
        DriverFrameTiming {
            presents: timing.presents,
            mispresented: timing.mispresented,
            dropped: timing.dropped,
            reprojection_flags: timing.reprojection_flags,
        }
    }
}

/// A driver that takes the finished image (`IVRVirtualDisplay`).
pub(crate) struct VirtualScreen {
    pub object: Pointer<VirtualDisplayVtable>,
    pub gate: Arc<Gate>,
}

impl VirtualDisplay for VirtualScreen {
    fn present(&self, image: u64, frame_id: u64, vsync_time_secs: f64) {
        if let Some(_pass) = self.gate.enter() {
            let info = PresentInfo { texture: image, vsync: WITH_REFRESH, frame_id, vsync_time_seconds: vsync_time_secs };
            unsafe { call!(self.object, present, &info, size_of::<PresentInfo>() as u32) };
        }
    }

    fn wait_for_present(&self) {
        if let Some(_pass) = self.gate.enter() {
            unsafe { call!(self.object, wait_for_present) };
        }
    }

    fn time_since_last_vsync(&self) -> Option<(f32, u64)> {
        let _pass = self.gate.enter()?;
        let (mut seconds, mut counter) = (0.0, 0);
        let known = unsafe { call!(self.object, get_time_since_last_vsync, &mut seconds, &mut counter) };
        (known != 0 && seconds.is_finite()).then_some((seconds, counter))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::sync::Mutex;
    use std::time::Duration;

    use crate::openvr::Object;

    /// A driver's object that writes down what it's called with.
    #[repr(C)]
    struct Recorder {
        vtable: *const DirectModeVtable,
        layers: Mutex<Vec<Vec<u8>>>,
        layer_size: usize,
        throttling: Mutex<Vec<(u32, u32)>>,
    }

    type This = *mut Object<DirectModeVtable>;

    unsafe fn recorder<'a>(this: This) -> &'a Recorder {
        &*this.cast::<Recorder>()
    }
    unsafe extern "system" fn create(_: This, pid: u32, desc: *const SwapTextureSetDesc, set: *mut openvr::SwapTextureSet) {
        let desc = *desc;
        *set = openvr::SwapTextureSet { handles: [u64::from(pid), u64::from(desc.width), u64::from(desc.height)], flags: 1 };
    }
    unsafe extern "system" fn destroy(_: This, _: u64) {}
    unsafe extern "system" fn destroy_all(_: This, _: u32) {}
    unsafe extern "system" fn next(_: This, sets: *const u64, next: *mut u32) {
        *next = *sets as u32;
        *next.add(1) = *sets.add(1) as u32;
    }
    unsafe extern "system" fn submit(this: This, layer: *const c_void) {
        let recorder = recorder(this);
        let bytes = std::slice::from_raw_parts(layer.cast::<u8>(), recorder.layer_size * 2);
        recorder.layers.lock().unwrap().push(bytes.to_vec());
    }
    unsafe extern "system" fn present(_: This, _: u64) {}
    unsafe extern "system" fn post_present(this: This, throttling: *const Throttling) {
        recorder(this).throttling.lock().unwrap().push(((*throttling).frames_to_throttle, (*throttling).additional_frames_to_predict));
    }
    unsafe extern "system" fn timing(_: This, timing: *mut DirectModeFrameTiming) {
        if (*timing).size >= 20 {
            (*timing).presents = 2;
            (*timing).dropped = 1;
        }
    }

    static VTABLE: DirectModeVtable = DirectModeVtable {
        create_swap_texture_set: create,
        destroy_swap_texture_set: destroy,
        destroy_all_swap_texture_sets: destroy_all,
        get_next_swap_texture_set_index: next,
        submit_layer: submit,
        present,
        post_present,
        get_frame_timing: timing,
    };

    fn with_recorder(version: u32, layer_size: usize, check: impl FnOnce(&DirectMode, &Recorder)) {
        let mut recorder = Recorder { vtable: &VTABLE, layers: Mutex::default(), layer_size, throttling: Mutex::default() };
        let object = Pointer::new((&raw mut recorder).cast()).unwrap();
        let direct = DirectMode { object, version, gate: Arc::default() };
        check(&direct, &recorder);
        assert!(!recorder.vtable.is_null());
    }

    const DESC: SwapTextureDesc = SwapTextureDesc { width: 10, height: 20, format: 28, sample_count: 1 };

    fn eye(texture: u64) -> DriverLayerEye {
        DriverLayerEye {
            texture,
            depth: 0,
            bounds: [0.0, 0.0, 1.0, 1.0],
            projection: [[0.0; 4]; 4],
            head_pose: [[0.0; 4]; 3],
            prediction_secs: 0.25,
        }
    }

    #[test]
    fn layers_have_the_size_their_version_expects() {
        for (version, size) in [(7, 144), (8, 144), (9, 152)] {
            with_recorder(version, size, |direct, recorder| {
                direct.submit_layer([eye(0x1111), eye(0x2222)]);
                let layers = recorder.layers.lock().unwrap();
                assert_eq!(layers[0][..8], 0x1111u64.to_le_bytes());
                assert_eq!(layers[0][size..size + 8], 0x2222u64.to_le_bytes(), "version {version}");
                if version == 9 {
                    assert_eq!(layers[0][144..148], 0.25f32.to_le_bytes());
                }
            });
        }
    }

    #[test]
    fn textures_and_timing_come_back() {
        with_recorder(8, 144, |direct, recorder| {
            assert_eq!(direct.create_textures(7, DESC), Some(SwapTextureSet { handles: [7, 10, 20], flags: 1 }));
            assert_eq!(direct.create_textures(0, DESC), None, "no textures were made");
            assert_eq!(direct.next_texture([1, 99]), [1, 2]);
            assert_eq!(direct.frame_timing(), DriverFrameTiming { presents: 2, dropped: 1, ..DriverFrameTiming::default() });
            direct.post_present(1, 2);
            assert_eq!(*recorder.throttling.lock().unwrap(), [(1, 2)]);
        });
        with_recorder(7, 144, |direct, _| assert_eq!(direct.create_textures(7, DESC).unwrap().flags, 0));
    }

    #[test]
    fn a_stopped_driver_isnt_called_any_more() {
        with_recorder(9, 152, |direct, recorder| {
            assert!(direct.gate.close(Duration::ZERO));
            direct.submit_layer([eye(1), eye(2)]);
            direct.post_present(1, 1);
            assert_eq!(direct.create_textures(7, DESC), None);
            assert_eq!(direct.frame_timing(), DriverFrameTiming::default());
            assert!(recorder.layers.lock().unwrap().is_empty() && recorder.throttling.lock().unwrap().is_empty());
        });
    }
}
