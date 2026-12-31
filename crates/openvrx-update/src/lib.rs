//! Looks for a newer OpenVRX on GitHub, downloads its installer and hands
//! over to it.
//!
//! The way of an update:
//!
//! 1. The [`Updater`] asks GitHub for the newest release, shortly after the
//!    app has started and then twice a day.  Nothing about the user is sent:
//!    the question says no more than that OpenVRX asks.
//! 2. When the user clicks on Update, the release's installer is downloaded
//!    into the folder `updates` and compared with the size and the SHA-256
//!    that the release states.  Without those it isn't installed.
//! 3. The installer starts in its update mode ([`handover`]).  As soon as it
//!    has said that it is there, OpenVRX closes.  The installer puts itself in
//!    the place of the program, which is the same file, and starts it.
//! 4. The program that starts finds a note of how it went
//!    ([`handover::Outcome`]).
//!
//! Only Windows has a [`Client`].  On Linux OpenVRX is updated with the
//! package it came in, and [`Updater::start`] returns `None`.
//!
//! # Trying it out without GitHub
//!
//! The environment variable [`ADDRESS_VARIABLE`] (`OPENVRX_UPDATE_ADDRESS`)
//! names another address to ask, such as `http://127.0.0.1:8080/latest`.  It
//! answers as GitHub does: `tag_name`, and `assets` with `name`, `size`,
//! `browser_download_url` and `digest`.  Only `http` or `https` addresses at
//! `127.0.0.1` and `localhost` are used; anything else is an error, and
//! GitHub isn't asked instead.  The downloads must come from this PC, too.

mod address;
mod client;
mod download;
pub mod handover;
mod place;
mod release;
mod sha256;
mod store;
mod updater;
mod version;
#[cfg(windows)]
mod winhttp;

// Only Windows has something that asks it.
#[cfg(all(test, windows))]
mod server;

pub use address::{Address, Hosts, ADDRESS_VARIABLE};
pub use client::{Answer, Body, Client, Problem};
pub use place::{hold, open_to_delete, patiently, reason, PARKED, PATIENCE};
pub use release::{Installer, Release, Sum};
pub use sha256::Sha256;
pub use store::{folder, FOLDER};
pub use updater::{Activity, Newer, Options, Updater, View};
pub use version::Version;

/// Where OpenVRX is developed and published.
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// The page of a release, for the browser.
pub fn page(version: Version) -> String {
    format!("{REPOSITORY}/releases/tag/v{version}")
}
