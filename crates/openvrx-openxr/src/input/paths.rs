//! Paths: texts like `/user/hand/left/input/trigger/value`, as numbers.

use std::collections::HashMap;
use std::ffi::c_char;
use std::sync::{Arc, RwLock};

use crate::border::{enumerate_text, guard, text, Out};
use crate::error::{Failure, Outcome};
use crate::sys::*;

/// The left hand.
pub const LEFT: &str = "/user/hand/left";
/// The right hand.
pub const RIGHT: &str = "/user/hand/right";

/// More than any program needs.  A program that makes new ones all the time
/// shouldn't take all memory.
const MAX_PATHS: usize = 1 << 20;

#[derive(Default)]
struct Known {
    texts: Vec<Arc<str>>,
    numbers: HashMap<Arc<str>, XrPath>,
}

/// The paths of an instance.
#[derive(Default)]
pub struct Paths(RwLock<Known>);

impl Paths {
    /// The number of a path, which is made if there is none yet.
    pub fn number(&self, path: &str) -> Outcome<XrPath> {
        if let Some(number) = self.find(path) {
            return Ok(number);
        }
        check(path)?;
        let mut known = self.0.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(number) = known.numbers.get(path) {
            // Another thread was faster.
            return Ok(*number);
        }
        if known.texts.len() >= MAX_PATHS {
            return Err(Failure::new(XrResult::ERROR_PATH_COUNT_EXCEEDED, "the program uses too many paths"));
        }
        let path: Arc<str> = path.into();
        known.texts.push(path.clone());
        let number = known.texts.len() as XrPath;
        known.numbers.insert(path, number);
        Ok(number)
    }

    /// The number of a path the program knows.
    pub fn find(&self, path: &str) -> Option<XrPath> {
        self.0.read().unwrap_or_else(|poisoned| poisoned.into_inner()).numbers.get(path).copied()
    }

    /// The text of a path.
    pub fn text(&self, number: XrPath) -> Outcome<Arc<str>> {
        let known = self.0.read().unwrap_or_else(|poisoned| poisoned.into_inner());
        let found = usize::try_from(number).ok().and_then(|n| n.checked_sub(1)).and_then(|index| known.texts.get(index));
        found.cloned().ok_or_else(|| Failure::new(XrResult::ERROR_PATH_INVALID, format!("{number} is not a path")))
    }
}

/// Whether one part of a path, or a name that could be one, is written as the
/// specification wants it.
pub fn is_name(name: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.');
    !name.is_empty() && name.bytes().all(allowed) && name.bytes().any(|b| b != b'.')
}

/// Refuse a path that isn't written as the specification wants it.
fn check(path: &str) -> Outcome<()> {
    if path.strip_prefix('/').is_some_and(|rest| rest.split('/').all(is_name)) {
        return Ok(());
    }
    let text = format!("'{path}' is not a path: it has to be like /user/hand/left, in small letters");
    Err(Failure::new(XrResult::ERROR_PATH_FORMAT_INVALID, text))
}

/// `xrStringToPath`
pub unsafe extern "system" fn string_to_path(instance: XrInstance, string: *const c_char, path: *mut XrPath) -> XrResult {
    guard("xrStringToPath", || {
        let instance = instance.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let (string, out) = unsafe { (text(string, XR_MAX_PATH_LENGTH, "pathString"), Out::new(path, "path")?) };
        let string = string.map_err(|failure| {
            // Too long or not UTF-8 is a wrong format as well; null is not.
            let code = if failure.text.ends_with("is null") { failure.code } else { XrResult::ERROR_PATH_FORMAT_INVALID };
            Failure { code, ..failure }
        })?;
        out.set(instance.paths.number(string)?);
        Ok(XrResult::SUCCESS)
    })
}

/// `xrPathToString`
pub unsafe extern "system" fn path_to_string(instance: XrInstance, path: XrPath, capacity: u32, count: *mut u32, buffer: *mut c_char) -> XrResult {
    guard("xrPathToString", || {
        let instance = instance.get()?;
        let text = instance.paths.text(path)?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe { enumerate_text(&text, capacity, count, buffer) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_keeps_its_number() {
        let paths = Paths::default();
        let left = paths.number(LEFT).unwrap();
        let right = paths.number(RIGHT).unwrap();
        assert!(left != XR_NULL_PATH && right != XR_NULL_PATH && left != right);
        assert_eq!(paths.number(LEFT), Ok(left));
        assert_eq!(&*paths.text(right).unwrap(), RIGHT);
        assert_eq!(paths.find("/user/head"), None);
        for wrong in [XR_NULL_PATH, 3, u64::MAX] {
            assert_eq!(paths.text(wrong).unwrap_err().code, XrResult::ERROR_PATH_INVALID);
        }
    }

    #[test]
    fn only_well_formed_paths_are_accepted() {
        for good in ["/user", "/user/hand/left/input/trigger/value", "/a.b/c-d_e", "/.a", "/a/..b"] {
            assert!(check(good).is_ok(), "{good}");
        }
        for bad in ["", "/", "user", "//user", "/user/", "/user//hand", "/User", "/us er", "/.", "/a/../b", "/a/...", "/ü", "/a\\b"] {
            assert_eq!(check(bad).unwrap_err().code, XrResult::ERROR_PATH_FORMAT_INVALID, "{bad}");
        }
    }
}
