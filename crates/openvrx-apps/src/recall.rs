//! What the last search found: `found.json` in OpenVRX's data folder.
//!
//! The first search after Windows has started reads hundreds of files that
//! aren't in memory yet, which takes seconds.  Until it is over, the list of
//! the last time is as good as certain, and nobody has to wait for it.  The
//! file is only a copy: without it, or when it is damaged, there is simply
//! nothing to go by until the search is over.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::files::replace_file;
use crate::json;
use crate::view::Sources;

/// Name of the file.
const FILE: &str = "found.json";
/// Goes up when what is in the file means something else.
const FORMAT: u32 = 1;

/// Under what conditions something was found.  Under others the search would
/// find something else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Conditions {
    format: u32,
    /// The version of OpenVRX: another one may judge programs differently.
    version: String,
    /// The user's language, which the names are in.
    language: String,
}

impl Conditions {
    fn now(language: &str) -> Self {
        Self { format: FORMAT, version: env!("CARGO_PKG_VERSION").to_owned(), language: language.to_owned() }
    }
}

#[derive(Serialize)]
struct Written<'a> {
    conditions: Conditions,
    sources: &'a Sources,
}

#[derive(Deserialize)]
struct Read {
    conditions: Conditions,
    sources: Sources,
}

fn file(data: &Path) -> PathBuf {
    data.join(FILE)
}

/// What was found the last time, if that still holds.
pub(crate) fn read(data: &Path, language: &str) -> Option<Sources> {
    let path = file(data);
    if !path.exists() {
        return None;
    }
    match json::read::<Read>(&path) {
        Ok(read) => (read.conditions == Conditions::now(language)).then_some(read.sources),
        Err(error) => {
            // The next search writes it anew.
            tracing::debug!(%error, "the applications of the last time can't be read");
            None
        }
    }
}

/// Keep what was found for the next time.  A file that says the same already
/// is left alone.
pub(crate) fn write(data: &Path, language: &str, sources: &Sources) {
    let path = file(data);
    let written = serde_json::to_vec(&Written { conditions: Conditions::now(language), sources }).map_err(std::io::Error::from);
    let done = written.and_then(|text| {
        if std::fs::read(&path).is_ok_and(|known| known == text) {
            return Ok(());
        }
        replace_file(&path, &text)
    });
    if let Err(error) = done {
        // Only the next start takes longer.
        tracing::debug!(%error, "the applications aren't remembered for the next start");
    }
}
