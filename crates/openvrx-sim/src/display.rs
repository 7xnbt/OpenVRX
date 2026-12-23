//! The simulated headset's display.

use std::sync::{Arc, PoisonError, RwLock};

use openvrx_core::display::{DisplayGeometry, DistortionGrid, EyeGeometry, Fov, HeadsetDisplay, HeadsetOutput, PixelRect};

/// Distance between the eyes.
const IPD_M: f32 = 0.063;

/// A display that exists only as a description: the compositor shows what
/// would be on it in a window on the desktop.
///
/// There are no lenses, so the picture isn't distorted.
#[derive(Debug)]
pub struct SimulatedDisplay {
    geometry: RwLock<Arc<DisplayGeometry>>,
}

impl SimulatedDisplay {
    /// A display with `panel` pixels for each eye.
    pub fn new(panel: [u32; 2], refresh_hz: f32) -> Self {
        // Every lens shows more to the outside than towards the nose.
        let (outside, inside, vertical) = (50f32.to_radians().tan(), 45f32.to_radians().tan(), 49f32.to_radians().tan());
        let eye = |side: usize| EyeGeometry {
            viewport: PixelRect { x: side as i32 * panel[0] as i32, y: 0, width: panel[0], height: panel[1] },
            fov: Fov {
                left: if side == 0 { -outside } else { -inside },
                right: if side == 0 { inside } else { outside },
                up: vertical,
                down: -vertical,
            },
            eye_to_head: [
                [1.0, 0.0, 0.0, (side as f32 - 0.5) * IPD_M],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            distortion: DistortionGrid::identity(),
            hidden_area: Vec::new(),
        };
        // Headsets ask for more pixels than their panels have, to make up
        // for what the lens correction magnifies.
        let recommended = |pixels: u32| ((pixels as f32 * 1.4) as u32 / 4 * 4).max(16);
        let geometry = DisplayGeometry {
            window: PixelRect { x: 0, y: 0, width: panel[0] * 2, height: panel[1] },
            on_desktop: true,
            real: false,
            recommended_size: [recommended(panel[0]), recommended(panel[1])],
            eyes: [eye(0), eye(1)],
            refresh_hz,
            vsync_to_photons_secs: 0.011,
            edid: None,
            dsc: None,
            straight_cameras: false,
            wanted_hz: None,
        };
        Self { geometry: RwLock::new(Arc::new(geometry)) }
    }

    /// Change how it is described, for example its refresh rate.
    pub fn change(&self, change: impl FnOnce(&mut DisplayGeometry)) {
        let mut current = self.geometry.write().unwrap_or_else(PoisonError::into_inner);
        let mut geometry = (**current).clone();
        change(&mut geometry);
        *current = Arc::new(geometry);
    }
}

impl HeadsetDisplay for SimulatedDisplay {
    fn geometry(&self) -> Arc<DisplayGeometry> {
        Arc::clone(&self.geometry.read().unwrap_or_else(PoisonError::into_inner))
    }

    fn output(&self) -> HeadsetOutput {
        HeadsetOutput::Display
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HardwareProfile;

    #[test]
    fn every_profile_makes_a_usable_display() {
        for profile in HardwareProfile::ALL {
            for mode in profile.display_modes() {
                let display = SimulatedDisplay::new([mode.width, mode.height], mode.refresh_hz());
                let geometry = display.geometry();
                assert_eq!(geometry.validate(), Ok(()), "{profile:?}");
                assert!((geometry.ipd() - IPD_M).abs() < 1e-6);
                assert_eq!(geometry.eyes[0].fov.right, -geometry.eyes[1].fov.left, "mirrored");
            }
        }
    }

    #[test]
    fn changes_are_new_descriptions() {
        let display = SimulatedDisplay::new([1080, 1200], 90.0);
        let before = display.geometry();
        display.change(|g| g.refresh_hz = 120.0);
        assert_eq!(before.refresh_hz, 90.0);
        assert_eq!(display.geometry().refresh_hz, 120.0);
    }
}
