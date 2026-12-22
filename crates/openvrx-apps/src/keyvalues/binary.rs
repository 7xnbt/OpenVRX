//! KeyValues in binary: a byte for the type, the name, the value.
//!
//! The numbers of the types are public knowledge, written down by the
//! projects SteamKit and SteamDatabase.  Values are little endian.

use super::{Node, Value, MAX_DEPTH};

const TYPE_LIST: u8 = 0;
const TYPE_STRING: u8 = 1;
const TYPE_I32: u8 = 2;
const TYPE_F32: u8 = 3;
const TYPE_POINTER: u8 = 4;
const TYPE_WIDE_STRING: u8 = 5;
const TYPE_COLOR: u8 = 6;
const TYPE_U64: u8 = 7;
const TYPE_END: u8 = 8;
const TYPE_I64: u8 = 10;
const TYPE_OTHER_END: u8 = 11;

/// How names are written.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Names<'a> {
    /// As text, every time.
    Inline,
    /// As the number of an entry in this table.
    Table(&'a [String]),
}

/// Takes values off the front of some data.
pub(crate) struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { rest: data }
    }

    pub fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    pub fn bytes(&mut self, count: usize) -> Result<&'a [u8], String> {
        if count > self.rest.len() {
            return Err("the data ends in the middle of a value".into());
        }
        let (taken, rest) = self.rest.split_at(count);
        self.rest = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut array = [0; N];
        array.copy_from_slice(self.bytes(N)?);
        Ok(array)
    }

    pub fn u32(&mut self) -> Result<u32, String> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn u64(&mut self) -> Result<u64, String> {
        self.array().map(u64::from_le_bytes)
    }

    /// Text up to the next zero byte, which is taken too.
    pub fn string(&mut self) -> Result<String, String> {
        let end = self.rest.iter().position(|&byte| byte == 0).ok_or("the data ends in the middle of a string")?;
        let text = String::from_utf8_lossy(&self.rest[..end]).into_owned();
        self.rest = &self.rest[end + 1..];
        Ok(text)
    }

    fn wide_string(&mut self) -> Result<String, String> {
        let mut units = Vec::new();
        loop {
            match u16::from_le_bytes(self.array()?) {
                0 => return Ok(String::from_utf16_lossy(&units)),
                unit => units.push(unit),
            }
        }
    }
}

/// Read one record: a list that ends exactly where the data does.
pub(crate) fn parse_binary(data: &[u8], names: Names) -> Result<Node, String> {
    let mut reader = Reader::new(data);
    // The lists that are open, the innermost last, each with its name.
    let mut open: Vec<(String, Vec<Node>)> = vec![(String::new(), Vec::new())];
    while let Some((own_name, mut nodes)) = open.pop() {
        let kind = reader.array::<1>()?[0];
        if matches!(kind, TYPE_END | TYPE_OTHER_END) {
            let Some((_, outer)) = open.last_mut() else {
                return if reader.is_empty() { Ok(Node::root(nodes)) } else { Err("something follows the end of the data".into()) };
            };
            outer.push(Node { name: own_name, value: Value::Nodes(nodes) });
            continue;
        }
        let name = match names {
            Names::Inline => reader.string()?,
            Names::Table(table) => {
                let index = reader.u32()?;
                table.get(index as usize).cloned().ok_or_else(|| format!("name {index} isn't in the table of names"))?
            }
        };
        let value = match kind {
            TYPE_LIST => {
                // This list and the one around it count too.
                if open.len() + 2 > MAX_DEPTH {
                    return Err("lists are nested too deeply".into());
                }
                open.push((own_name, nodes));
                open.push((name, Vec::new()));
                continue;
            }
            TYPE_STRING => Value::Text(reader.string()?),
            TYPE_WIDE_STRING => Value::Text(reader.wide_string()?),
            TYPE_I32 => Value::Integer(i32::from_le_bytes(reader.array()?).into()),
            TYPE_POINTER | TYPE_COLOR => Value::Integer(reader.u32()?.into()),
            TYPE_F32 => Value::Float(f32::from_le_bytes(reader.array()?)),
            TYPE_U64 => Value::Unsigned(reader.u64()?),
            TYPE_I64 => Value::Integer(i64::from_le_bytes(reader.array()?)),
            other => return Err(format!("{name:?} has the unknown type {other}")),
        };
        nodes.push(Node { name, value });
        open.push((own_name, nodes));
    }
    Err("the data has no content".into())
}

/// Writes samples for the tests of everything that reads this format.
#[cfg(test)]
pub(crate) mod samples {
    use super::*;

    /// Write `nodes` with their names in `table`, which grows as needed.
    pub fn write(nodes: &[Node], table: &mut Vec<String>, out: &mut Vec<u8>) {
        for node in nodes {
            let name = |out: &mut Vec<u8>, table: &mut Vec<String>| {
                let index = table.iter().position(|known| *known == node.name).unwrap_or_else(|| {
                    table.push(node.name.clone());
                    table.len() - 1
                });
                out.extend((index as u32).to_le_bytes());
            };
            match &node.value {
                Value::Nodes(inner) => {
                    out.push(TYPE_LIST);
                    name(out, table);
                    write(inner, table, out);
                }
                Value::Text(text) => {
                    out.push(TYPE_STRING);
                    name(out, table);
                    out.extend(text.as_bytes());
                    out.push(0);
                }
                Value::Integer(number) => {
                    out.push(TYPE_I32);
                    name(out, table);
                    out.extend((*number as i32).to_le_bytes());
                }
                Value::Unsigned(number) => {
                    out.push(TYPE_U64);
                    name(out, table);
                    out.extend(number.to_le_bytes());
                }
                Value::Float(number) => {
                    out.push(TYPE_F32);
                    name(out, table);
                    out.extend(number.to_le_bytes());
                }
            }
        }
        out.push(TYPE_END);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_is_read() {
        let mut data = Vec::new();
        let mut entry = |kind: u8, name: &str, value: &[u8]| {
            data.push(kind);
            data.extend(name.as_bytes());
            data.push(0);
            data.extend(value);
        };
        entry(TYPE_LIST, "app", &[]);
        entry(TYPE_STRING, "name", "Ünï\0".as_bytes());
        entry(TYPE_I32, "minus", &(-2i32).to_le_bytes());
        entry(TYPE_F32, "half", &0.5f32.to_le_bytes());
        entry(TYPE_POINTER, "pointer", &7u32.to_le_bytes());
        entry(TYPE_WIDE_STRING, "wide", &[b'h', 0, b'i', 0, 0, 0]);
        entry(TYPE_COLOR, "color", &9u32.to_le_bytes());
        entry(TYPE_U64, "big", &u64::MAX.to_le_bytes());
        entry(TYPE_I64, "long", &i64::MIN.to_le_bytes());
        data.extend([TYPE_END, TYPE_OTHER_END]);
        let root = parse_binary(&data, Names::Inline).unwrap();
        let app = root.get("app").unwrap();
        let values: Vec<_> = app.nodes().iter().map(|node| (node.name.as_str(), node.value.clone())).collect();
        assert_eq!(
            values,
            [
                ("name", Value::Text("Ünï".into())),
                ("minus", Value::Integer(-2)),
                ("half", Value::Float(0.5)),
                ("pointer", Value::Integer(7)),
                ("wide", Value::Text("hi".into())),
                ("color", Value::Integer(9)),
                ("big", Value::Unsigned(u64::MAX)),
                ("long", Value::Integer(i64::MIN)),
            ]
        );
    }

    #[test]
    fn names_from_a_table_give_the_same_tree() {
        let tree = vec![Node {
            name: "appinfo".into(),
            value: Value::Nodes(vec![
                Node { name: "appid".into(), value: Value::Integer(480) },
                Node { name: "common".into(), value: Value::Nodes(vec![Node { name: "name".into(), value: Value::Text("Spacewar".into()) }]) },
            ]),
        }];
        let (mut table, mut data) = (Vec::new(), Vec::new());
        samples::write(&tree, &mut table, &mut data);
        assert_eq!(parse_binary(&data, Names::Table(&table)).unwrap(), Node::root(tree));
        assert!(parse_binary(&data, Names::Table(&table[..1])).unwrap_err().contains("isn't in the table"));
    }

    #[test]
    fn data_cut_off_anywhere_is_an_error_and_never_a_panic() {
        let tree = vec![Node {
            name: "a".into(),
            value: Value::Nodes(vec![
                Node { name: "text".into(), value: Value::Text("value".into()) },
                Node { name: "number".into(), value: Value::Unsigned(1) },
            ]),
        }];
        let (mut table, mut data) = (Vec::new(), Vec::new());
        samples::write(&tree, &mut table, &mut data);
        for length in 0..data.len() {
            assert!(parse_binary(&data[..length], Names::Table(&table)).is_err(), "{length} bytes were accepted");
        }
        data.push(0);
        assert!(parse_binary(&data, Names::Table(&table)).unwrap_err().contains("follows the end"));
        // Any byte wrong must not take the process down.
        data.pop();
        for at in 0..data.len() {
            for byte in [0, 1, 5, 8, 9, 0x7f, 0xff] {
                let mut broken = data.clone();
                broken[at] = byte;
                let _ = parse_binary(&broken, Names::Table(&table)); // either is fine, as long as it returns
                let _ = parse_binary(&broken, Names::Inline);
            }
        }
    }

    #[test]
    fn endless_nesting_is_refused() {
        let data = [TYPE_LIST, b'a', 0].repeat(100_000);
        assert!(parse_binary(&data, Names::Inline).unwrap_err().contains("too deeply"));
        assert!(parse_binary(&[], Names::Inline).is_err());
    }
}
