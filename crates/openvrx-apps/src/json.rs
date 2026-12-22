//! JSON as other programs write it: with comments and commas too many, which
//! the parser of SteamVR (and of several drivers' tools) lets pass.

use std::io::Read;
use std::path::Path;

/// Larger than any list of applications; beyond it a file is something else.
const MAX_LENGTH: u64 = 16 * 1024 * 1024;

/// Read a file and parse it.
pub(crate) fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    parse(&read_limited(path).map_err(|error| error.to_string())?)
}

/// Read a text file of a size that makes sense.
pub(crate) fn read_limited(path: &Path) -> std::io::Result<String> {
    let mut data = Vec::new();
    std::fs::File::open(path)?.take(MAX_LENGTH + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_LENGTH {
        return Err(std::io::Error::other("it is far too large"));
    }
    Ok(String::from_utf8_lossy(&data).into_owned())
}

/// Parse text.
pub(crate) fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(&strict(text)).map_err(|error| error.to_string())
}

/// The text without what strict JSON doesn't have.  Everything keeps its
/// place, so that the line and column of an error are still right.
fn strict(text: &str) -> String {
    let mut data = text.as_bytes().to_vec();
    // The mark that some editors put in front of UTF-8.
    if data.starts_with(b"\xEF\xBB\xBF") {
        data[..3].fill(b' ');
    }
    let mut at = 0;
    // Where a comma is that nothing has followed yet.
    let mut comma = None;
    while at < data.len() {
        match data[at] {
            b'"' => {
                comma = None;
                at += 1;
                while at < data.len() && data[at] != b'"' {
                    at += if data[at] == b'\\' { 2 } else { 1 };
                }
                at += 1;
            }
            b'/' if matches!(data.get(at + 1), Some(b'/' | b'*')) => {
                let end = if data[at + 1] == b'/' {
                    data[at..].iter().position(|&byte| byte == b'\n').map(|length| at + length)
                } else {
                    data[at + 2..].windows(2).position(|pair| pair == b"*/").map(|length| at + 2 + length + 2)
                };
                let end = end.unwrap_or(data.len());
                data[at..end].iter_mut().filter(|byte| !byte.is_ascii_whitespace()).for_each(|byte| *byte = b' ');
                at = end;
            }
            byte => {
                match byte {
                    b',' => comma = Some(at),
                    b']' | b'}' => {
                        if let Some(comma) = comma.take() {
                            data[comma] = b' ';
                        }
                    }
                    byte if byte.is_ascii_whitespace() => {}
                    _ => comma = None,
                }
                at += 1;
            }
        }
    }
    // Only whole characters were overwritten, each byte with a space.
    String::from_utf8(data).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn comments_and_superfluous_commas_are_forgiven() {
        let text = "\u{feff}{ // ärger, \"x\": [\n \"a\": [1, 2, /* three, */ ], \"url\": \"http://x/*,]\", \"q\": \"a\\\"//b\", }\r\n// the end";
        assert_eq!(parse::<Value>(text).unwrap(), json!({ "a": [1, 2], "url": "http://x/*,]", "q": "a\"//b" }));
        assert_eq!(parse::<Value>("[]").unwrap(), json!([]));
    }

    #[test]
    fn what_is_broken_stays_broken_and_is_found_in_the_right_place() {
        for text in ["", "{", "[1 2]", "\"open", "\"open\\", "/* open", "{\"a\": }", "/", "[,,]", "// ü"] {
            assert!(parse::<Value>(text).is_err(), "{text:?}");
        }
        assert!(parse::<Value>("/* one\n two */\n[ x ]").unwrap_err().contains("line 3 column 3"));
    }
}
