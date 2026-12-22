//! The names of OpenVR's numbers, which several methods hand out as text.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::sync::OnceLock;

use crate::abi::Name;

/// `names.txt` explains itself.
const LIST: &str = include_str!("../names.txt");

type Names = HashMap<(&'static str, i32), &'static CStr>;

fn names() -> &'static Names {
    static NAMES: OnceLock<Names> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names = Names::new();
        let mut enumeration = "";
        for line in LIST.lines().filter(|line| !line.is_empty() && !line.starts_with('#')) {
            let Some(entry) = line.strip_prefix("  ") else {
                enumeration = line;
                continue;
            };
            let (number, name) = entry.split_once(' ').expect("names.txt has a number and a name in each line");
            let number = number.parse().expect("names.txt has numbers first");
            // Programs keep the addresses, so the names stay for good.
            let name = Box::leak(CString::new(name).unwrap_or_default().into_boxed_c_str());
            names.insert((enumeration, number), name);
        }
        names
    })
}

/// The name of `number` in an enumeration such as `EVREventType`.
pub fn find(enumeration: &'static str, number: i32) -> Option<&'static CStr> {
    names().get(&(enumeration, number)).copied()
}

/// The same, for methods that always return something.
pub fn of(enumeration: &'static str, number: i32) -> Name {
    Name(find(enumeration, number).unwrap_or(c"Unknown"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_have_the_names_of_the_headers() {
        assert_eq!(of("EVREventType", 100), Name(c"VREvent_TrackedDeviceActivated"));
        assert_eq!(of("EVREventType", 412), Name(c"VREvent_SceneApplicationStateChanged"));
        assert_eq!(of("EVREventType", 505), Name(c"VREvent_DashboardRequested"));
        assert_eq!(of("ETrackedPropertyError", 3), Name(c"TrackedProp_BufferTooSmall"));
        assert_eq!(of("EVRInitError", 108), Name(c"VRInitError_Init_HmdNotFound"));
        assert_eq!(of("EVRInitError", 100_000), Name(c"Unknown"));
        // A number with several names has the general one.
        assert_eq!(of("EVRButtonId", 32), Name(c"k_EButton_Axis0"));
        assert_eq!(of("EVRSceneApplicationState", 3), Name(c"EVRSceneApplicationState_Running"));
        assert_eq!(of("EVRApplicationTransitionState", 20), Name(c"VRApplicationTransition_NewAppLaunched"));
        assert_eq!(find("EVRNothing", 0), None);
    }

    #[test]
    fn the_same_number_gives_the_same_address() {
        assert_eq!(of("EVROverlayError", 10).0.as_ptr(), of("EVROverlayError", 10).0.as_ptr());
        assert_eq!(names().len(), LIST.lines().filter(|l| l.starts_with("  ")).count(), "every entry is there once");
    }
}
