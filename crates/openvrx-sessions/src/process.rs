//! Other programs' processes: handing textures and fences to them, finding
//! out who started whom, and closing one.

use std::collections::BTreeMap;
use std::io;

#[cfg_attr(windows, path = "process/windows.rs")]
#[cfg_attr(target_os = "linux", path = "process/linux.rs")]
#[cfg_attr(target_os = "macos", path = "process/macos.rs")]
mod system;

use system::started;
pub use system::{program_of, ClientProcess, RunningProcess, WindowNumber, STEAM, SYSTEM, WINDOWS_ARE_UNKNOWN};

/// Most generations that are looked at, in case the list goes in circles.
const GENERATIONS: usize = 64;

/// Who started whom, at one moment.
pub struct Families {
    parents: BTreeMap<u32, u32>,
}

impl Families {
    /// Look at every process there is.  Takes some milliseconds.
    pub fn look() -> io::Result<Self> {
        Ok(Self { parents: system::parents()? })
    }

    /// Whether one of two processes started the other, directly or through
    /// others that still run, but not through one of `between`.
    pub fn are_related(&self, a: u32, b: u32, between: &[u32]) -> bool {
        self.is_ancestor(a, b, between, started) || self.is_ancestor(b, a, between, started)
    }

    /// Windows keeps the number of a parent that has ended, and on both systems
    /// somebody else may have it by now.  That one is younger than the child.
    fn is_ancestor(&self, ancestor: u32, of: u32, between: &[u32], started: impl Fn(u32) -> Option<u64>) -> bool {
        let mut child = of;
        for _ in 0..GENERATIONS {
            let Some(parent) = self.parents.get(&child).copied().filter(|parent| *parent != 0 && *parent != child) else { return false };
            match (started(parent), started(child)) {
                (Some(parent), Some(child)) if parent <= child => {}
                _ => return false,
            }
            if parent == ancestor {
                return true;
            }
            if between.contains(&parent) {
                return false;
            }
            child = parent;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_those_who_were_there_first_are_ancestors() {
        // 1 started 2, 2 started 3.  4 says that 3 started it, but 3 is
        // younger: the number went to somebody else.
        let families = Families { parents: BTreeMap::from([(1, 0), (2, 1), (3, 2), (4, 3), (5, 9), (6, 7), (7, 6)]) };
        let started = |pid: u32| [(1, 10), (2, 20), (3, 30), (4, 25), (5, 50), (6, 60), (7, 60)].into_iter().find(|(p, _)| *p == pid).map(|(_, at)| at);
        let is = |ancestor, of| families.is_ancestor(ancestor, of, &[], started);
        assert!(is(1, 2) && is(2, 3) && is(1, 3));
        assert!(!is(3, 1) && !is(2, 2), "only in one direction");
        assert!(!is(3, 4) && !is(1, 4));
        assert!(!is(9, 5), "it has ended, and nobody knows anything about it");
        assert!(!is(1, 6), "a circle ends");
        // A game started the runtime (2), which started the next game.
        assert!(!families.is_ancestor(1, 3, &[2], started));
        assert!(families.is_ancestor(1, 2, &[2], started) && families.is_ancestor(2, 3, &[2], started));
    }
}
