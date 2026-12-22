//! Reading settings files that have broken or unknown values in them.
//!
//! One bad value must not cost the user all the others.  A file is read as a
//! whole first; only when that fails are its values put on top of the
//! defaults one by one, and each one that can't be used is reported with its
//! place and the reason.

use serde::de::DeserializeOwned;
use serde::Serialize;
use toml::{Table, Value};

/// After this many mistakes in its syntax a text isn't taken for a settings
/// file any more.
const MAX_REPAIRS: usize = 64;

/// The settings in `text`, without the lines that aren't valid TOML.  Those
/// are reported in `problems` with their line number.
pub fn table(text: &str, problems: &mut Vec<String>) -> Table {
    let mut lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
    for _ in 0..MAX_REPAIRS {
        let mistake = match parse_lines(&lines) {
            Ok(table) => return table,
            Err(mistake) => mistake,
        };
        problems.push(format!("line {}: {}", mistake.line + 1, mistake.message));
        // The line the parser stumbles over isn't always the one to blame: an
        // array that was never closed goes wrong at the next setting.  Leave
        // out whatever lets the parser get furthest.
        let furthest = candidates(&lines, mistake.line)
            .into_iter()
            .map(|left_out| {
                let mut rest = lines.clone();
                rest[left_out.clone()].fill("");
                let next = parse_lines(&rest).err().map_or(usize::MAX, |m| m.line);
                (next, left_out)
            })
            // The first of equals: it leaves out the least.
            .reduce(|best, other| if other.0 > best.0 { other } else { best });
        match furthest {
            Some((next, left_out)) if next > mistake.line => lines[left_out].fill(""),
            // Nothing helps, so the file ends here.
            _ => lines.truncate(mistake.line.min(lines.len().saturating_sub(1))),
        }
    }
    problems.push("too many mistakes; nothing of it is used".to_owned());
    Table::new()
}

struct Mistake {
    /// Counted from 0.
    line: usize,
    message: String,
}

fn parse_lines(lines: &[&str]) -> Result<Table, Mistake> {
    let text = lines.join("\n");
    toml::from_str::<Table>(&text).map_err(|e| {
        let at = e.span().map_or(0, |span| span.start.min(text.len()));
        let line = text.as_bytes()[..at].iter().filter(|b| **b == b'\n').count();
        Mistake { line, message: one_line(e.message()) }
    })
}

fn one_line(message: &str) -> String {
    message.lines().map(str::trim).collect::<Vec<_>>().join(", ")
}

/// Whether a line is the `[name]` of a group of settings.
fn is_header(line: &str) -> bool {
    line.starts_with('[')
}

/// Whether a line begins a setting or a group, rather than being a part of a
/// longer value.
fn begins(line: &str) -> bool {
    let key = |c: char| c.is_alphanumeric() || "_-.\"' ".contains(c);
    is_header(line) || line.split_once('=').is_some_and(|(name, _)| !name.trim().is_empty() && name.trim().chars().all(key))
}

/// What could be left out because of a mistake at `line`, smallest first.
fn candidates(lines: &[&str], line: usize) -> Vec<std::ops::Range<usize>> {
    let line = line.min(lines.len().saturating_sub(1));
    if lines.is_empty() {
        return Vec::new();
    }
    // Without its header a group's settings would count as another group's.
    let group = |from: usize| from..(from + 1..lines.len()).find(|i| is_header(lines[*i])).unwrap_or(lines.len());
    if is_header(lines[line]) {
        return vec![group(line)];
    }
    let end = (line + 1..lines.len()).find(|i| begins(lines[*i])).unwrap_or(lines.len());
    let start = (0..=line).rev().find(|i| begins(lines[*i])).unwrap_or(0);
    let before = (0..start).rev().find(|i| begins(lines[*i])).map(|i| if is_header(lines[i]) { group(i) } else { i..start });
    [Some(line..line + 1), Some(start..end), before].into_iter().flatten().collect()
}

/// Settings of type `T` from a table.  What can't be used has its default and
/// is reported in `problems`; `place` goes in front of its name there.
pub fn fit<T: Serialize + DeserializeOwned + Default>(table: Table, place: &str, problems: &mut Vec<String>) -> T {
    let value = match parse::<T>(&table) {
        Ok(value) => value,
        Err(whole) => match Table::try_from(T::default()) {
            Ok(mut good) => {
                merge::<T>(&mut good, &mut Vec::new(), table.clone(), place, problems);
                parse(&good).unwrap_or_default()
            }
            Err(e) => {
                tracing::error!(error = %e, "these defaults can't be written as TOML");
                problems.push(format!("{place}{}", one_line(whole.message())));
                T::default()
            }
        },
    };
    // Settings of another version are no mistake of the user's.
    if let Ok(known) = Table::try_from(&value) {
        let mut unknown = Vec::new();
        unknown_keys(&table, &known, place, &mut unknown);
        if !unknown.is_empty() {
            tracing::info!(settings = ?unknown, "settings this version doesn't use");
        }
    }
    value
}

fn parse<T: DeserializeOwned>(table: &Table) -> Result<T, toml::de::Error> {
    T::deserialize(Value::Table(table.clone()))
}

/// Put `from` at `path` in `root`, leaving out whatever `T` can't be read
/// with.
fn merge<T: DeserializeOwned>(root: &mut Table, path: &mut Vec<String>, from: Table, place: &str, problems: &mut Vec<String>) {
    for (key, value) in from {
        path.push(key);
        let old = put(root, path, Some(value.clone()));
        if let Err(e) = parse::<T>(root) {
            match (old, value) {
                (Some(Value::Table(old)), Value::Table(new)) => {
                    put(root, path, Some(Value::Table(old)));
                    merge::<T>(root, path, new, place, problems);
                }
                // A group the defaults don't have, such as the style of one
                // element: its values one by one, if it can be empty.
                (None, Value::Table(new)) if {
                    put(root, path, Some(Value::Table(Table::new())));
                    parse::<T>(root).is_ok()
                } =>
                {
                    merge::<T>(root, path, new, place, problems);
                }
                (old, _) => {
                    put(root, path, old);
                    problems.push(format!("{place}{}: {}", path.join("."), one_line(e.message())));
                }
            }
        }
        path.pop();
    }
}

/// Set the value at `path`, or remove it; returns the old one.
fn put(root: &mut Table, path: &[String], value: Option<Value>) -> Option<Value> {
    let (last, parents) = path.split_last()?;
    let mut table = root;
    for key in parents {
        table = table.get_mut(key)?.as_table_mut()?;
    }
    match value {
        Some(value) => table.insert(last.clone(), value),
        None => table.remove(last),
    }
}

fn unknown_keys(given: &Table, known: &Table, place: &str, out: &mut Vec<String>) {
    for (key, value) in given {
        match (value, known.get(key)) {
            (_, None) => out.push(format!("{place}{key}")),
            (Value::Table(given), Some(Value::Table(known))) => unknown_keys(given, known, &format!("{place}{key}."), out),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Size {
        #[default]
        Small,
        Large,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Window {
        size: Size,
        radius: f32,
        colors: Vec<u8>,
    }

    impl Default for Window {
        fn default() -> Self {
            Window { size: Size::Small, radius: 12.0, colors: vec![1, 2] }
        }
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
    #[serde(default)]
    struct Settings {
        zoom: f32,
        name: String,
        place: Option<[f32; 2]>,
        window: Window,
        places: BTreeMap<String, Window>,
    }

    fn read(text: &str) -> (Settings, Vec<String>) {
        let mut problems = Vec::new();
        let table = table(text, &mut problems);
        (fit(table, "", &mut problems), problems)
    }

    const GOOD: &str = "zoom = 1.5\nname = \"x\"\n[window]\nsize = \"large\"\nradius = 3.0\ncolors = [\n    7,\n    8,\n]\n";

    #[test]
    fn a_sound_file_is_read_without_remarks() {
        let window = Window { size: Size::Large, radius: 3.0, colors: vec![7, 8] };
        let (settings, problems) = read(GOOD);
        assert_eq!(settings, Settings { zoom: 1.5, name: "x".into(), window, ..Settings::default() });
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(read(""), (Settings::default(), vec![]));
        // Notepad's byte order mark and Windows' line ends.
        assert_eq!(read(&format!("\u{feff}{}", GOOD.replace('\n', "\r\n"))).0, settings);
    }

    #[test]
    fn each_broken_value_falls_back_alone() {
        let text = GOOD.replace("\"large\"", "\"gigantic\"").replace("zoom = 1.5", "zoom = \"big\"");
        let (settings, problems) = read(&text);
        let window = Window { size: Size::Small, radius: 3.0, colors: vec![7, 8] };
        assert_eq!(settings, Settings { zoom: 0.0, name: "x".into(), window, ..Settings::default() });
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().any(|p| p.starts_with("zoom: ")) && problems.iter().any(|p| p.starts_with("window.size: ")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("gigantic")), "{problems:?}");
    }

    #[test]
    fn a_table_of_the_wrong_kind_keeps_the_rest() {
        let (settings, problems) = read("window = 5\nplace = [1.0]\nname = \"kept\"\n[places.a]\nradius = 1.0\n[places.b]\nradius = \"wide\"\n");
        assert_eq!((settings.name.as_str(), settings.window, settings.place), ("kept", Window::default(), None));
        // A group that can be empty keeps its other values.
        assert_eq!(settings.places.keys().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(settings.places["b"], Window::default());
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems.iter().any(|p| p.starts_with("places.b.radius:")), "{problems:?}");
    }

    #[test]
    fn a_new_group_that_cannot_be_empty_goes_as_a_whole() {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        struct Place {
            x: f32,
            y: f32,
        }
        #[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
        #[serde(default)]
        struct Places {
            places: BTreeMap<String, Place>,
        }
        let mut problems = Vec::new();
        let table = table("[places.a]
x = 1.0
y = 2.0
[places.b]
x = 1.0
", &mut problems);
        let read: Places = fit(table, "", &mut problems);
        assert_eq!(read.places.keys().collect::<Vec<_>>(), ["a"]);
        assert_eq!(problems.len(), 1, "{problems:?}");
    }

    #[test]
    fn lines_that_are_no_toml_are_left_out() {
        for (broken, name) in [
            (GOOD.replace("zoom = 1.5", "zoom = 1..5"), "a malformed number"),
            (GOOD.replace("zoom = 1.5", "zoom 1.5"), "a missing ="),
            (GOOD.replace("zoom = 1.5", "what is this?"), "other text"),
            (GOOD.replace("zoom = 1.5", "zoom = \"1.5"), "an open string"),
            (GOOD.replace("zoom = 1.5", "zoom = [\n    1.5,"), "an array that isn't closed"),
            (GOOD.replace("zoom = 1.5", "name = \"y\"\nname = \"z\"").replace("name = \"x\"", ""), "a setting given twice"),
        ] {
            let (settings, problems) = read(&broken);
            assert_eq!(settings.zoom, 0.0, "{name}");
            assert_eq!(settings.window, Window { size: Size::Large, radius: 3.0, colors: vec![7, 8] }, "{name}");
            assert_eq!(problems.len(), 1, "{name}: {problems:?}");
            assert!(problems[0].starts_with("line "), "{name}: {problems:?}");
        }
    }

    #[test]
    fn a_broken_header_takes_its_settings_with_it() {
        let (settings, problems) = read("zoom = 1.0\n[window\nradius = 3.0\nzoom = 9.0\n[places.a]\nradius = 2.0\n");
        assert_eq!((settings.zoom, settings.window), (1.0, Window::default()));
        assert_eq!(settings.places["a"].radius, 2.0);
        assert_eq!(problems.len(), 1, "{problems:?}");
        // The same group twice: the first one counts.
        let (settings, problems) = read("[window]\nradius = 3.0\n[window]\nradius = 4.0\nsize = \"large\"\n[places.a]\nradius = 2.0\n");
        assert_eq!((settings.window.radius, settings.window.size, settings.places.len()), (3.0, Size::Small, 1));
        assert_eq!(problems.len(), 1, "{problems:?}");
    }

    #[test]
    fn a_file_that_ends_early_keeps_what_is_whole() {
        for cut in 0..GOOD.len() {
            let (settings, _) = read(&GOOD[..cut]);
            if cut > GOOD.find("radius").unwrap() {
                assert_eq!((settings.zoom, settings.window.size), (1.5, Size::Large), "cut after {cut} bytes");
            }
        }
    }

    #[test]
    fn nonsense_gives_the_defaults_and_ends() {
        let noise: String = (0..40_000u32).map(|i| char::from((i.wrapping_mul(2_654_435_761) >> 25) as u8 % 96 + 32)).collect();
        let lines = noise.as_bytes().chunks(40).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join("\n");
        for text in [noise.as_str(), lines.as_str(), "\0\0\0\0", "[[[[", "= = =\n= =\n"] {
            let (settings, problems) = read(text);
            assert_eq!(settings, Settings::default());
            assert!(!problems.is_empty() && problems.len() <= MAX_REPAIRS + 1);
        }
    }

    #[test]
    fn settings_of_another_version_are_named() {
        let given: Table = toml::from_str("zoom = 1.0\nspin = 3\n[window]\nradius = 1.0\nglow = true\n").unwrap();
        let known = Table::try_from(Settings::default()).unwrap();
        let mut unknown = Vec::new();
        unknown_keys(&given, &known, "", &mut unknown);
        assert_eq!(unknown, ["spin", "window.glow"]);
    }
}
