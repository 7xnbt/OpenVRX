//! In which mode, and with which kind of pixels, a panel runs that Windows
//! keeps for headsets.
//!
//! Which kinds of pixels a display can show directly is up to the graphics
//! driver: Direct3D promises only that the card can draw to them.  So the
//! kinds are tried in order, and the first one the driver has a mode and
//! images for is used.

use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB};

/// A kind of pixels that a display can show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Pixels {
    /// What the display's images hold.
    pub shown: DirectXPixelFormat,
    /// The same bytes with the brightness curve, for drawing.
    pub drawn: DXGI_FORMAT,
}

/// The kinds to try, in this order.  The desktop is made of the second one,
/// so every driver can show that.
pub(super) const KINDS: [Pixels; 2] = [
    Pixels { shown: DirectXPixelFormat::R8G8B8A8UIntNormalized, drawn: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB },
    Pixels { shown: DirectXPixelFormat::B8G8R8A8UIntNormalized, drawn: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB },
];

/// Try the kinds of pixels until the panel runs with one.  The first problem
/// is the one that counts: the others follow from the same cause, or are about
/// a kind that is only the second choice.
pub(super) fn first_that_runs<T, E: std::fmt::Debug>(mut attempt: impl FnMut(Pixels) -> Result<T, E>) -> Result<T, E> {
    let [first, others @ ..] = KINDS;
    let problem = match attempt(first) {
        Ok(running) => return Ok(running),
        Err(problem) => problem,
    };
    tracing::debug!(?problem, "the headset's display doesn't run with {first:?}");
    for pixels in others {
        match attempt(pixels) {
            Ok(running) => {
                tracing::info!("the headset's display runs with {pixels:?}");
                return Ok(running);
            }
            Err(problem) => tracing::debug!(?problem, "nor with {pixels:?}"),
        }
    }
    Err(problem)
}

/// A way to run the panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Mode {
    /// Width and height.
    pub size: [u32; 2],
    /// Refreshes per second.
    pub hz: f64,
    /// Every line at every refresh, one picture for both eyes, no scaling.
    pub plain: bool,
}

/// The mode with the panel's size whose rate is nearest to the wanted one.
pub(super) fn best(modes: &[Mode], size: [u32; 2], hz: f64) -> Option<usize> {
    let fitting = modes.iter().enumerate().filter(|(_, m)| m.plain && m.size == size && m.hz > 1.0);
    fitting.min_by(|(_, a), (_, b)| (a.hz - hz).abs().total_cmp(&(b.hz - hz).abs())).map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D11::D3D11_BIND_RENDER_TARGET;

    use super::*;
    use crate::gpu::{AdapterChoice, Gpu};
    use crate::renderer::paint::tools::{target_view, texture, TextureRequest};

    #[test]
    fn the_mode_fits_the_panel_and_the_wanted_rate() {
        let mode = |size, hz, plain| Mode { size, hz, plain };
        let whole = [2880, 1440];
        let modes = [mode(whole, 89.95, true), mode(whole, 60.0, true), mode([1440, 1440], 90.0, true), mode(whole, 90.0, false)];
        assert_eq!(best(&modes, [2880, 1440], 90.0), Some(0));
        assert_eq!(best(&modes, [2880, 1440], 60.0), Some(1));
        assert_eq!(best(&modes, [2160, 1200], 90.0), None);
        assert_eq!(best(&modes[3..], [2880, 1440], 90.0), None);
    }

    #[test]
    fn a_driver_that_refuses_one_kind_of_pixels_gets_the_other() {
        let mut asked = Vec::new();
        let result = first_that_runs(|pixels| {
            asked.push(pixels.shown);
            if pixels == KINDS[1] { Ok("runs") } else { Err("no mode") }
        });
        assert_eq!((result, asked.len()), (Ok("runs"), 2));
        // One that takes the first is never asked about the second.
        let mut asked = 0;
        assert_eq!(first_that_runs(|_| -> Result<_, &str> { asked += 1; Ok(asked) }), Ok(1));
        let mut problems = ["off", "no mode"].into_iter();
        assert_eq!(first_that_runs(|_| -> Result<(), _> { Err(problems.next()) }), Err(Some("off")));
    }

    #[test]
    fn every_card_draws_with_the_brightness_curve_to_every_kind() {
        for choice in [AdapterChoice::Software, AdapterChoice::First] {
            let gpu = match Gpu::new(choice, false) {
                Ok(gpu) => gpu,
                Err(e) => {
                    eprintln!("skipped: there is no graphics card to try it on ({e})");
                    continue;
                }
            };
            for pixels in KINDS {
                let request = TextureRequest { size: [16, 16], format: pixels.drawn, samples: 1, bind: D3D11_BIND_RENDER_TARGET.0 };
                let image = texture(&gpu, request).unwrap_or_else(|e| panic!("{pixels:?} on {}: {e}", gpu.name));
                target_view(&gpu, &image, pixels.drawn, 1).unwrap_or_else(|e| panic!("{pixels:?} on {}: {e}", gpu.name));
            }
        }
    }
}
