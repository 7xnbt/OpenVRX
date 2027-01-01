//! Watch the compositor at work: a simulated headset, its picture in a small
//! window on the desktop, and a program that draws something.
//!
//! ```text
//! cargo run --release -p openvrx-compositor --features renderer,testing --example watch -- [seconds] [--software] [--no-window]
//! ```
//!
//! It shows, one after the other: the surroundings, a program, panels that
//! another program hangs in front of it, the dashboard over it, the boundary
//! while somebody walks towards it, 120 overlays at once, and the surroundings
//! again.  Afterwards it says how evenly the pictures came and what they cost.
//! If `OPENVRX_TEST_PICTURES` names a folder, it gets a picture of each part.

#[path = "../../tests/renderer/common.rs"]
// The tests need more of it.
#[allow(dead_code, unused_imports)]
mod common;
mod scene;
mod show;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod system;

fn main() {
    match show::Options::read() {
        Ok(options) => show::run(&options),
        Err(problem) => {
            eprintln!("{problem}");
            std::process::exit(2);
        }
    }
}
