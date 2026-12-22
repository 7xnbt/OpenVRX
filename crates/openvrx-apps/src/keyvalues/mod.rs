//! KeyValues, the format of Steam's own files: names with either a value or a
//! list of further names.  Most files are text, the large ones binary.
//!
//! Names are compared without regard to letter case, as Steam does.

mod binary;
mod text;

#[cfg(test)]
pub(crate) use binary::samples;
pub(crate) use binary::{parse_binary, Names, Reader};
pub(crate) use text::parse_text;

use std::borrow::Cow;

/// How deep lists may be nested.  Steam's files stay below ten; the limit is
/// for files that are broken.
const MAX_DEPTH: usize = 64;

/// A name with its value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Node {
    /// The name.
    pub name: String,
    /// The value.
    pub value: Value,
}

/// What a name stands for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    /// Further names.
    Nodes(Vec<Node>),
    /// A string; text files have nothing else.
    Text(String),
    /// A whole number.
    Integer(i64),
    /// A whole number that may need all 64 bits.
    Unsigned(u64),
    /// A number with a fraction.
    Float(f32),
}

impl Node {
    /// A list without a name, which is what a whole file is.
    fn root(nodes: Vec<Node>) -> Self {
        Self { name: String::new(), value: Value::Nodes(nodes) }
    }

    /// The names below this one; none when it has a value.
    pub fn nodes(&self) -> &[Node] {
        match &self.value {
            Value::Nodes(nodes) => nodes,
            _ => &[],
        }
    }

    /// The first entry called `name` below this one.
    pub fn get(&self, name: &str) -> Option<&Node> {
        self.nodes().iter().find(|node| node.name.eq_ignore_ascii_case(name))
    }

    /// An entry further down.
    pub fn at(&self, path: &[&str]) -> Option<&Node> {
        path.iter().try_fold(self, |node, name| node.get(name))
    }

    /// This entry's value as text; `None` for a list and for an empty value.
    ///
    /// Steam writes the same setting as a string in one app's data and as a
    /// number in another's, so nobody should look at the type.
    pub fn as_text(&self) -> Option<Cow<'_, str>> {
        match &self.value {
            Value::Nodes(_) => None,
            Value::Text(text) => (!text.is_empty()).then_some(Cow::Borrowed(text.as_str())),
            Value::Integer(number) => Some(Cow::Owned(number.to_string())),
            Value::Unsigned(number) => Some(Cow::Owned(number.to_string())),
            Value::Float(number) => Some(Cow::Owned(number.to_string())),
        }
    }

    /// The value of the entry `name` below this one as text.
    pub fn text(&self, name: &str) -> Option<Cow<'_, str>> {
        self.get(name)?.as_text()
    }

    /// The value of the entry `name` below this one as a number.
    pub fn number(&self, name: &str) -> Option<u64> {
        self.text(name)?.trim().parse().ok()
    }

    /// True when the entry `name` is there and not 0.
    pub fn flag(&self, name: &str) -> bool {
        self.number(name).is_some_and(|number| number != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, value: Value) -> Node {
        Node { name: name.into(), value }
    }

    #[test]
    fn values_are_read_whatever_type_steam_gave_them() {
        let root = Node::root(vec![
            node("OsArch", Value::Integer(64)),
            node("token", Value::Unsigned(u64::MAX)),
            node("width", Value::Float(1.5)),
            node("Flag", Value::Text("1".into())),
            node("off", Value::Text("0".into())),
            node("empty", Value::Text(String::new())),
            node("list", Value::Nodes(vec![node("Inner", Value::Text("x".into()))])),
        ]);
        assert_eq!(root.text("osarch").as_deref(), Some("64"));
        assert_eq!(root.text("token").as_deref(), Some("18446744073709551615"));
        assert_eq!(root.text("width").as_deref(), Some("1.5"));
        assert!(root.flag("flag") && root.flag("osarch"));
        assert!(!root.flag("off") && !root.flag("empty") && !root.flag("missing") && !root.flag("list"));
        assert_eq!(root.text("empty"), None);
        assert_eq!(root.text("list"), None);
        assert_eq!(root.at(&["LIST", "inner"]).and_then(Node::as_text).as_deref(), Some("x"));
        assert!(root.at(&["list", "nothing"]).is_none());
        assert!(root.nodes()[0].nodes().is_empty());
    }
}
