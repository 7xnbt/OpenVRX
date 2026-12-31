//! Versions such as 0.1.4, and which of two is newer.

use std::fmt;

/// Three numbers.  They are compared as numbers: 0.1.10 is newer than 0.1.9.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version([u32; 3]);

impl Version {
    /// The version of this program.
    pub fn own() -> Version {
        const PARTS: [&str; 3] = [env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR"), env!("CARGO_PKG_VERSION_PATCH")];
        Version(PARTS.map(|part| part.parse().unwrap_or(0)))
    }

    /// Whether this program is a build for trying out its version, such as
    /// 0.2.0-beta.1.
    pub(crate) fn own_is_unfinished() -> bool {
        env!("CARGO_PKG_VERSION").contains('-')
    }

    /// The version in a tag such as `v0.1.4` or `0.1.4`.  `None` for all that
    /// isn't exactly that, such as `v0.2.0-beta`: it is never offered.
    pub fn parse(tag: &str) -> Option<Version> {
        let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
        let mut number = || {
            let part = parts.next()?;
            let written_so = part.bytes().all(|byte| byte.is_ascii_digit()) && (part == "0" || !part.starts_with('0'));
            written_so.then(|| part.parse().ok())?
        };
        let version = Version([number()?, number()?, number()?]);
        parts.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text} is a version"))
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        let in_order = ["0.0.9", "0.1.3", "0.1.9", "0.1.10", "0.2.0", "0.10.0", "1.0.0", "4294967295.0.0"].map(version);
        assert!(in_order.is_sorted_by(|a, b| a < b), "{in_order:?}");
        assert_eq!(version("v0.1.4"), version("0.1.4"));
    }

    #[test]
    fn anything_but_three_numbers_is_no_version() {
        for tag in ["", "v", "0.1", "0.1.4.2", "0.1.", ".1.4", "v0.2.0-beta", "0.1.4 ", "vv0.1.4", "V0.1.4", "0.01.4", "+0.1.4", "0.1.4294967296", "nightly"] {
            assert_eq!(Version::parse(tag), None, "{tag:?}");
        }
    }

    #[test]
    fn a_version_is_written_as_it_is_read() {
        assert_eq!(version("v12.0.34").to_string(), "12.0.34");
        // A build for trying out says so after the three numbers.
        assert_eq!(Some(&*Version::own().to_string()), env!("CARGO_PKG_VERSION").split('-').next());
    }
}
