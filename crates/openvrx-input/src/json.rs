//! JSON as games write it: with comments, with commas before closing
//! brackets, and sometimes with something left over after the end.

use serde_json::{Map, Number, Value};

/// Deepest nesting.  Real files have less than ten levels.
const DEEPEST: usize = 64;

/// What is wrong with a text, and where.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{what} in line {line}")]
pub struct JsonError {
    /// What was expected.
    pub what: &'static str,
    /// Counted from 1.
    pub line: usize,
}

/// Read the first value in `text`.  What comes after it is ignored.
pub fn parse(text: &str) -> Result<Value, JsonError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = Reader { text, at: 0 };
    reader.value(0)
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn error(&self, what: &'static str) -> JsonError {
        let read = &self.text.as_bytes()[..self.at.min(self.text.len())];
        JsonError { what, line: read.iter().filter(|b| **b == b'\n').count() + 1 }
    }

    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    /// The next byte that means something.
    fn peek(&mut self) -> Option<u8> {
        loop {
            let rest = self.rest();
            let trimmed = rest.trim_start();
            let skipped = if trimmed.len() < rest.len() {
                rest.len() - trimmed.len()
            } else if rest.starts_with("//") {
                rest.find('\n').unwrap_or(rest.len())
            } else if rest.starts_with("/*") {
                rest.find("*/").map_or(rest.len(), |end| end + 2)
            } else {
                return rest.bytes().next();
            };
            self.at += skipped;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, JsonError> {
        if depth > DEEPEST {
            return Err(self.error("too many brackets"));
        }
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Value::String),
            Some(_) => self.word(),
            None => Err(self.error("a value is missing")),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, JsonError> {
        self.at += 1;
        let mut object = Map::new();
        loop {
            match self.peek() {
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Value::Object(object));
                }
                Some(b',') => self.at += 1,
                Some(b'"') => {
                    let key = self.string()?;
                    if self.peek() != Some(b':') {
                        return Err(self.error("a colon is missing"));
                    }
                    self.at += 1;
                    let value = self.value(depth + 1)?;
                    object.insert(key, value);
                }
                _ => return Err(self.error("a name or a closing bracket is missing")),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, JsonError> {
        self.at += 1;
        let mut array = Vec::new();
        loop {
            match self.peek() {
                Some(b']') => {
                    self.at += 1;
                    return Ok(Value::Array(array));
                }
                Some(b',') => self.at += 1,
                Some(_) => array.push(self.value(depth + 1)?),
                None => return Err(self.error("a closing bracket is missing")),
            }
        }
    }

    /// Text in quotes.  Paths with single backslashes are common mistakes, so
    /// an unknown escape stands for itself.
    fn string(&mut self) -> Result<String, JsonError> {
        self.at += 1;
        let mut string = String::new();
        loop {
            let Some(c) = self.rest().chars().next() else { return Err(self.error("a quotation mark is missing")) };
            self.at += c.len_utf8();
            match c {
                '"' => return Ok(string),
                '\\' => self.escape(&mut string),
                c => string.push(c),
            }
        }
    }

    fn escape(&mut self, string: &mut String) {
        let Some(c) = self.rest().chars().next() else { return };
        self.at += c.len_utf8();
        match c {
            'n' => string.push('\n'),
            't' => string.push('\t'),
            'r' => string.push('\r'),
            'b' => string.push('\u{8}'),
            'f' => string.push('\u{c}'),
            '"' | '\\' | '/' => string.push(c),
            'u' => {
                let Some(first) = self.unit() else { return string.push_str("\\u") };
                let mut units = vec![first];
                if (0xd800..0xdc00).contains(&first) && self.rest().starts_with("\\u") {
                    self.at += 2;
                    units.extend(self.unit());
                }
                string.extend(char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')));
            }
            other => {
                string.push('\\');
                string.push(other);
            }
        }
    }

    /// Four hexadecimal digits.
    fn unit(&mut self) -> Option<u16> {
        let digits = self.rest().get(..4)?;
        let unit = u16::from_str_radix(digits, 16).ok()?;
        self.at += 4;
        Some(unit)
    }

    /// A number, `true`, `false` or `null`.
    fn word(&mut self) -> Result<Value, JsonError> {
        let rest = self.rest();
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.' | '_'))).unwrap_or(rest.len());
        let word = rest[..end].to_owned();
        let value = match word.to_ascii_lowercase().as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "null" => Value::Null,
            number => {
                let whole = number.parse::<i64>().ok().map(Number::from);
                let number = whole.or_else(|| number.parse().ok().and_then(Number::from_f64));
                Value::Number(number.ok_or_else(|| self.error("a value is missing"))?)
            }
        };
        self.at += end;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn files_as_people_write_them_can_be_read() {
        let text = "\u{feff}// Made by hand.\n{ \"a\": [1, 2.5, \"x\",], /* old: \"b\": 2 */ \"c\": {\"d\": True,}, }\n} what?";
        assert_eq!(parse(text), Ok(json!({"a": [1, 2.5, "x"], "c": {"d": true}})));
        assert_eq!(parse(r#"["a\"\\\/\u00e4\ud83d\ude00\n", "C:\games"]"#), Ok(json!(["a\"\\/ä😀\n", "C:\\games"])));
        assert_eq!(parse(r#"{"a": -1e3, "b": null}"#), Ok(json!({"a": -1000.0, "b": null})));
    }

    #[test]
    fn what_can_not_be_understood_is_an_error_with_a_line() {
        for (text, line) in [("", 1), ("{\n\"a\" 1}", 2), ("[1,\n2", 2), ("{\"a\": \"b", 1), ("hello", 1), ("[}", 1), ("{,", 1)] {
            assert_eq!(parse(text).map_err(|error| error.line), Err(line), "{text:?}");
        }
        let deep = "[".repeat(100_000);
        assert_eq!(parse(&deep).unwrap_err().what, "too many brackets");
        // Cut off in the middle of a character's escape.
        assert!(parse("\"\\u12").is_err() && parse("\"\\").is_err());
    }
}
