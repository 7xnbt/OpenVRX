//! Closing SteamVR, with stand-ins: this test program copied into a made-up
//! SteamVR folder as `vrmonitor.exe` (a small window that closes when asked)
//! and `vrserver.exe` (no window, ends only by force).  Real SteamVR is never
//! started or closed: only the made-up folder's processes are touched.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use openvrx_compat::steamvr;

/// Says which stand-in a copy of this program plays.
const STAND_IN: &str = "OPENVRX_COMPAT_STAND_IN";
/// No stand-in lives longer than this.
const LONGEST: Duration = Duration::from_secs(8);

fn start(program: &Path, part: &str) -> Child {
    Command::new(program)
        .args(["--exact", "stand_in", "--ignored", "--nocapture", "--test-threads", "1"])
        .env(STAND_IN, part)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn closing_asks_the_window_first_and_ends_the_rest_by_force() {
    let folder = std::env::temp_dir().join(format!("openvrx-compat-close-{}", std::process::id()));
    // What an earlier run left behind.
    let _ = std::fs::remove_dir_all(&folder);
    let install = folder.join("SteamVR");
    let bin = install.join(r"bin\win64");
    std::fs::create_dir_all(&bin).unwrap();
    let me = std::env::current_exe().unwrap();
    let (monitor, server): (PathBuf, PathBuf) = (bin.join("vrmonitor.exe"), bin.join("vrserver.exe"));
    std::fs::copy(&me, &monitor).unwrap();
    std::fs::copy(&me, &server).unwrap();

    let mut children = [start(&monitor, "window"), start(&server, "quiet")];
    let deadline = Instant::now() + Duration::from_secs(5);
    let in_install = |program: &Path| steamvr::install_of(program).is_some_and(|f| openvrx_compat::same_folder(&f, &install));
    let ours = || steamvr::processes().unwrap().into_iter().filter(|p| in_install(&p.program)).collect::<Vec<_>>();
    // The window has to be there before it can be asked to close.
    while ours().len() < 2 || !has_window(children[0].id()) {
        assert!(Instant::now() < deadline, "the stand-ins don't start");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(steamvr::runs(&ours()));

    let closed = steamvr::close_in(&install, Duration::from_secs(2)).unwrap();
    let names = |list: &[steamvr::SteamVrProcess]| list.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&closed.ended), ["vrmonitor.exe"], "{closed:?}");
    assert_eq!(names(&closed.forced), ["vrserver.exe"], "{closed:?}");
    assert!(closed.failed.is_empty());
    for child in &mut children {
        assert!(child.wait().is_ok());
    }
    assert_eq!(children[0].wait().unwrap().code(), Some(0), "the window closed by itself");
    assert!(ours().is_empty());
    std::fs::remove_dir_all(&folder).unwrap();
}

fn has_window(pid: u32) -> bool {
    openvrx_compat::process::Process::open(pid, false).is_some_and(|_| windows::visible_of(pid))
}

/// Not a test of its own: what the stand-ins do.
#[test]
#[ignore = "started by other tests"]
fn stand_in() {
    match std::env::var(STAND_IN).as_deref() {
        Ok("window") => windows::small_window_until_closed(LONGEST),
        Ok("quiet") => std::thread::sleep(LONGEST),
        _ => {}
    }
}

mod windows {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, EnumWindows, GetWindowThreadProcessId, IsWindow, IsWindowVisible, PeekMessageW,
        ShowWindow, TranslateMessage, MSG, PM_REMOVE, SW_SHOWNOACTIVATE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    /// A 32-pixel window in a corner that doesn't take the focus, until it is
    /// asked to close or `longest` has passed.
    pub fn small_window_until_closed(longest: Duration) {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: a window of a class that Windows has; the texts end with a zero.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                0,
                0,
                32,
                32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!window.is_null());
        // SAFETY: the window was just made.
        unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        let end = Instant::now() + longest;
        // SAFETY: the message loop of this thread's window; WM_CLOSE destroys it.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while IsWindow(window) != 0 {
                if Instant::now() > end {
                    DestroyWindow(window);
                    std::process::exit(2);
                }
                while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// Whether the process has a visible window.
    pub fn visible_of(pid: u32) -> bool {
        unsafe extern "system" fn each(window: HWND, data: LPARAM) -> BOOL {
            // SAFETY: `data` is the search below, while EnumWindows runs.
            let search = unsafe { &mut *(data as *mut (u32, bool)) };
            let mut owner = 0;
            // SAFETY: a window that Windows passed.
            if unsafe { GetWindowThreadProcessId(window, &mut owner) } != 0 && owner == search.0 && unsafe { IsWindowVisible(window) } != 0 {
                search.1 = true;
            }
            1
        }
        let mut search = (pid, false);
        // SAFETY: the callback only uses the search, which outlives the call.
        unsafe { EnumWindows(Some(each), &mut search as *mut (u32, bool) as LPARAM) };
        search.1
    }
}
