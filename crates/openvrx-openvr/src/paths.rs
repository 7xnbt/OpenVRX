//! Names of inputs, actions and everything else that OpenVR names by a path,
//! such as `/user/hand/left` or `/actions/main/in/grab`.
//!
//! A path has one handle, however it is spelled: OpenVR doesn't tell upper
//! from lower case, and programs spell actions differently from their own
//! manifests.  Whether there is anything under a path shows only when it is
//! used, because programs ask for handles before they say what their actions
//! are.
//!
//! The table stays for as long as the process does.  Programs keep handles
//! when they leave VR and come back.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use crate::handles;

/// Most paths kept.  A program that asks for new ones all the time must not
/// fill the memory.
const MOST: usize = 1 << 16;

#[derive(Default)]
struct Table {
    by_name: HashMap<Arc<str>, u32>,
    names: Vec<Arc<str>>,
}

fn table() -> &'static RwLock<Table> {
    static TABLE: OnceLock<RwLock<Table>> = OnceLock::new();
    TABLE.get_or_init(Default::default)
}

/// The handle of a path.  Never 0, except for an empty path and when there
/// are far too many of them.
pub fn handle(path: &str) -> u64 {
    let name = path.trim().to_lowercase();
    if name.is_empty() {
        return 0;
    }
    if let Some(index) = table().read().unwrap_or_else(PoisonError::into_inner).by_name.get(name.as_str()) {
        return handles::path(*index);
    }
    let mut table = table().write().unwrap_or_else(PoisonError::into_inner);
    if let Some(index) = table.by_name.get(name.as_str()) {
        return handles::path(*index);
    }
    if table.names.len() >= MOST {
        tracing::warn!(path, "the program uses too many paths");
        return 0;
    }
    let index = table.names.len() as u32;
    let name: Arc<str> = name.into();
    table.names.push(Arc::clone(&name));
    table.by_name.insert(name, index);
    handles::path(index)
}

/// The path with this handle, in lower case.
pub fn name(handle: u64) -> Option<Arc<str>> {
    let index = handles::path_index(handle)?;
    table().read().unwrap_or_else(PoisonError::into_inner).names.get(index as usize).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_has_one_handle_however_it_is_spelled() {
        let left = handle("/user/hand/LEFT");
        assert_ne!(left, 0);
        assert_eq!(handle("/user/hand/left"), left);
        assert_ne!(handle("/user/hand/right"), left);
        assert_eq!(name(left).as_deref(), Some("/user/hand/left"));
    }

    #[test]
    fn what_is_no_path_has_no_name() {
        assert_eq!(handle(""), 0);
        assert_eq!(name(0), None);
        assert_eq!(name(u64::MAX), None);
        assert_eq!(name(handles::path(u32::MAX)), None);
    }
}
