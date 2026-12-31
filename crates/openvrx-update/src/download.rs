//! Bringing an installer here, whole and as it was published.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::client::{open, Client, Problem};
use crate::place::{patiently, reason, PATIENCE};
use crate::release::Installer;
use crate::sha256::{self, Sha256};

/// Ending of a file that isn't all there yet.
pub(crate) const PART: &str = ".part";

/// An installer that is here, whole and right.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Downloaded {
    pub file: PathBuf,
    pub size: u64,
    pub sum: [u8; 32],
}

/// A file that is deleted unless it was finished.
struct Partial(PathBuf);

impl Drop for Partial {
    fn drop(&mut self) {
        // After a success it has another name.  A leftover is deleted at the
        // next start.
        let _ = std::fs::remove_file(&self.0);
    }
}

fn disk(error: std::io::Error) -> Problem {
    Problem::Disk(reason(&error))
}

/// Download `installer` into `folder`, unless it is there already.  `number`
/// tells apart downloads that run at the same time: one that was canceled
/// may take a moment to notice.
pub(crate) fn download(
    client: &dyn Client,
    installer: &Installer,
    folder: &Path,
    number: u64,
    canceled: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<Downloaded, Problem> {
    std::fs::create_dir_all(folder).map_err(disk)?;
    let sum = installer.sum(client)?;
    let file = folder.join(&installer.name);
    let done = Downloaded { file, size: installer.size, sum };
    if done.is_right().unwrap_or(false) {
        tracing::info!(file = %done.file.display(), "the installer is here already");
        return Ok(done);
    }

    let part = Partial(folder.join(format!("{}.{number}{PART}", installer.name)));
    let mut answer = open(client, &installer.address, "application/octet-stream")?;
    if answer.length.is_some_and(|length| length != installer.size) {
        return Err(Problem::WrongFile);
    }
    let mut out = File::create(&part.0).map_err(disk)?;
    let mut hash = Sha256::default();
    let mut buffer = vec![0; 64 << 10];
    let mut here = 0;
    loop {
        if canceled.load(Ordering::Relaxed) {
            return Err(Problem::Canceled);
        }
        let read = answer.body.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        here += read as u64;
        if here > installer.size {
            return Err(Problem::WrongFile);
        }
        hash.update(&buffer[..read]);
        out.write_all(&buffer[..read]).map_err(disk)?;
        progress(here);
    }
    if here < installer.size {
        return Err(Problem::CutOff);
    }
    let found = hash.finish();
    if found != sum {
        tracing::error!(expected = sha256::write(&sum), found = sha256::write(&found), "the download has another checksum");
        return Err(Problem::WrongFile);
    }
    out.sync_all().map_err(disk)?;
    drop(out);
    patiently(PATIENCE, || std::fs::rename(&part.0, &done.file)).map_err(disk)?;
    tracing::info!(file = %done.file.display(), "the installer was downloaded and is right");
    Ok(done)
}

impl Downloaded {
    /// Whether the file is still what was published.
    fn is_right(&self) -> std::io::Result<bool> {
        let file = File::open(&self.file)?;
        Ok(file.metadata()?.len() == self.size && Sha256::of(file)? == (self.sum, self.size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::{Address, Hosts};
    use crate::client::fake::{Page, Pages};
    use crate::release::Sum;
    use crate::store::tests::Temp;

    const FILE: &str = "https://github.com/setup.exe";
    const NAME: &str = "openvrx-0.1.4-setup.exe";

    fn published(bytes: &[u8]) -> Installer {
        let (sum, size) = Sha256::of(bytes).unwrap();
        Installer { name: NAME.into(), address: Address::parse(FILE, Hosts::GitHub).unwrap(), size, sum: Sum::Known(sum) }
    }

    fn bytes() -> Vec<u8> {
        (0..200_000u32).map(|i| (i % 253) as u8).collect()
    }

    fn fetch(pages: &Pages, installer: &Installer, folder: &Path) -> Result<Downloaded, Problem> {
        download(pages, installer, folder, 1, &AtomicBool::new(false), |_| {})
    }

    fn files(folder: &Path) -> Vec<String> {
        std::fs::read_dir(folder).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect()
    }

    #[test]
    fn a_download_has_its_name_only_once_it_is_right() {
        let temp = Temp::new("download");
        let folder = temp.0.join("made").join("for it");
        let pages = Pages::with([(FILE, Page::of(bytes()))]);
        let mut seen = Vec::new();
        let done = download(&pages, &published(&bytes()), &folder, 7, &AtomicBool::new(false), |here| {
            if seen.is_empty() {
                assert_eq!(files(&folder), [format!("{NAME}.7.part")]);
            }
            seen.push(here);
        });
        let done = done.unwrap();
        assert_eq!((files(&folder), std::fs::read(&done.file).unwrap()), (vec![NAME.to_owned()], bytes()));
        assert!(seen.is_sorted() && seen.last() == Some(&200_000), "{seen:?}");
    }

    #[test]
    fn whatever_isnt_the_published_file_is_deleted() {
        let temp = Temp::new("wrong");
        let installer = published(&bytes());
        let mut other = bytes();
        other[100_000] ^= 1;
        let longer = [bytes(), vec![0]].concat();
        let shorter = bytes()[..199_999].to_vec();
        let silent = |bytes: &[u8]| Page { says_length: false, ..Page::of(bytes) };
        for (page, problem) in [
            (Page::of(other), Problem::WrongFile),
            (Page::of(longer.clone()), Problem::WrongFile),
            (silent(&longer), Problem::WrongFile),
            (Page::of(shorter.clone()), Problem::WrongFile),
            (silent(&shorter), Problem::CutOff),
            (silent(b""), Problem::CutOff),
            (Page { breaks_after: Some(50_000), ..Page::of(bytes()) }, Problem::Connection(12030)),
            (Page { status: 404, ..Page::of("") }, Problem::Status(404)),
            (Page::to("https://example.org/setup.exe"), Problem::Elsewhere("https://example.org/setup.exe".into())),
        ] {
            let pages = Pages::with([(FILE, page)]);
            assert_eq!(fetch(&pages, &installer, &temp.0), Err(problem.clone()));
            assert!(files(&temp.0).is_empty(), "{problem:?}");
        }
    }

    #[test]
    fn without_a_checksum_nothing_is_downloaded() {
        let temp = Temp::new("no sum");
        let pages = Pages::with([(FILE, Page::of(bytes()))]);
        let installer = Installer { sum: Sum::Missing, ..published(&bytes()) };
        assert_eq!(fetch(&pages, &installer, &temp.0), Err(Problem::NoSum));
        assert!(pages.asked.lock().unwrap().is_empty() && files(&temp.0).is_empty());
    }

    #[test]
    fn a_download_can_be_canceled() {
        let temp = Temp::new("cancel");
        let pages = Pages::with([(FILE, Page::of(bytes()))]);
        let canceled = AtomicBool::new(false);
        let done = download(&pages, &published(&bytes()), &temp.0, 1, &canceled, |here| {
            canceled.store(here > 20_000, Ordering::Relaxed);
            assert!(here < 30_000, "it goes on");
        });
        assert_eq!(done, Err(Problem::Canceled));
        assert!(files(&temp.0).is_empty());
    }

    #[test]
    fn an_installer_that_is_here_already_isnt_downloaded_again() {
        let temp = Temp::new("again");
        let pages = Pages::with([(FILE, Page::of(bytes()))]);
        let installer = published(&bytes());
        std::fs::write(temp.0.join(NAME), "an old or broken one").unwrap();
        let first = fetch(&pages, &installer, &temp.0).unwrap();
        assert_eq!(std::fs::read(&first.file).unwrap(), bytes(), "it takes the place of the broken one");
        pages.pages.lock().unwrap().clear();
        assert_eq!(fetch(&pages, &installer, &temp.0), Ok(first));
    }
}
