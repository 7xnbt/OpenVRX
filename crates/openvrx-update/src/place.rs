//! Whether a new program can be put in the place of the old one, and files
//! that another program has open for a moment.

use std::fs::File;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::client::Problem;

/// Comes after the name of a program that was replaced, with a number after
/// it: `openvrx.exe.replaced-0`.  Windows lets nobody delete a program while
/// it runs, but rename it.
pub const PARKED: &str = ".replaced-";

/// How long to try again with a file that another program has open.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// Space that is left beside the new files.
const RESERVE: u64 = 32 << 20;

/// Do something with a file, again and again for up to `longest` while
/// another program has it open.  Virus scanners do that with new files.
pub fn patiently<T>(longest: Duration, mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let since = Instant::now();
    loop {
        match action() {
            Err(error) if is_in_use(&error) && since.elapsed() < longest => std::thread::sleep(Duration::from_millis(100)),
            done => return done,
        }
    }
}

/// Whether an error can come from another program that has the file open.
fn is_in_use(error: &io::Error) -> bool {
    // Access denied, which is also what a file says that is about to be
    // deleted; a sharing violation; a locked part; a file that is mapped.
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33 | 1224))
}

/// Open a file to read it.  On Windows nobody can change, rename or delete it
/// until this is closed.
pub fn hold(file: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, windows::Win32::Storage::FileSystem::FILE_SHARE_READ.0);
    options.open(file)
}

/// Look whether `program` can be renamed and another file can be made in its
/// place.  Changes nothing.
pub(crate) fn can_be_replaced(program: &Path) -> Result<(), Problem> {
    let folder = program.parent().unwrap_or(program);
    let problem = |error: io::Error| match error.kind() {
        io::ErrorKind::PermissionDenied => Problem::NoRights(folder.display().to_string()),
        _ => Problem::NoPlace { folder: folder.display().to_string(), why: reason(&error) },
    };
    // Renaming is what it takes to delete a file.
    open_to_delete(program).map_err(problem)?;
    let mut name = program.file_name().unwrap_or_default().to_owned();
    name.push(format!(".test-{}", std::process::id()));
    let test = program.with_file_name(name);
    File::create(&test).map_err(problem)?;
    patiently(Duration::from_secs(2), || std::fs::remove_file(&test)).map_err(problem)
}

/// Look whether anybody keeps this file from being renamed.
#[cfg(windows)]
pub fn open_to_delete(program: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE};
    let anyone = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    File::options().access_mode(DELETE.0).share_mode(anyone.0).open(program).map(drop)
}

/// Look whether anybody keeps this file from being renamed.
#[cfg(not(windows))]
pub fn open_to_delete(program: &Path) -> io::Result<()> {
    std::fs::metadata(program).map(drop)
}

/// Look whether there is room for two files of `size` in `folder`: the
/// download and the new program may be on the same drive.
pub(crate) fn has_room(folder: &Path, size: u64) -> Result<(), Problem> {
    enough(folder, size, free_space(folder))
}

fn enough(folder: &Path, size: u64, free: Option<u64>) -> Result<(), Problem> {
    let needed = size * 2 + RESERVE;
    match free {
        Some(free) if free < needed => {
            Err(Problem::NoSpace { folder: folder.display().to_string(), needed: needed.div_ceil(1 << 20), free: free >> 20 })
        }
        // When it isn't known, writing the file tells.
        _ => Ok(()),
    }
}

#[cfg(windows)]
fn free_space(folder: &Path) -> Option<u64> {
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut free = 0;
    // SAFETY: a text that outlives the call, and a number for the answer.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(not(windows))]
fn free_space(_: &Path) -> Option<u64> {
    None
}

/// What the system says about an error, without a period at its end, as it
/// stands in the middle of a text.
pub fn reason(error: &io::Error) -> String {
    let text = error.to_string();
    let text = text.split(" (os error").next().unwrap_or_default();
    // Windows leaves a gap for the name of a program that it can't start.
    text.trim_end().trim_end_matches('.').replace("%1", "OpenVRX")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::Temp;

    #[test]
    fn a_program_in_a_folder_of_the_user_can_be_replaced() {
        let temp = Temp::new("place");
        let program = temp.0.join("openvrx.exe");
        std::fs::write(&program, "a program").unwrap();
        assert_eq!(can_be_replaced(&program), Ok(()));
        assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 1, "nothing is left behind");
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "a program");

        assert!(matches!(can_be_replaced(&temp.0.join("missing.exe")), Err(Problem::NoPlace { .. })));
    }

    /// A folder that only administrators may change says so.
    #[cfg(windows)]
    #[test]
    fn a_folder_without_rights_is_recognized() {
        let windows = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap();
        // Nobody may replace this, not even an administrator.
        let program = windows.join("System32").join("notepad.exe");
        let Err(problem) = can_be_replaced(&program) else { panic!("Windows' own programs can't be replaced") };
        assert!(matches!(&problem, Problem::NoRights(folder) if folder.ends_with("System32")), "{problem:?}");
        assert!(problem.to_string().contains("without administrator rights"));
    }

    #[test]
    fn the_space_for_an_update_is_looked_at_before() {
        let folder = Path::new("somewhere");
        let size = 60 << 20;
        assert_eq!(enough(folder, size, Some(152 << 20)), Ok(()));
        assert_eq!(enough(folder, size, None), Ok(()));
        let too_little = Problem::NoSpace { folder: "somewhere".into(), needed: 152, free: 151 };
        assert_eq!(enough(folder, size, Some((152 << 20) - 1)), Err(too_little));
        assert_eq!(has_room(&std::env::temp_dir(), 1), Ok(()));
        assert!(!cfg!(windows) || has_room(&std::env::temp_dir(), 1 << 62).is_err());
    }

    #[test]
    fn a_file_in_use_is_tried_again() {
        let mut tries = 0;
        let mut busy = |times: i32, code: i32| {
            tries = 0;
            patiently(Duration::from_secs(5), || {
                tries += 1;
                if tries > times { Ok(tries) } else { Err(io::Error::from_raw_os_error(code)) }
            })
        };
        if cfg!(windows) {
            assert_eq!(busy(2, 32).unwrap(), 3);
        }
        assert!(busy(1, 2).is_err(), "a file that isn't there won't come");
        let never = patiently(Duration::from_millis(250), || Err::<(), _>(io::Error::from_raw_os_error(32)));
        assert!(never.is_err());
    }

    #[test]
    fn an_errors_text_fits_into_a_sentence() {
        // The second one says on Windows that a file is no program.
        for error in [2, 193] {
            let text = reason(&io::Error::from_raw_os_error(error));
            assert!(!text.is_empty() && !text.contains("os error") && !text.contains("%1") && !text.ends_with('.'), "{text}");
        }
    }
}
