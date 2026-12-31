//! Valve's archives (`.vpk`), as far as needed to read small files out of
//! them: a list of names, then the files' bytes.  The format is documented
//! in Valve's developer wiki.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The first four bytes.
const SIGNATURE: u32 = 0x55aa_1234;
/// The bytes are in the archive itself, not in another file beside it.
const IN_HERE: u16 = 0x7fff;
/// Larger lists or files are none that are looked for here: archives with
/// whole environments have gigabytes.
const LARGEST_LIST: u32 = 4 << 20;
const LARGEST_FILE: u32 = 4 << 20;
/// Most files that are read out of one archive.
const MOST_FILES: usize = 64;

/// The files in an archive whose name ends with `.extension`.
pub fn files(archive: &Path, extension: &str) -> Result<Vec<Vec<u8>>, String> {
    let read = || -> std::io::Result<Option<Vec<Vec<u8>>>> {
        let mut file = File::open(archive)?;
        let mut head = [0; 12];
        file.read_exact(&mut head)?;
        let word = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        let (version, length) = (word(4), word(8));
        let start = match version {
            1 => 12,
            2 => 28,
            _ => return Ok(None),
        };
        if word(0) != SIGNATURE || length > LARGEST_LIST {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(start))?;
        let mut list = vec![0; length as usize];
        file.read_exact(&mut list)?;
        let Some(entries) = entries(&list, extension) else { return Ok(None) };
        let mut found = Vec::new();
        for entry in entries.into_iter().filter(|entry| entry.archive == IN_HERE && entry.length <= LARGEST_FILE).take(MOST_FILES) {
            file.seek(SeekFrom::Start(start + u64::from(length) + u64::from(entry.offset)))?;
            let mut bytes = entry.begins_with;
            let had = bytes.len();
            bytes.resize(had + entry.length as usize, 0);
            file.read_exact(&mut bytes[had..])?;
            found.push(bytes);
        }
        Ok(Some(found))
    };
    match read() {
        Ok(Some(found)) => Ok(found),
        Ok(None) => Err(format!("{} is no archive that OpenVRX can read.", archive.display())),
        Err(error) => Err(format!("{} can't be read: {error}.", archive.display())),
    }
}

struct Entry {
    /// The first bytes of the file, which can be in the list.
    begins_with: Vec<u8>,
    archive: u16,
    offset: u32,
    length: u32,
}

/// What is left of the list.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    /// A name; `None` for an empty one, which ends a level of the list.
    fn name(&mut self) -> Option<Option<&'a [u8]>> {
        let end = self.0.iter().position(|byte| *byte == 0)?;
        let name = self.take(end + 1)?;
        Some((end > 0).then(|| &name[..end]))
    }
}

/// The entries with an extension.  The list has extensions, below them
/// folders, and below them names.
fn entries(list: &[u8], extension: &str) -> Option<Vec<Entry>> {
    let mut list = Reader(list);
    let mut found = Vec::new();
    while let Some(kind) = list.name()? {
        while list.name()?.is_some() {
            while list.name()?.is_some() {
                let _checksum = list.u32()?;
                let in_list = list.u16()?;
                let (archive, offset, length) = (list.u16()?, list.u32()?, list.u32()?);
                let _end = list.u16()?;
                let begins_with = list.take(in_list.into())?.to_vec();
                if kind.eq_ignore_ascii_case(extension.as_bytes()) {
                    found.push(Entry { begins_with, archive, offset, length });
                }
            }
        }
    }
    Some(found)
}

/// An archive with these files, for tests: extension, name and content.  The
/// first two bytes of each are in the list.
#[cfg(test)]
pub fn made_up(version: u32, files: &[(&str, &str, &[u8])]) -> Vec<u8> {
    let (mut list, mut data) = (Vec::new(), Vec::new());
    for (extension, name, content) in files {
        let (first, rest) = content.split_at(content.len().min(2));
        list.extend_from_slice(format!("{extension}\0folder\0{name}\0").as_bytes());
        list.extend_from_slice(&[0; 4]);
        list.extend_from_slice(&(first.len() as u16).to_le_bytes());
        list.extend_from_slice(&IN_HERE.to_le_bytes());
        list.extend_from_slice(&(data.len() as u32).to_le_bytes());
        list.extend_from_slice(&(rest.len() as u32).to_le_bytes());
        list.extend_from_slice(&[0xff; 2]);
        list.extend_from_slice(first);
        list.extend_from_slice(&[0, 0]);
        data.extend_from_slice(rest);
    }
    list.push(0);
    let mut archive = [SIGNATURE, version, list.len() as u32].map(u32::to_le_bytes).concat();
    archive.resize(if version == 2 { 28 } else { 12 }, 0);
    archive.extend(list);
    archive.extend(data);
    archive
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    #[test]
    fn small_files_are_read_out_of_an_archive() {
        let folder = Folder::new("vpk");
        for version in [1, 2] {
            let archive = made_up(version, &[("txt", "about", b"nothing"), ("json", "one", b"{\"a\": 1}"), ("json", "two", b"{}")]);
            let file = folder.write("sample.vpk", archive);
            assert_eq!(files(&file, "json").unwrap(), [b"{\"a\": 1}".to_vec(), b"{}".to_vec()]);
            assert!(files(&file, "png").unwrap().is_empty());
        }
    }

    #[test]
    fn a_broken_archive_is_an_error() {
        let folder = Folder::new("vpk-broken");
        let good = made_up(2, &[("json", "one", b"{\"a\": 1}")]);
        for length in [0, 11, 20, 40, good.len() - 1] {
            assert!(files(&folder.write("short.vpk", &good[..length]), "json").is_err(), "{length}");
        }
        assert!(files(&folder.write("other.vpk", made_up(3, &[])), "json").is_err());
        assert!(files(&folder.write("text.vpk", "just some text in a file"), "json").is_err());
        assert!(files(&folder.path().join("none.vpk"), "json").is_err());
    }
}
