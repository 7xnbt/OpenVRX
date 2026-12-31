//! Reading files that other programs wrote.

use std::io::{ErrorKind, Read as _};
use std::path::Path;

/// Larger files are none of those that are looked for here.
const LARGEST: u64 = 8 << 20;

/// The text of a file, whatever its encoding is, or why there is none.
pub fn text(file: &Path) -> Result<String, String> {
    let failed = |error: std::io::Error| match error.kind() {
        ErrorKind::NotFound => format!("There is no file {}.", file.display()),
        _ => format!("{} can't be read: {error}", file.display()),
    };
    let opened = std::fs::File::open(file).map_err(failed)?;
    let mut bytes = Vec::new();
    opened.take(LARGEST + 1).read_to_end(&mut bytes).map_err(failed)?;
    if bytes.len() as u64 > LARGEST {
        return Err(format!("{} is too large.", file.display()));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The values of a key in one of Steam's lists: quoted words, one after the
/// other, with lists in braces.
pub fn values(list: &str, key: &str) -> Vec<String> {
    let mut words: Vec<Option<String>> = Vec::new();
    let mut letters = list.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '"' => {
                let mut word = String::new();
                while let Some(letter) = letters.next() {
                    match letter {
                        '"' => break,
                        '\\' => word.extend(letters.next()),
                        _ => word.push(letter),
                    }
                }
                words.push(Some(word));
            }
            // What stands beside a brace is no value.
            '{' | '}' => words.push(None),
            _ => {}
        }
    }
    let mut found = Vec::new();
    let mut at = 0;
    while at < words.len() {
        match (&words[at], words.get(at + 1)) {
            (Some(name), Some(Some(value))) => {
                if name.eq_ignore_ascii_case(key) {
                    found.push(value.clone());
                }
                at += 2;
            }
            _ => at += 1,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_in_steams_lists_are_found() {
        let list = r#""AppState" { "appid" "7" "name"  "A \"small\" game" "path" "D:\\Games" "UserConfig" { "Name" "other" } }"#;
        assert_eq!(values(list, "name"), ["A \"small\" game", "other"]);
        assert_eq!(values(list, "path"), [r"D:\Games"]);
        assert!(values(list, "AppState").is_empty() && values("\"open", "open").is_empty());
    }

    #[test]
    fn a_missing_file_is_told_as_such() {
        assert!(text(Path::new("no/such/file")).unwrap_err().starts_with("There is no file"));
    }
}
