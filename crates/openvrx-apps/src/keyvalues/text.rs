//! KeyValues written as text: `"name" "value"` and `"name" { … }`.

use super::{Node, Value, MAX_DEPTH};

/// A piece of the text.
#[derive(Debug, PartialEq)]
enum Piece {
    Open,
    Close,
    /// A name or a value, and whether it was in quotes.
    Word(String, bool),
}

/// Cuts the text into pieces.
struct Pieces<'a> {
    rest: &'a str,
    /// For messages; the first one is 1.
    line: usize,
}

impl Pieces<'_> {
    /// Step over white space and `//` comments.
    fn skip_blank(&mut self) {
        loop {
            let start = self.rest.find(|c: char| !c.is_whitespace()).unwrap_or(self.rest.len());
            self.take(start);
            if !self.rest.starts_with("//") {
                return;
            }
            let end = self.rest.find('\n').unwrap_or(self.rest.len());
            self.take(end);
        }
    }

    /// Take `length` bytes, which must end between two characters.
    fn take(&mut self, length: usize) -> &str {
        let (taken, rest) = self.rest.split_at(length);
        self.line += taken.bytes().filter(|&byte| byte == b'\n').count();
        self.rest = rest;
        taken
    }

    fn next(&mut self) -> Result<Option<Piece>, String> {
        self.skip_blank();
        let Some(first) = self.rest.chars().next() else {
            return Ok(None);
        };
        Ok(Some(match first {
            '{' => {
                self.take(1);
                Piece::Open
            }
            '}' => {
                self.take(1);
                Piece::Close
            }
            '"' => Piece::Word(self.quoted()?, true),
            _ => {
                let end = self.rest.find(|c: char| c.is_whitespace() || matches!(c, '{' | '}' | '"')).unwrap_or(self.rest.len());
                Piece::Word(self.take(end).to_owned(), false)
            }
        }))
    }

    fn quoted(&mut self) -> Result<String, String> {
        let line = self.line;
        self.take(1);
        let mut word = String::new();
        loop {
            let end = self.rest.find(['"', '\\']).ok_or_else(|| format!("line {line}: a quotation mark is never closed"))?;
            word.push_str(self.take(end));
            if self.rest.starts_with('"') {
                self.take(1);
                return Ok(word);
            }
            self.take(1);
            match self.rest.chars().next() {
                Some('n') => word.push('\n'),
                Some('t') => word.push('\t'),
                Some(c @ ('\\' | '"')) => word.push(c),
                // Not an escape: an old file with a bare backslash in a path.
                _ => {
                    word.push('\\');
                    continue;
                }
            }
            self.take(1);
        }
    }
}

/// Read a whole file.  The result is a list of what stands at the top.
pub(crate) fn parse_text(text: &str) -> Result<Node, String> {
    let mut pieces = Pieces { rest: text.trim_start_matches('\u{feff}'), line: 1 };
    // The lists that are open, the innermost last, each with its name.
    let mut open: Vec<(String, Vec<Node>)> = vec![(String::new(), Vec::new())];
    let mut name: Option<String> = None;
    while let Some(piece) = pieces.next()? {
        let line = pieces.line;
        match (piece, name.take()) {
            // `[$WIN32]` limits an entry to one system.  Steam's files on a
            // Windows PC are for Windows already.
            (Piece::Word(word, false), waiting) if word.starts_with("[$") => name = waiting,
            (Piece::Word(word, _), None) => name = Some(word),
            (Piece::Word(word, _), Some(name)) => {
                if let Some((_, nodes)) = open.last_mut() {
                    nodes.push(Node { name, value: Value::Text(word) });
                }
            }
            (Piece::Open, Some(name)) if open.len() < MAX_DEPTH => open.push((name, Vec::new())),
            (Piece::Open, Some(_)) => return Err(format!("line {line}: lists are nested too deeply")),
            (Piece::Open, None) => return Err(format!("line {line}: a list has no name")),
            (Piece::Close, Some(name)) => return Err(format!("line {line}: {name:?} has no value")),
            (Piece::Close, None) => match open.pop() {
                Some((name, nodes)) if !open.is_empty() => {
                    if let Some((_, outer)) = open.last_mut() {
                        outer.push(Node { name, value: Value::Nodes(nodes) });
                    }
                }
                _ => return Err(format!("line {line}: a list is closed that was never opened")),
            },
        }
    }
    if let Some(name) = name {
        return Err(format!("the file ends before the value of {name:?}"));
    }
    match open.pop() {
        Some((_, nodes)) if open.is_empty() => Ok(Node::root(nodes)),
        Some((name, _)) => Err(format!("the file ends inside of {name:?}")),
        None => Err("the file has no content".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_like_steams_is_read() {
        let text = "\"AppState\"\r\n{\r\n\t\"appid\"\t\t\"480\"\r\n\t\"name\"\t\t\"Space \\\"War\\\" – Ünïcode\"\r\n\
\t\"installdir\"\t\t\"Space\\\\War\"\r\n\
                    \t\"UserConfig\"\r\n\t{\r\n\t\t\"language\"\t\t\"english\"\r\n\t}\r\n\t\"MountedConfig\"\r\n\t{\r\n\t}\r\n}\r\n";
        let root = parse_text(text).unwrap();
        let app = root.get("appstate").unwrap();
        assert_eq!(app.number("appid"), Some(480));
        assert_eq!(app.text("name").as_deref(), Some("Space \"War\" – Ünïcode"));
        assert_eq!(app.text("installdir").as_deref(), Some("Space\\War"));
        assert_eq!(app.at(&["UserConfig", "Language"]).and_then(Node::as_text).as_deref(), Some("english"));
        assert_eq!(app.get("MountedConfig").map(|node| node.nodes().len()), Some(0));
    }

    #[test]
    fn comments_bare_words_and_conditions_are_understood() {
        let text = "\u{feff}// written by hand\nroot { // more\n  first 1 [$WIN32]\n  path \"C:\\Games\\new\"\n  \"list\" [$WIN32] { } }";
        let root = parse_text(text).unwrap();
        let list = root.get("root").unwrap();
        assert_eq!(list.number("first"), Some(1));
        // `\G` is no escape, `\n` is one.
        assert_eq!(list.text("path").as_deref(), Some("C:\\Games\new"));
        assert!(list.get("list").is_some());
        assert_eq!(list.nodes().len(), 3);
    }

    #[test]
    fn broken_files_are_refused_with_the_line() {
        for (text, says) in [
            ("\"a\"\n{\n\t\"b\" \"c\"\n", "ends inside of \"a\""),
            ("\"a\"\n\"b", "line 2: a quotation mark"),
            ("\"a\"\n{\n}\n}", "line 4: a list is closed"),
            ("\"a\"\n{\n\"b\"\n}", "line 4: \"b\" has no value"),
            ("{ }", "line 1: a list has no name"),
            ("\"a\"", "ends before the value of \"a\""),
        ] {
            let error = parse_text(text).unwrap_err();
            assert!(error.contains(says), "{text:?} gave {error:?}");
        }
        let deep = "\"a\" {".repeat(1000);
        assert!(parse_text(&deep).unwrap_err().contains("too deeply"));
    }

    #[test]
    fn an_empty_file_is_an_empty_list() {
        assert!(parse_text("").unwrap().nodes().is_empty());
        assert!(parse_text(" \r\n// nothing\r\n").unwrap().nodes().is_empty());
    }
}
