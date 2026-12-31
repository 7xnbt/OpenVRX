//! What GitHub says about the newest release.

use std::time::Duration;

use serde::Deserialize;

use crate::address::Address;
use crate::client::{text, Client, Problem};
use crate::sha256;
use crate::version::Version;

/// GitHub's answers have about 10 KB, more with long notes.
const LONGEST_ANSWER: usize = 1 << 20;
const LONGEST_SUMS: usize = 64 << 10;
/// How long either may take.
const TIME: Duration = Duration::from_secs(60);
/// An installer isn't larger than this.  It has 60 MB so far.
const LARGEST_INSTALLER: u64 = 1 << 30;
/// Name of the file with the sums of a release's files.
const SUMS: &str = "SHA256SUMS.txt";

/// A published version that has an installer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub installer: Installer,
}

/// The installer of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    /// Its file name, always `openvrx-<version>-setup.exe`.
    pub name: String,
    pub address: Address,
    pub size: u64,
    pub sum: Sum,
}

/// Where its SHA-256 is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sum {
    /// GitHub worked it out.
    Known([u8; 32]),
    /// In a list among the release's files.
    Listed(Address),
    /// The release has none.
    Missing,
}

/// What of GitHub's answer matters here.
#[derive(Deserialize)]
struct Described {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<File>,
}

#[derive(Deserialize)]
struct File {
    name: String,
    size: u64,
    browser_download_url: String,
    /// `sha256:` and the digits.  Files from before 2025 have none.
    #[serde(default)]
    digest: Option<String>,
    /// `uploaded` once it is all there.
    #[serde(default)]
    state: Option<String>,
}

impl Release {
    /// Ask for the newest release.
    pub fn newest(client: &dyn Client, address: &Address) -> Result<Release, Problem> {
        let answer = text(client, address, "application/vnd.github+json", LONGEST_ANSWER, TIME)?;
        Self::read(&answer, address)
    }

    /// Read what `asked` answered.
    fn read(answer: &str, asked: &Address) -> Result<Release, Problem> {
        let described: Described = serde_json::from_str(answer).map_err(|error| Problem::Unreadable(error.to_string()))?;
        if described.draft || described.prerelease {
            return Err(Problem::Unreadable("it is about a version that isn't finished".into()));
        }
        let version = Version::parse(&described.tag_name).ok_or_else(|| Problem::Unreadable("its version isn't one".into()))?;
        let name = format!("openvrx-{version}-setup.exe");
        let file = |name: &str| {
            let there = |file: &&File| file.name.eq_ignore_ascii_case(name) && file.state.as_deref().is_none_or(|state| state == "uploaded");
            described.assets.iter().find(there)
        };
        let installer = file(&name).ok_or(Problem::NoInstaller(version))?;
        if installer.size == 0 || installer.size > LARGEST_INSTALLER {
            return Err(Problem::Unreadable("the installer's size can't be right".into()));
        }
        let hosts = asked.hosts();
        let digest = installer.digest.as_deref().and_then(|digest| sha256::parse(digest.strip_prefix("sha256:")?));
        let sum = match (digest, file(SUMS)) {
            (Some(sum), _) => Sum::Known(sum),
            (None, Some(list)) => Sum::Listed(Address::parse(&list.browser_download_url, hosts)?),
            (None, None) => Sum::Missing,
        };
        let address = Address::parse(&installer.browser_download_url, hosts)?;
        Ok(Release { version, installer: Installer { name, address, size: installer.size, sum } })
    }
}

impl Installer {
    /// Its SHA-256, asked for if it isn't known yet.
    pub(crate) fn sum(&self, client: &dyn Client) -> Result<[u8; 32], Problem> {
        match &self.sum {
            Sum::Known(sum) => Ok(*sum),
            Sum::Listed(address) => find_sum(&text(client, address, "*/*", LONGEST_SUMS, TIME)?, &self.name).ok_or(Problem::NoSum),
            Sum::Missing => Err(Problem::NoSum),
        }
    }
}

/// The sum of the file `name` in a list, one file a line: `<sum>  <name>`, or
/// `<sum> *<name>`.  `None` when it isn't in it, or twice with other sums.
fn find_sum(list: &str, name: &str) -> Option<[u8; 32]> {
    let mut found = None;
    for line in list.trim_start_matches('\u{feff}').lines() {
        let Some((sum, file)) = line.trim().split_once(char::is_whitespace) else { continue };
        let file = file.trim_start();
        let file = file.strip_prefix('*').unwrap_or(file);
        if file.eq_ignore_ascii_case(name) {
            let sum = sha256::parse(sum)?;
            if found.is_some_and(|before| before != sum) {
                return None;
            }
            found = Some(sum);
        }
    }
    found
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::address::Hosts;
    use crate::client::fake::{Page, Pages};

    pub const NEWEST: &str = "https://api.github.com/repos/7xnbt/OpenVRX/releases/latest";
    const DIGEST: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const FILES: &str = "https://github.com/7xnbt/OpenVRX/releases/download/v0.1.4";

    /// An answer like GitHub's, with the parts OpenVRX doesn't look at.
    fn answer(tag: &str, digest: Option<&str>, with_sums: bool) -> serde_json::Value {
        let version = tag.trim_start_matches('v');
        let mut assets = vec![serde_json::json!({
            "url": "https://api.github.com/repos/7xnbt/OpenVRX/releases/assets/1", "id": 1, "name": format!("openvrx-{version}-setup.exe"),
            "label": "", "content_type": "application/x-msdownload", "state": "uploaded", "size": 56901632, "digest": digest,
            "download_count": 12, "browser_download_url": format!("{FILES}/openvrx-{version}-setup.exe"),
        })];
        if with_sums {
            assets.push(serde_json::json!({
                "name": "SHA256SUMS.txt", "state": "uploaded", "size": 93, "browser_download_url": format!("{FILES}/SHA256SUMS.txt"),
            }));
        }
        serde_json::json!({
            "url": "https://api.github.com/repos/7xnbt/OpenVRX/releases/2", "html_url": "https://github.com/7xnbt/OpenVRX/releases/tag/v0.1.4",
            "author": { "login": "somebody", "id": 3 }, "tag_name": tag, "target_commitish": "main", "name": "OpenVRX", "draft": false,
            "prerelease": false, "created_at": "2026-12-30T10:00:00Z", "assets": assets, "body": "What is new \u{1F600}",
        })
    }

    fn read(answer: &serde_json::Value) -> Result<Release, Problem> {
        Release::read(&answer.to_string(), &Address::parse(NEWEST, Hosts::GitHub).unwrap())
    }

    #[test]
    fn githubs_answer_is_read() {
        let release = read(&answer("v0.1.4", Some(&format!("sha256:{DIGEST}")), true)).unwrap();
        assert_eq!(release.version, Version::parse("0.1.4").unwrap());
        let installer = release.installer;
        assert_eq!((installer.name.as_str(), installer.size), ("openvrx-0.1.4-setup.exe", 56_901_632));
        assert_eq!(installer.address.to_string(), format!("{FILES}/openvrx-0.1.4-setup.exe"));
        assert_eq!(installer.sum, Sum::Known(sha256::parse(DIGEST).unwrap()));
    }

    #[test]
    fn without_a_digest_the_list_of_sums_is_used() {
        let list = format!("{FILES}/SHA256SUMS.txt");
        for digest in [None, Some("sha512:1234"), Some("sha256:12"), Some(DIGEST)] {
            let installer = read(&answer("v0.1.4", digest, true)).unwrap().installer;
            assert!(matches!(&installer.sum, Sum::Listed(address) if address.to_string() == list), "{digest:?}");
            let pages = Pages::default();
            pages.pages.lock().unwrap().insert(list.clone(), Page::of(format!("{DIGEST}  openvrx-0.1.4-setup.exe\n")));
            assert_eq!(installer.sum(&pages), Ok(sha256::parse(DIGEST).unwrap()));
            pages.pages.lock().unwrap().insert(list.clone(), Page::of(format!("{DIGEST}  openvrx-0.1.3-setup.exe\n")));
            assert_eq!(installer.sum(&pages), Err(Problem::NoSum));
        }
        let installer = read(&answer("v0.1.4", None, false)).unwrap().installer;
        assert_eq!(installer.sum(&Pages::default()), Err(Problem::NoSum));
    }

    #[test]
    fn a_list_of_sums_is_read_as_the_usual_tools_write_it() {
        let [one, other] = [DIGEST.to_owned(), "0".repeat(64)];
        let sum = sha256::parse(DIGEST);
        for list in [
            format!("{one}  a.exe"),
            format!("{one} *a.exe\r\n{other}  b.exe\r\n"),
            format!("\u{feff}{other}  b.exe\n\n# a note\n{}\tA.EXE\n", one.to_uppercase()),
            format!("{one}  a.exe\n{one}  a.exe\n"),
        ] {
            assert_eq!(find_sum(&list, "a.exe"), sum, "{list:?}");
        }
        for list in [String::new(), format!("{other}  b.exe"), format!("{one}  a.exe\n{other}  a.exe"), "1234  a.exe".into(), format!("{one}a.exe")] {
            assert_eq!(find_sum(&list, "a.exe"), None, "{list:?}");
        }
    }

    #[test]
    fn unfinished_versions_and_odd_tags_are_never_offered() {
        for key in ["draft", "prerelease"] {
            let mut unfinished = answer("v0.1.4", None, true);
            unfinished[key] = true.into();
            assert!(matches!(read(&unfinished), Err(Problem::Unreadable(_))), "{key}");
        }
        for tag in ["v0.2.0-beta", "nightly", "", "v0.1"] {
            assert!(matches!(read(&answer(tag, None, true)), Err(Problem::Unreadable(_))), "{tag:?}");
        }
    }

    #[test]
    fn a_release_whose_installer_isnt_there_yet_says_so() {
        let version = Version::parse("0.1.4").unwrap();
        let mut early = answer("v0.1.4", None, true);
        early["assets"][0]["state"] = "starter".into();
        assert_eq!(read(&early), Err(Problem::NoInstaller(version)));
        early["assets"] = serde_json::json!([]);
        assert_eq!(read(&early), Err(Problem::NoInstaller(version)));
        // The installer of another version isn't this one's.
        let mut other = answer("v0.1.3", None, true);
        other["tag_name"] = "v0.1.4".into();
        assert_eq!(read(&other), Err(Problem::NoInstaller(version)));
    }

    #[test]
    fn broken_answers_are_errors() {
        let whole = answer("v0.1.4", None, true).to_string();
        let asked = Address::parse(NEWEST, Hosts::GitHub).unwrap();
        for text in ["", "null", "[]", "{}", "<html>", &whole[..whole.len() / 2], "{\"tag_name\":4}"] {
            assert!(matches!(Release::read(text, &asked), Err(Problem::Unreadable(_))), "{text:?}");
        }
        for size in [0, LARGEST_INSTALLER + 1] {
            let mut odd = answer("v0.1.4", None, true);
            odd["assets"][0]["size"] = size.into();
            assert!(matches!(read(&odd), Err(Problem::Unreadable(_))), "{size}");
        }
        for file in [0, 1] {
            let mut elsewhere = answer("v0.1.4", None, true);
            elsewhere["assets"][file]["browser_download_url"] = "https://example.org/openvrx-0.1.4-setup.exe".into();
            assert!(matches!(read(&elsewhere), Err(Problem::Elsewhere(_))), "{file}");
        }
    }

    #[test]
    fn a_huge_answer_isnt_read() {
        let mut huge = answer("v0.1.4", None, true);
        huge["body"] = "x".repeat(LONGEST_ANSWER).into();
        let asked = Address::parse(NEWEST, Hosts::GitHub).unwrap();
        let ask = |text: String| Release::newest(&Pages::with([(NEWEST, Page { says_length: false, ..Page::of(text) })]), &asked);
        assert!(matches!(ask(huge.to_string()), Err(Problem::Unreadable(_))));
        assert!(ask(answer("v0.1.4", None, true).to_string()).is_ok());
    }
}
