//! Which addresses may be asked: GitHub's over HTTPS, and nothing else.
//!
//! Every address is checked, also each one that an answer leads on to.

use std::fmt;

use crate::client::Problem;
use crate::REPOSITORY;

/// Names another address than GitHub's to ask for the newest release, for
/// trying out updates.  Only one of this PC is used, see the crate's
/// description.
pub const ADDRESS_VARIABLE: &str = "OPENVRX_UPDATE_ADDRESS";

/// Longer addresses are refused.  GitHub's for a download have about 1000
/// characters.
const LONGEST: usize = 8000;

/// Who may be asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hosts {
    /// `api.github.com`, `github.com` and `*.githubusercontent.com`, where
    /// the files are, over HTTPS.
    GitHub,
    /// Only this PC, with [`ADDRESS_VARIABLE`].
    ThisPc,
}

impl Hosts {
    fn allow(self, secure: bool, host: &str, port: u16) -> bool {
        match self {
            Hosts::GitHub => {
                let files = host.strip_suffix(".githubusercontent.com").is_some_and(|name| !name.is_empty());
                secure && port == 443 && (matches!(host, "api.github.com" | "github.com") || files)
            }
            Hosts::ThisPc => matches!(host, "127.0.0.1" | "localhost"),
        }
    }
}

/// An address that may be asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// HTTPS.
    pub secure: bool,
    /// In small letters.
    pub host: String,
    pub port: u16,
    /// With what follows a `?`.
    pub path: String,
    hosts: Hosts,
}

impl Address {
    /// Read an address.  It is an error if it is none of `hosts`.
    pub fn parse(text: &str, hosts: Hosts) -> Result<Address, Problem> {
        let elsewhere = || Problem::Elsewhere(shown(text));
        let (scheme, rest) = text.split_once("://").ok_or_else(elsewhere)?;
        let secure = match scheme.to_ascii_lowercase().as_str() {
            "https" => true,
            "http" => false,
            _ => return Err(elsewhere()),
        };
        let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => (host, port.parse().map_err(|_| elsewhere())?),
            Some(_) => return Err(elsewhere()),
            None => (authority, if secure { 443 } else { 80 }),
        };
        let host = host.to_ascii_lowercase();
        // Leaves out a user's name before an @, too.
        let is_name = !host.is_empty() && host.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'));
        let path = path.split('#').next().unwrap_or_default();
        if !is_name || !hosts.allow(secure, &host, port) || text.len() > LONGEST || !path.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(elsewhere());
        }
        let path = if path.starts_with('/') { path.to_owned() } else { format!("/{path}") };
        Ok(Address { secure, host, port, path, hosts })
    }

    /// The address that an answer from this one leads on to.
    pub(crate) fn follow(&self, location: &str) -> Result<Address, Problem> {
        if location.starts_with('/') && !location.starts_with("//") {
            let scheme = if self.secure { "https" } else { "http" };
            return Address::parse(&format!("{scheme}://{}:{}{location}", self.host, self.port), self.hosts);
        }
        Address::parse(location, self.hosts)
    }

    pub(crate) fn hosts(&self) -> Hosts {
        self.hosts
    }

    /// Where the newest release is described: at GitHub, or where `variable`
    /// says, the value of [`ADDRESS_VARIABLE`].
    pub(crate) fn of_newest(variable: Option<&str>) -> Result<Address, Problem> {
        if let Some(text) = variable.filter(|text| !text.is_empty()) {
            return Address::parse(text, Hosts::ThisPc);
        }
        let project = REPOSITORY.strip_prefix("https://github.com/").ok_or_else(|| Problem::Elsewhere(shown(REPOSITORY)))?;
        Address::parse(&format!("https://api.github.com/repos/{project}/releases/latest"), Hosts::GitHub)
    }
}

impl fmt::Display for Address {
    /// Without what follows a `?`, which can be a key to the file.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = self.path.split('?').next().unwrap_or_default();
        write!(f, "{}://{}{path}", if self.secure { "https" } else { "http" }, self.host)
    }
}

/// The beginning of an address that isn't used, for a message.
fn shown(text: &str) -> String {
    let place = text.split(['?', '#']).next().unwrap_or_default();
    let place: String = place.chars().filter(|c| !c.is_control()).collect();
    match place.char_indices().nth(80) {
        Some((end, _)) => format!("{}…", &place[..end]),
        None => place,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn github(text: &str) -> Result<Address, Problem> {
        Address::parse(text, Hosts::GitHub)
    }

    #[test]
    fn github_is_asked_where_its_newest_release_is() {
        let address = Address::of_newest(None).unwrap();
        assert_eq!(address.to_string(), "https://api.github.com/repos/7xnbt/OpenVRX/releases/latest");
        assert_eq!((address.secure, address.port), (true, 443));
        assert_eq!(Address::of_newest(Some("")).unwrap(), address, "an empty variable is none");
    }

    #[test]
    fn only_githubs_hosts_are_asked_and_only_over_https() {
        for allowed in [
            "https://github.com/7xnbt/OpenVRX/releases/download/v0.1.4/openvrx-0.1.4-setup.exe",
            "https://API.GitHub.com/repos",
            "https://release-assets.githubusercontent.com/a/b?sp=r&sig=x%2By%3D",
            "HTTPS://objects.githubusercontent.com:443/a",
            "https://github.com",
        ] {
            assert!(github(allowed).is_ok(), "{allowed}");
        }
        for refused in [
            "http://github.com/a",
            "https://github.com:8443/a",
            "https://github.com.example.org/a",
            "https://example.org/github.com",
            "https://example.org?https://github.com/",
            "https://notgithub.com/a",
            "https://gist.github.com/a",
            "https://githubusercontent.com/a",
            "https://.githubusercontent.com/a",
            "https://evilgithubusercontent.com/a",
            "https://github.com@example.org/a",
            "https://user:word@github.com/a",
            "https://github.com:443@example.org/a",
            "https://github.com\\@example.org/a",
            "https://github.com:/x y",
            "https://github.com/a b",
            "https://github.com/ä",
            "https://github.com/a\r\nHost: example.org",
            "ftp://github.com/a",
            "file:///C:/Windows/notepad.exe",
            "https://127.0.0.1/a",
            "https://localhost/a",
            "github.com/a",
            "//github.com/a",
            "https://",
            "",
        ] {
            assert!(matches!(github(refused), Err(Problem::Elsewhere(_))), "{refused:?}");
        }
        assert!(github(&format!("https://github.com/{}", "a".repeat(LONGEST))).is_err());
    }

    #[test]
    fn the_variable_only_names_this_pc() {
        for allowed in ["http://127.0.0.1:8080/latest", "http://localhost/latest", "https://localhost:8443/latest"] {
            assert_eq!(Address::of_newest(Some(allowed)).unwrap().hosts, Hosts::ThisPc, "{allowed}");
        }
        for refused in
            ["https://github.com/a", "http://192.168.0.2/latest", "http://127.0.0.1.example.org/a", "http://localhost.example.org/", "http://127.0.0.2/", "latest"]
        {
            assert!(Address::of_newest(Some(refused)).is_err(), "{refused}");
        }
    }

    #[test]
    fn every_address_that_an_answer_leads_to_is_checked() {
        let from = github("https://github.com/a/b?c").unwrap();
        let to = from.follow("https://release-assets.githubusercontent.com/x?sig=1").unwrap();
        assert_eq!((to.host.as_str(), to.path.as_str()), ("release-assets.githubusercontent.com", "/x?sig=1"));
        assert_eq!(from.follow("/other").unwrap(), github("https://github.com/other").unwrap());
        for elsewhere in ["https://example.org/x", "http://github.com/x", "//example.org/x", "other", "http://127.0.0.1/x"] {
            assert!(from.follow(elsewhere).is_err(), "{elsewhere}");
        }
        let here = Address::of_newest(Some("http://127.0.0.1:8080/latest")).unwrap();
        assert_eq!(here.follow("/file").unwrap().port, 8080);
        assert!(here.follow("https://github.com/x").is_err(), "a server for tests can't lead to GitHub");
    }

    #[test]
    fn a_message_leaves_out_what_could_be_a_key() {
        let address = github("https://objects.githubusercontent.com/file?signature=1234").unwrap();
        assert_eq!(address.to_string(), "https://objects.githubusercontent.com/file");
        assert_eq!(github("https://example.org/a?key=1"), Err(Problem::Elsewhere("https://example.org/a".into())));
        let Err(Problem::Elsewhere(text)) = github(&"é".repeat(500)) else { panic!() };
        assert_eq!(text.chars().count(), 81);
    }
}
