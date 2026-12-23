//! What is assumed when a headset's driver leaves something out.
//!
//! SteamVR's drivers for well-known headsets say everything about their
//! displays.  Those of smaller makers, and of hobbyists, often say only what
//! SteamVR needs.  Such a headset still works, with what most of them have.

use openvrx_core::display::{DistortionGrid, DistortionPoint};

/// The refresh rate of a headset whose driver names none that can be true:
/// that of most panels.  The compositor looks for the nearest one among the
/// panel's modes, and what the display then does counts.
pub(crate) const USUAL_HZ: f32 = 90.0;

/// The refresh rate a driver names, or `None` when that can't be one.
pub(crate) fn refresh_rate(named: Option<f32>) -> Option<f32> {
    // The limits of `DisplayGeometry::validate`.  Not a number isn't between.
    named.filter(|hz| (10.0..=1000.0).contains(hz))
}

/// Whether a lens correction shows the same point of the image everywhere.
///
/// That is what a driver returns that has none, because it shows the picture
/// some other way or because the function was never written.  The whole eye
/// would have a single colour.
pub(crate) fn is_blank(lens: &DistortionGrid) -> bool {
    let same = |a: &DistortionPoint, b: &DistortionPoint| (a.red, a.green, a.blue) == (b.red, b.green, b.blue);
    lens.points.windows(2).all(|pair| same(&pair[0], &pair[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_rate_that_a_panel_can_have_counts() {
        assert_eq!(refresh_rate(Some(72.0)), Some(72.0));
        for nonsense in [None, Some(0.0), Some(-90.0), Some(f32::NAN), Some(f32::INFINITY), Some(90_000.0)] {
            assert_eq!(refresh_rate(nonsense), None, "{nonsense:?}");
        }
        assert_eq!(refresh_rate(Some(USUAL_HZ)), Some(USUAL_HZ));
    }

    #[test]
    fn a_lens_correction_that_was_never_written_is_noticed() {
        let zero = DistortionPoint::identity([0.0; 2]);
        assert!(is_blank(&DistortionGrid::sample(8, 8, |_| zero)));
        // A place outside of the image: black everywhere.
        assert!(is_blank(&DistortionGrid::sample(8, 8, |_| DistortionPoint::identity([-1.0; 2]))));
        assert!(!is_blank(&DistortionGrid::identity()));
        assert!(!is_blank(&DistortionGrid::sample(8, 8, |uv| if uv == [0.5; 2] { DistortionPoint::identity(uv) } else { zero })));
    }
}
