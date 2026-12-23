//! Which refresh rates the settings offer: those that the headset has, and
//! no others.
//!
//! Headsets report rates such as 89.53; the settings show and hold whole
//! numbers, and the panel's mode is the one closest to the chosen number.

/// The rates a headset reports, as whole numbers from slow to fast.
pub fn offered(rates: impl IntoIterator<Item = f32>) -> Vec<u32> {
    let mut rates: Vec<u32> = rates.into_iter().filter(|hz| hz.is_finite() && *hz > 1.0).map(|hz| hz.round() as u32).collect();
    rates.sort_unstable();
    rates.dedup();
    rates
}

/// The one of `offered` that counts: the `chosen` one (0: none), else the one
/// the headset runs at (`running`, 0 while that isn't known).
///
/// A rate that was chosen for another headset doesn't count: this one runs at
/// its own.  `None` when nothing says which it is.
pub fn current(offered: &[u32], chosen: u32, running: f32) -> Option<u32> {
    let runs = |hz: &u32| (*hz as f32 - running).abs() <= 1.0;
    let known = |hz: u32| Some(hz).filter(|hz| offered.contains(hz));
    let only = offered.first().copied().filter(|_| offered.len() == 1);
    known(chosen).or_else(|| offered.iter().copied().find(runs)).or(only)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_headset_offers_what_it_reports() {
        assert_eq!(offered([89.527]), [90]);
        assert_eq!(offered([144.0, 80.0, 120.0, 90.0]), [80, 90, 120, 144]);
        assert_eq!(offered([59.94, 60.0, 90.0]), [60, 90], "one in two spellings");
        assert_eq!(offered([f32::NAN, 0.0, -90.0, f32::INFINITY]), Vec::<u32>::new());
    }

    #[test]
    fn one_of_them_counts() {
        let index = [80, 90, 120, 144];
        assert_eq!(current(&index, 120, 144.0), Some(120), "chosen, though it still runs at another");
        assert_eq!(current(&index, 0, 143.96), Some(144), "its own");
        assert_eq!(current(&index, 72, 90.0), Some(90), "chosen for another headset");
        assert_eq!(current(&index, 0, 0.0), None, "nobody knows yet");
        assert_eq!(current(&[90], 0, 0.0), Some(90), "it has no other");
        assert_eq!(current(&[90], 144, 89.527), Some(90));
        assert_eq!(current(&[], 90, 90.0), None);
    }
}
