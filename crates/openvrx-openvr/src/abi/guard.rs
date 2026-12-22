//! What stands between a program and the code that answers it.

use std::any::type_name;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU32, Ordering};

use super::{Answer, StructAnswer};
use crate::program::{self, Program};

/// Calls that haven't returned yet, on all threads.
static IN_PROGRESS: AtomicU32 = AtomicU32::new(0);

struct InProgress;

impl InProgress {
    fn new() -> Self {
        IN_PROGRESS.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for InProgress {
    fn drop(&mut self) {
        IN_PROGRESS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Number of method calls that are being answered right now.
pub fn calls_in_progress() -> u32 {
    IN_PROGRESS.load(Ordering::Acquire)
}

/// Run `work`, and return `None` when it panics: nothing may unwind into a
/// program.  `what` is for the log.
pub fn guarded<R>(what: &str, work: impl FnOnce() -> R) -> Option<R> {
    // Nothing that is shared stays half changed in a way that matters: locks
    // are taken by `openvrx_core`'s rule of ignoring poison, and every value
    // behind them is valid at any time.
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(answer) => Some(answer),
        Err(panic) => {
            let message = panic.downcast_ref::<&str>().copied().or_else(|| panic.downcast_ref::<String>().map(String::as_str));
            tracing::error!(what, message = message.unwrap_or("?"), "a call went wrong");
            None
        }
    }
}

/// The program, for as long as a call takes.
fn with_program<R>(what: &'static str, work: impl FnOnce(&Program) -> R) -> Option<R> {
    let _in_progress = InProgress::new();
    let program = program::current()?;
    guarded(what, || work(&program))
}

pub(super) fn serve<F, R: Answer>(work: impl FnOnce(&Program) -> R) -> R {
    with_program(type_name::<F>(), work).unwrap_or_else(R::failed)
}

pub(super) fn serve_struct<F, R: StructAnswer>(work: impl FnOnce(&Program) -> R) -> R {
    with_program(type_name::<F>(), work).unwrap_or_else(R::failed)
}
