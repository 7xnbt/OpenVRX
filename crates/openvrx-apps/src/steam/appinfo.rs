//! What Steam knows about its apps: name, kind, VR support, how to start them.
//!
//! Steam keeps that in a cache with one of two layouts:
//!
//! * Newer versions spread it over the files `appcache\appinfo\appinfo_00.vdf`
//!   to `appinfo_ff.vdf`.  The layout was worked out from the files of a Steam
//!   installation of December 2026, and all of its records could be read.  What
//!   the index holds about an app has no fixed length, although it was the same
//!   for each of those: Steam itself goes by the length that is written there.
//! * Older versions have one file, `appcache\appinfo.vdf`.  Its layout comes
//!   from the public notes of the SteamDatabase project.  No such file was at
//!   hand, so only the samples of the tests below were ever read.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::keyvalues::{parse_binary, Names, Node, Reader};
use crate::ScanProblem;

/// First four bytes of one of the many files.
const SHARD: u32 = 0x0756_442A;
/// Its header: eleven numbers of four bytes.
const SHARD_HEADER: usize = 44;
/// What its index holds about one app at least: the app, where its record is,
/// how long that is, and how much more follows here.
const INDEX_ENTRY: usize = 16;
/// Every record starts with the SHA-1 of the rest.
const CHECKSUM: usize = 20;

/// First four bytes of the single file, oldest version first.
const SINGLE: [u32; 3] = [0x0756_4427, 0x0756_4428, 0x0756_4429];

/// A record, or why it couldn't be read.
type Record = (u32, Result<Node, String>);

/// Read what Steam knows about the apps in `wanted`.
///
/// The nodes are those called `appinfo`.  An app that Steam has no
/// information about is simply missing; what is broken is also reported.
pub(crate) fn read(steam: &Path, wanted: &BTreeSet<u32>, problems: &mut Vec<ScanProblem>) -> BTreeMap<u32, Node> {
    let cache = steam.join("appcache");
    let mut found = BTreeMap::new();
    let mut unreadable: Vec<(PathBuf, String)> = Vec::new();
    let mut take = |path: &Path, records: Result<Vec<Record>, String>| match records {
        Ok(records) => {
            for (id, record) in records {
                match record {
                    Ok(node) => {
                        found.entry(id).or_insert(node);
                    }
                    Err(error) => problems.push(ScanProblem::new(path, format!("Steam's information about app {id} is broken: {error}"))),
                }
            }
        }
        Err(error) => unreadable.push((path.to_owned(), error)),
    };

    let folder = cache.join("appinfo");
    match std::fs::read_dir(&folder) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.starts_with("appinfo_") && name.ends_with(".vdf") {
                    let path = entry.path();
                    take(&path, File::open(&path).map_err(|e| e.to_string()).and_then(|mut file| read_shard(&mut file, wanted)));
                }
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => take(&folder, Err(error.to_string())),
    }

    let path = cache.join("appinfo.vdf");
    match File::open(&path).and_then(|file| Ok((file.metadata()?.len(), file))) {
        // Newer versions leave an empty file behind.
        Ok((0, _)) => {}
        Ok((_, file)) => take(&path, read_single(&mut BufReader::new(file), wanted)),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => take(&path, Err(error.to_string())),
    }
    problems.extend(in_one_line(unreadable));
    found
}

/// What to say about files that can't be read.  A new version of Steam may
/// have changed all 256 of them, which is still only one thing to say.
fn in_one_line(mut unreadable: Vec<(PathBuf, String)>) -> Option<ScanProblem> {
    unreadable.sort();
    let others = match unreadable.len() {
        0 | 1 => String::new(),
        2 => " The same goes for another file.".into(),
        count => format!(" The same goes for {} other files.", count - 1),
    };
    let (path, error) = unreadable.into_iter().next()?;
    let message = format!("Steam's information about some of its apps can't be read, so their own files have to do: {error}.{others}");
    Some(ScanProblem::new(&path, message))
}

/// Read `length` bytes from where `file` stands.  A length that is wrong
/// costs no memory: nothing is set aside before it is read.
fn part(file: &mut impl Read, length: u64) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    let read = file.take(length).read_to_end(&mut data).map_err(|e| e.to_string())?;
    if read as u64 == length {
        Ok(data)
    } else {
        Err("it is shorter than it says".into())
    }
}

fn number(file: &mut impl Read) -> Result<u32, String> {
    Reader::new(&part(file, 4)?).u32()
}

/// The names that records refer to by number.
fn names(data: &[u8], count: u32) -> Result<Vec<String>, String> {
    let names: Vec<String> = data.split(|&byte| byte == 0).map(|name| String::from_utf8_lossy(name).into_owned()).collect();
    // Each ends with a zero byte, so there is a piece after the last one.
    if names.len() > count as usize {
        Ok(names)
    } else {
        Err("its table of names is damaged".into())
    }
}

/// The node `appinfo` of a record.
fn record(data: &[u8], table: Names) -> Result<Node, String> {
    let root = parse_binary(data, table)?;
    root.get("appinfo").cloned().ok_or_else(|| "it isn't about an app".into())
}

/// Read one of the many files.
fn read_shard(file: &mut (impl Read + Seek), wanted: &BTreeSet<u32>) -> Result<Vec<Record>, String> {
    let header = part(file, SHARD_HEADER as u64)?;
    let mut fields = [0; SHARD_HEADER / 4];
    let mut reader = Reader::new(&header);
    for field in &mut fields {
        *field = reader.u32()?;
    }
    let [magic, _universe, _shard, _shards, apps, index_length, name_count, name_length, data_length, index_check, header_check] = fields;
    if magic != SHARD {
        return Err(format!("its format ({magic:#010x}) is unknown to this version of OpenVRX"));
    }
    if crc32(&header[..SHARD_HEADER - 4]) != header_check {
        return Err("its header is damaged".into());
    }
    if u64::from(index_length) < u64::from(apps) * INDEX_ENTRY as u64 {
        return Err(format!("its index of {index_length} bytes is too short for {apps} apps"));
    }
    let front = part(file, u64::from(index_length) + u64::from(name_length))?;
    if crc32(&front) != index_check {
        return Err("its index is damaged, or Steam is just writing it".into());
    }
    let (index, table) = front.split_at(index_length as usize);
    let table = names(table, name_count)?;
    let start = (SHARD_HEADER + front.len()) as u64;

    let mut records = Vec::new();
    let mut index = Reader::new(index);
    for _ in 0..apps {
        let (id, offset, length, more) = (index.u32()?, index.u32()?, index.u32()?, index.u32()?);
        // Versions, times and checksums, which nobody needs here.
        index.bytes(more as usize)?;
        if !wanted.contains(&id) {
            continue;
        }
        let content = if u64::from(offset) + u64::from(length) > u64::from(data_length) || (length as usize) < CHECKSUM {
            Err("its place in the file is wrong".into())
        } else {
            file.seek(SeekFrom::Start(start + u64::from(offset))).map_err(|e| e.to_string()).and_then(|_| part(file, length.into()))
        };
        records.push((id, content.and_then(|data| record(&data[CHECKSUM..], Names::Table(&table)))));
    }
    if !index.is_empty() {
        return Err(format!("its index goes on after its {apps} apps"));
    }
    Ok(records)
}

/// Read the single file of older versions.
fn read_single(file: &mut (impl Read + Seek), wanted: &BTreeSet<u32>) -> Result<Vec<Record>, String> {
    let fail = |e: std::io::Error| e.to_string();
    let magic = number(file)?;
    let version = SINGLE.iter().position(|known| *known == magic);
    let version = version.ok_or_else(|| format!("its format ({magic:#010x}) is unknown to this version of OpenVRX"))?;
    let _universe = number(file)?;
    let table = if version == 2 {
        let place = Reader::new(&part(file, 8)?).u64()?;
        let back = file.stream_position().map_err(fail)?;
        file.seek(SeekFrom::Start(place)).map_err(fail)?;
        let count = number(file)?;
        let mut data = Vec::new();
        file.read_to_end(&mut data).map_err(fail)?;
        file.seek(SeekFrom::Start(back)).map_err(fail)?;
        Some(names(&data, count)?)
    } else {
        None
    };
    let table = table.as_deref().map_or(Names::Inline, Names::Table);
    // State, time, access token, checksum and change number; newer versions
    // add a second checksum.
    let before = 4 + 4 + 8 + CHECKSUM + 4 + if version > 0 { CHECKSUM } else { 0 };

    let mut records = Vec::new();
    loop {
        let id = number(file)?;
        if id == 0 {
            return Ok(records);
        }
        let length = number(file)?;
        if !wanted.contains(&id) {
            file.seek(SeekFrom::Current(length.into())).map_err(fail)?;
            continue;
        }
        let data = part(file, length.into())?;
        let content = data.get(before..).ok_or_else(|| "it is too short".to_owned());
        records.push((id, content.and_then(|content| record(content, table))));
    }
}

/// The checksum that zip files use as well.
fn crc32(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut index = 0;
        while index < 256 {
            let mut value = index as u32;
            let mut bit = 0;
            while bit < 8 {
                value = if value & 1 == 1 { 0xEDB8_8320 ^ (value >> 1) } else { value >> 1 };
                bit += 1;
            }
            table[index] = value;
            index += 1;
        }
        table
    };
    !data.iter().fold(!0, |sum, &byte| TABLE[((sum ^ u32::from(byte)) & 0xFF) as usize] ^ (sum >> 8))
}

/// Writes samples for the tests of everything that reads this cache.
#[cfg(test)]
pub(crate) mod samples {
    use super::*;
    use crate::keyvalues::samples::write;

    /// One of the many files, with these apps.
    pub fn shard(number: u32, apps: &[(u32, Node)]) -> Vec<u8> {
        shard_with(number, apps, |_| 64)
    }

    /// The same.  `more`: how much its index holds about an app beyond what
    /// there is about each.
    pub fn shard_with(number: u32, apps: &[(u32, Node)], more: impl Fn(u32) -> u32) -> Vec<u8> {
        let (mut table, mut index, mut data) = (Vec::new(), Vec::new(), Vec::new());
        for (id, node) in apps {
            let mut record = vec![0xAA; CHECKSUM];
            write(std::slice::from_ref(node), &mut table, &mut record);
            let mut entry = Vec::new();
            for field in [*id, data.len() as u32, record.len() as u32, more(*id)] {
                entry.extend(field.to_le_bytes());
            }
            entry.resize(INDEX_ENTRY + more(*id) as usize, 0xBB);
            index.extend(entry);
            data.extend(record);
        }
        let index_length = index.len() as u32;
        let names: Vec<u8> = table.iter().flat_map(|name: &String| name.bytes().chain(Some(0))).collect();
        index.extend(&names);
        let mut file = Vec::new();
        let sizes = [apps.len() as u32, index_length, table.len() as u32, names.len() as u32, data.len() as u32];
        for field in [SHARD, 1, number, 256].into_iter().chain(sizes).chain(Some(crc32(&index))) {
            file.extend(field.to_le_bytes());
        }
        file.extend(crc32(&file).to_le_bytes());
        file.extend(index);
        file.extend(data);
        file
    }

    /// The single file in its newest version, with these apps.
    pub fn single(apps: &[(u32, Node)]) -> Vec<u8> {
        let (mut table, mut body) = (Vec::new(), Vec::new());
        for (id, node) in apps {
            let mut record = vec![0; 60];
            write(std::slice::from_ref(node), &mut table, &mut record);
            body.extend(id.to_le_bytes());
            body.extend((record.len() as u32).to_le_bytes());
            body.extend(record);
        }
        body.extend(0u32.to_le_bytes());
        let mut file = Vec::new();
        file.extend(SINGLE[2].to_le_bytes());
        file.extend(1u32.to_le_bytes());
        file.extend((16 + body.len() as u64).to_le_bytes());
        file.extend(body);
        file.extend((table.len() as u32).to_le_bytes());
        file.extend(table.iter().flat_map(|name: &String| name.bytes().chain(Some(0))));
        file
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::keyvalues::Value;

    fn app(id: u32, name: &str) -> (u32, Node) {
        let text = |key: &str, value: &str| Node { name: key.into(), value: Value::Text(value.into()) };
        let common = Node { name: "common".into(), value: Value::Nodes(vec![text("name", name)]) };
        let id_node = Node { name: "appid".into(), value: Value::Integer(id.into()) };
        (id, Node { name: "appinfo".into(), value: Value::Nodes(vec![id_node, common]) })
    }

    fn name(node: &Node) -> String {
        node.at(&["common", "name"]).and_then(Node::as_text).unwrap().into_owned()
    }

    #[test]
    fn the_checksum_is_the_one_of_zip_files() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        // An empty file of the cache has 0 there.
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn only_the_wanted_apps_are_read_from_a_shard() {
        let file = samples::shard(3, &[app(480, "Spacewar"), app(570, "Other"), app(620980, "Cube")]);
        let wanted = BTreeSet::from([480, 620980, 999]);
        let records = read_shard(&mut Cursor::new(&file), &wanted).unwrap();
        let names: Vec<_> = records.iter().map(|(id, node)| (*id, name(node.as_ref().unwrap()))).collect();
        assert_eq!(names, [(480, "Spacewar".into()), (620980, "Cube".into())]);
        let empty = samples::shard(4, &[]);
        assert!(read_shard(&mut Cursor::new(&empty), &wanted).unwrap().is_empty());
    }

    #[test]
    fn the_index_may_hold_more_about_one_app_than_about_another() {
        // Steam reads the length of each, so they needn't be the same.
        let more = |id: u32| match id {
            480 => 64,
            570 => 0,
            _ => 100,
        };
        let file = samples::shard_with(3, &[app(480, "First"), app(570, "Other"), app(620980, "Cube"), app(620990, "Last")], more);
        let records = read_shard(&mut Cursor::new(&file), &BTreeSet::from([480, 620980, 620990])).unwrap();
        let names: Vec<_> = records.iter().map(|(id, node)| (*id, name(node.as_ref().unwrap()))).collect();
        assert_eq!(names, [(480, "First".into()), (620980, "Cube".into()), (620990, "Last".into())]);
    }

    /// Write the checksums of a file anew after a change to its first part.
    fn checked_again(mut file: Vec<u8>) -> Vec<u8> {
        let number = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let front = SHARD_HEADER + number(20) + number(28);
        let sum = crc32(&file[SHARD_HEADER..front]).to_le_bytes();
        file[36..40].copy_from_slice(&sum);
        let sum = crc32(&file[..40]).to_le_bytes();
        file[40..44].copy_from_slice(&sum);
        file
    }

    #[test]
    fn an_index_that_contradicts_itself_is_refused_with_what_is_wrong() {
        let good = samples::shard(3, &[app(480, "First"), app(570, "Other")]);
        let wanted = BTreeSet::from([480]);
        let read = |at: usize, value: u32| {
            let mut file = good.clone();
            file[at..at + 4].copy_from_slice(&value.to_le_bytes());
            read_shard(&mut Cursor::new(checked_again(file)), &wanted)
        };
        assert!(read(16, 2).is_ok(), "as it was");
        assert!(read(16, 1).unwrap_err().contains("goes on after its 1 apps"));
        assert!(read(16, 11).unwrap_err().contains("too short for 11 apps"));
        assert!(read(16, 3).unwrap_err().contains("ends in the middle"));
        assert!(read(SHARD_HEADER + 12, u32::MAX).unwrap_err().contains("ends in the middle"));
    }

    #[test]
    fn many_files_that_cannot_be_read_are_one_line() {
        let steam = crate::testing::TempFolder::new("appinfo-many");
        let folder = steam.path().join("appcache").join("appinfo");
        std::fs::create_dir_all(&folder).unwrap();
        let mut unknown = samples::shard(0, &[]);
        unknown[0] += 1;
        let say = |files: u32| {
            for number in 0..files {
                std::fs::write(folder.join(format!("appinfo_{number:02x}.vdf")), &unknown).unwrap();
            }
            let mut problems = Vec::new();
            assert!(read(steam.path(), &BTreeSet::from([1]), &mut problems).is_empty());
            assert_eq!(problems.len(), 1, "{problems:?}");
            assert!(problems[0].place.ends_with("appinfo_00.vdf") && problems[0].message.contains("0x0756442b"), "{problems:?}");
            problems.remove(0).message
        };
        assert!(!say(1).contains("same goes"));
        assert!(say(2).contains("another file"));
        assert!(say(256).contains("255 other files"));
    }

    #[test]
    fn a_damaged_shard_is_noticed() {
        let good = samples::shard(3, &[app(480, "Spacewar")]);
        let wanted = BTreeSet::from([480]);
        let read = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut file = good.clone();
            change(&mut file);
            read_shard(&mut Cursor::new(file), &wanted)
        };
        assert!(read(&|f| f[0] ^= 1).unwrap_err().contains("unknown to this version"));
        assert!(read(&|f| f[16] ^= 1).unwrap_err().contains("header is damaged"));
        assert!(read(&|f| f[50] ^= 1).unwrap_err().contains("index is damaged"));
        assert!(read(&|f| f.truncate(20)).unwrap_err().contains("shorter"));
        // Damage in one record costs only that record.
        let records = read(&|f| f.truncate(f.len() - 1)).unwrap();
        assert!(records[0].1.is_err());
        for at in 0..good.len() {
            let _ = read(&|f| f[at] = 0xFF); // any answer is fine, as long as there is one
        }
    }

    #[test]
    fn the_single_file_of_older_versions_is_read_in_all_three_versions() {
        let wanted = BTreeSet::from([620980]);
        let check = |file: Vec<u8>| {
            let records = read_single(&mut Cursor::new(file), &wanted).unwrap();
            assert_eq!(records.len(), 1);
            assert_eq!(name(records[0].1.as_ref().unwrap()), "Cube");
        };
        check(samples::single(&[app(480, "Spacewar"), app(620980, "Cube")]));
        // The two oldest write names as text.  The second has one checksum more.
        for (version, before) in [(0, 40), (1, 60)] {
            let mut file = Vec::new();
            file.extend(SINGLE[version].to_le_bytes());
            file.extend(1u32.to_le_bytes());
            for (id, title) in [(480u32, "Spacewar"), (620980, "Cube")] {
                let mut record = vec![0; before];
                record.extend(b"\0appinfo\0\0common\0\x01name\0");
                record.extend(title.as_bytes());
                record.extend([0, 8, 8, 8]);
                file.extend(id.to_le_bytes());
                file.extend((record.len() as u32).to_le_bytes());
                file.extend(record);
            }
            file.extend(0u32.to_le_bytes());
            check(file);
        }
        let error = read_single(&mut Cursor::new(b"\x30\x44\x56\x07\x01\0\0\0".to_vec()), &wanted).unwrap_err();
        assert!(error.contains("0x07564430"), "{error}");
    }

    #[test]
    fn both_layouts_are_looked_at_and_damage_is_reported() {
        let steam = crate::testing::TempFolder::new("appinfo");
        let folder = steam.path().join("appcache").join("appinfo");
        std::fs::create_dir_all(&folder).unwrap();
        let wanted = BTreeSet::from([1, 2, 3]);
        std::fs::write(folder.join("appinfo_00.vdf"), samples::shard(0, &[app(1, "One, new")])).unwrap();
        std::fs::write(folder.join("appinfo_01.vdf"), b"broken").unwrap();
        std::fs::write(folder.join("appinfo_01.vdf.tmp"), b"not looked at").unwrap();
        std::fs::write(steam.path().join("appcache").join("appinfo.vdf"), samples::single(&[app(1, "One, old"), app(2, "Two")])).unwrap();
        let mut problems = Vec::new();
        let found = read(steam.path(), &wanted, &mut problems);
        assert_eq!(found.iter().map(|(id, node)| (*id, name(node))).collect::<Vec<_>>(), [(1, "One, new".into()), (2, "Two".into())]);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].place.ends_with("appinfo_01.vdf"));

        // The empty file that newer versions leave is nothing to report.
        std::fs::write(steam.path().join("appcache").join("appinfo.vdf"), b"").unwrap();
        std::fs::remove_file(folder.join("appinfo_01.vdf")).unwrap();
        let mut problems = Vec::new();
        assert_eq!(read(steam.path(), &wanted, &mut problems).len(), 1);
        assert_eq!(problems, []);
        // Nor is a Steam without any cache.
        assert!(read(&steam.path().join("elsewhere"), &wanted, &mut problems).is_empty());
        assert_eq!(problems, []);
    }
}
