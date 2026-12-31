//! Who has a file open, on Linux.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Whether a program has the file open: one that has been running for days
/// may not have written anything for as long.
///
/// Linux opens a file whoever else has it, so this looks through what the
/// programs have open.  Those of other users don't show that; they don't use
/// this user's logs either.  A file that can't be looked at counts as used.
pub fn in_use(path: &Path) -> bool {
    let Ok(wanted) = fs::metadata(path) else { return true };
    let Ok(processes) = fs::read_dir("/proc") else { return true };
    let is_number = |name: &std::ffi::OsStr| name.as_encoded_bytes().iter().all(u8::is_ascii_digit);
    processes.flatten().filter(|process| is_number(&process.file_name())).any(|process| {
        let Ok(files) = fs::read_dir(process.path().join("fd")) else { return false };
        files.flatten().any(|file| {
            // The name comes first: asking about a file on a drive that
            // doesn't answer could take forever.
            fs::read_link(file.path()).is_ok_and(|target| target.file_name() == path.file_name())
                && fs::metadata(file.path()).is_ok_and(|open| (open.dev(), open.ino()) == (wanted.dev(), wanted.ino()))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_is_in_use_as_long_as_somebody_has_it_open() {
        let file = std::env::temp_dir().join(format!("openvrx-in-use-{}.log", std::process::id()));
        fs::write(&file, "a line").unwrap();
        assert!(!in_use(&file));
        let mut other = std::process::Command::new("sleep").arg("60").stdout(fs::File::open(&file).unwrap()).spawn().unwrap();
        assert!(in_use(&file), "another program has it");
        other.kill().unwrap();
        other.wait().unwrap();
        assert!(!in_use(&file));
        fs::remove_file(&file).unwrap();
        assert!(in_use(&file), "nothing is known about a file that isn't there");
    }
}
