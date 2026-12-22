//! OpenVR's default runtime: the first entry of `runtime` in
//! `openvrpaths.vrpath`.  SteamVR, Steam and drivers' tools read and write the
//! same file, so everything else in it stays byte for byte as it is.

use std::io::ErrorKind;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::{io_error, DefaultError, Restored};
use crate::application::same_path;
use crate::files::replace_file;
use crate::launch::RuntimeFiles;

/// What was there before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Saved {
    /// OpenVRX's folder.
    ours: PathBuf,
    /// The whole file; `None` when there was none.
    before: Option<String>,
    /// The whole file with OpenVRX in it.
    pub after: String,
}

/// The default runtime's folder.
pub(super) fn present(path_file: &Path) -> Option<PathBuf> {
    let list = read(path_file).and_then(|text| text.map(|text| List::find(&text).map_err(|reason| broken(path_file, reason))).transpose());
    match list {
        Ok(list) => list?.entries.into_iter().next().map(PathBuf::from),
        Err(error) => {
            tracing::debug!("{error}");
            None
        }
    }
}

/// What to save, with what to write in it; `None` when there is nothing to do.
pub(super) fn plan(path_file: &Path, files: &RuntimeFiles, earlier: Option<&Saved>) -> Result<Option<Saved>, DefaultError> {
    let ours = files.openvr_folder.clone();
    let Some(text) = read(path_file)? else {
        // Programs also want the other two folders, or they don't start.
        let content = serde_json::json!({
            "config": [files.config], "external_drivers": [], "jsonid": "vrpathreg", "log": [files.logs], "runtime": [ours], "version": 1,
        });
        return Ok(Some(Saved { ours, before: None, after: format!("{content:#}") }));
    };
    let list = List::find(&text).map_err(|reason| broken(path_file, reason))?;
    if list.starts_with(&ours) {
        return Ok(None);
    }
    // After an update OpenVRX may be in another folder.  What was there before
    // its first change still is what was there before.
    let moved = earlier.filter(|saved| list.starts_with(&saved.ours));
    let others: Vec<String> =
        list.entries.iter().filter(|entry| !is(entry, &ours) && !moved.is_some_and(|saved| is(entry, &saved.ours))).cloned().collect();
    let entries: Vec<String> = std::iter::once(ours.to_string_lossy().into_owned()).chain(others.iter().cloned()).collect();
    let after = list.replaced(&text, &list.written_like(&text, &entries));
    let before = match moved {
        Some(saved) => saved.before.clone(),
        // OpenVRX was put in front before, and somebody went in front of it
        // since: SteamVR does that whenever it starts.  What there was
        // before is what there is now, without OpenVRX.
        None if earlier.is_some() && others.len() != list.entries.len() => Some(list.replaced(&text, &list.written_like(&text, &others))),
        None => Some(text),
    };
    Ok(Some(Saved { ours, before, after }))
}

/// Write the whole file.
pub(super) fn write(path_file: &Path, text: &str) -> Result<(), DefaultError> {
    replace_file(path_file, text.as_bytes()).map_err(io_error(format!("{} can't be written", path_file.display())))
}

/// Put back what was there.
pub(super) fn restore(path_file: &Path, saved: &Saved) -> Result<Restored, DefaultError> {
    let Some(text) = read(path_file)? else {
        return Ok(Restored::ChangedByOthers);
    };
    if text == saved.after {
        match &saved.before {
            Some(before) => write(path_file, before)?,
            None => std::fs::remove_file(path_file).map_err(io_error(format!("{} can't be removed", path_file.display())))?,
        }
        return Ok(Restored::AsItWas);
    }
    let list = List::find(&text).map_err(|reason| broken(path_file, reason))?;
    if List::find(&saved.after).is_ok_and(|written| written.entries == list.entries) {
        // Somebody has written the file, but not touched this list: a new
        // driver, for example.
        let before = saved.before.as_deref().unwrap_or("{}");
        let original = List::find(before).map(|list| if list.place.is_empty() { "[]" } else { &before[list.place] }).unwrap_or("[]");
        write(path_file, &list.replaced(&text, original))?;
        return Ok(Restored::AsItWas);
    }
    let others: Vec<String> = list.entries.iter().filter(|entry| !is(entry, &saved.ours)).cloned().collect();
    if others.len() != list.entries.len() {
        write(path_file, &list.replaced(&text, &list.written_like(&text, &others)))?;
    }
    Ok(Restored::ChangedByOthers)
}

fn broken(path_file: &Path, reason: String) -> DefaultError {
    DefaultError::Broken { path: path_file.to_owned(), reason }
}

fn is(entry: &str, folder: &Path) -> bool {
    same_path(Path::new(entry), folder)
}

fn read(path_file: &Path) -> Result<Option<String>, DefaultError> {
    let data = match std::fs::read(path_file) {
        Ok(data) => data,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(format!("{} can't be read", path_file.display()))(error)),
    };
    // Other bytes would be lost when it is written back.
    String::from_utf8(data).map(Some).map_err(|_| broken(path_file, "it isn't UTF-8".into()))
}

/// The list of runtimes in the file's text.
struct List {
    /// Where it is.  Empty when there is none: where it would have to go.
    place: Range<usize>,
    entries: Vec<String>,
}

impl List {
    fn find(text: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct PathFile<'a> {
            #[serde(borrow)]
            runtime: Option<&'a RawValue>,
        }
        // Serde would also take a list for the structure.
        let start = text.find('{').filter(|&at| text[..at].trim_start_matches('\u{feff}').trim().is_empty()).ok_or("it is no JSON object")?;
        let file: PathFile = serde_json::from_str(&text[start..]).map_err(|error| error.to_string())?;
        let Some(list) = file.runtime.map(RawValue::get) else {
            return Ok(Self { place: start + 1..start + 1, entries: Vec::new() });
        };
        let entries = serde_json::from_str(list).map_err(|error| format!("its list of runtimes: {error}"))?;
        // The raw value is a piece of the text itself.
        let at = list.as_ptr() as usize - text.as_ptr() as usize;
        Ok(Self { place: at..at + list.len(), entries })
    }

    fn starts_with(&self, folder: &Path) -> bool {
        self.entries.first().is_some_and(|first| is(first, folder))
    }

    /// The whole text with `list` in place of this one.
    fn replaced(&self, text: &str, list: &str) -> String {
        let (front, back) = (&text[..self.place.start], &text[self.place.end..]);
        if !self.place.is_empty() {
            return format!("{front}{list}{back}");
        }
        // An object that has something else in it goes on after a comma.
        let comma = if back.trim_start().starts_with('}') { "" } else { "," };
        format!("{front}\"runtime\" : {list}{comma}{back}")
    }

    /// A list with other entries, laid out as SteamVR does it.
    fn written_like(&self, text: &str, entries: &[String]) -> String {
        let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let entries: Vec<String> = entries.iter().map(|entry| format!("{end}\t\t{}", serde_json::Value::from(entry.as_str()))).collect();
        format!("[{}{end}\t]", entries.join(","))
    }
}
