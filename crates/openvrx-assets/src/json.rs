//! Lenient JSON: SteamVR's resource files are hand-written and frequently
//! contain trailing commas and `//` comments, which SteamVR's own parser
//! accepts.  We strip both (outside of strings) before handing the text to
//! `serde_json`.

use std::path::Path;

use crate::AssetError;

/// Remove comments and trailing commas outside string literals.
pub fn clean(text: &str) -> String {
    let b = text.trim_start_matches('\u{feff}').as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' {
            // Copy the whole string literal, honouring escapes.
            out.push(c);
            i += 1;
            while i < b.len() {
                let d = b[i];
                out.push(d);
                i += 1;
                if d == b'\\' && i < b.len() {
                    out.push(b[i]);
                    i += 1;
                } else if d == b'"' {
                    break;
                }
            }
            continue;
        }
        if c == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        if c == b',' {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < b.len() && (b[j] == b'}' || b[j] == b']') {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_default()
}

/// Read and parse a JSON file leniently.
pub fn read(path: &Path) -> Result<serde_json::Value, AssetError> {
    let bytes = std::fs::read(path).map_err(|e| AssetError::io(path, e))?;
    let text = String::from_utf8_lossy(&bytes);
    first_value(&clean(&text)).map_err(|e| AssetError::parse(path, e))
}

/// The first value of a text.  What follows doesn't count: SteamVR's file for
/// the Vive's controller has a brace too many at its end.
fn first_value(text: &str) -> Result<serde_json::Value, String> {
    match serde_json::Deserializer::from_str(text).into_iter().next() {
        Some(value) => value.map_err(|e| e.to_string()),
        None => Err("it is empty".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{clean, first_value};

    #[test]
    fn a_brace_too_many_at_the_end_does_no_harm() {
        assert_eq!(first_value("{ \"a\": 1 }\n}").unwrap()["a"], 1);
        assert!(first_value("{ \"a\": ").is_err() && first_value(" ").is_err());
    }

    #[test]
    fn strips_trailing_commas_and_comments_but_not_inside_strings() {
        let text = "{\n  // comment\n  \"a\": \"x, }\", /* block */\n  \"b\": [1, 2,],\n  \"url\": \"http://x\",\n}";
        let v: serde_json::Value = serde_json::from_str(&clean(text)).unwrap();
        assert_eq!(v["a"], "x, }");
        assert_eq!(v["b"], serde_json::json!([1, 2]));
        assert_eq!(v["url"], "http://x");
    }
}
