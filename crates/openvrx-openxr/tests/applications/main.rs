//! Programs on this runtime, each in a process of its own.
//!
//! A test has two sides.  The test process has a whole runtime with a made-up
//! headset and controllers ([`host`]).  It starts itself once more as the
//! program: that process loads the library through the real OpenXR
//! loader, draws with a real graphics device, and tells the test what should
//! happen around it ([`world`]): "press the trigger", "end the runtime",
//! "which colour did you get there?".  The program does the checking, and the
//! test fails when the program does.
//!
//! Nothing is registered or installed; everything goes through the
//! environment of the program's process.  Two variables name files that
//! can't be part of the repository:
//!
//! * `OPENVRX_TEST_OPENXR_LOADER`: an `openxr_loader.dll` or
//!   `libopenxr_loader.so`.  Without it the
//!   programs talk to the library directly, as the loader would.  A loader
//!   older than 1.1 refuses programs that want OpenXR 1.1, and the tests with
//!   such programs fail.
//! * `OPENVRX_TEST_OPENXR_LAYERS`: a folder with the manifest of Khronos'
//!   core validation layer.  Without it nobody but the library checks what
//!   programs and library say to each other.
//!
//! `OPENVRX_TEST_OPENXR_PROGRAM` names a program of somebody else that
//! should be tried as well (`scenes/others.rs`).  With `OPENVRX_TEST_VERBOSE`
//! set, everything the programs write is shown.

mod app;
mod clock;
mod devices;
mod host;
mod input;
mod painter;
mod scenes;
mod world;
mod xr;
