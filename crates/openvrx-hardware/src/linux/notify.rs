//! The kernel's and udev's reports of plug-ins.
//!
//! Both come through the same kind of socket. The kernel says that there is a
//! device; udev says it again once it has done its part, and only then may the
//! user use the device. Where no udev runs, the kernel's reports are enough.
//!
//! What a report says is only taken as a reason to look, so it doesn't matter
//! who sent it.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::thread::{self, JoinHandle};

use crate::watcher::Nudge;

/// Reports plug-ins for as long as it exists.
#[derive(Debug)]
pub(super) struct Notifications {
    /// Closing it ends the thread.
    stop: Option<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

impl Notifications {
    pub fn start(nudge: Nudge) -> io::Result<Self> {
        Self::listen(open()?, nudge)
    }

    /// Pass on what comes from `reports`.
    fn listen(reports: OwnedFd, nudge: Nudge) -> io::Result<Self> {
        let mut ends = [0; 2];
        // SAFETY: there is room for the two numbers.
        check(unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) })?;
        // SAFETY: both are new, and nobody else has them.
        let (stopped, stop) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
        let work = move || {
            if let Err(error) = pass_on(&reports, &stopped, &nudge) {
                tracing::warn!(%error, "the kernel's reports of plug-ins have ended; new devices are noticed later");
            }
        };
        let thread = thread::Builder::new().name("plug-ins".into()).spawn(work)?;
        Ok(Self { stop: Some(stop), thread: Some(thread) })
    }
}

impl Drop for Notifications {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            // A panic has been reported by the thread.
            let _ = thread.join();
        }
    }
}

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

fn open() -> io::Result<OwnedFd> {
    const KERNEL: u32 = 1;
    const UDEV: u32 = 2;
    let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
    // SAFETY: a plain call; the result is checked, and nobody else has it.
    let socket = unsafe { OwnedFd::from_raw_fd(check(libc::socket(libc::AF_NETLINK, kind, libc::NETLINK_KOBJECT_UEVENT))?) };
    // SAFETY: all zeros is an empty address.
    let mut address: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    address.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    address.nl_groups = KERNEL | UDEV;
    let size = size_of::<libc::sockaddr_nl>() as libc::socklen_t;
    // SAFETY: the address is of the size that is given.
    check(unsafe { libc::bind(socket.as_raw_fd(), (&raw const address).cast(), size) })?;
    Ok(socket)
}

/// Ends without an error when `stopped` is closed at its other end.
fn pass_on(reports: &OwnedFd, stopped: &OwnedFd, nudge: &Nudge) -> io::Result<()> {
    let wait = |fd: RawFd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    // The kernel's are at most 2 kB and udev's 8 kB. Of a longer one the
    // beginning is enough.
    let mut buffer = [0u8; 16 * 1024];
    loop {
        let mut both = [wait(stopped.as_raw_fd()), wait(reports.as_raw_fd())];
        // SAFETY: the list has two entries.
        match check(unsafe { libc::poll(both.as_mut_ptr(), 2, -1) }) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
            Ok(_) => {}
        }
        if both[0].revents != 0 {
            return Ok(());
        }
        // SAFETY: the buffer is as long as is said.
        let length = unsafe { libc::recv(reports.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len(), 0) };
        match usize::try_from(length) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(length) => {
                if let Some(displays) = about(&buffer[..length]) {
                    nudge.changed(displays);
                }
            }
            Err(_) => {
                let error = io::Error::last_os_error();
                match error.raw_os_error() {
                    Some(libc::EINTR | libc::EAGAIN) => {}
                    // There were more than fit, and some are lost. It can have been anything.
                    Some(libc::ENOBUFS) => nudge.changed(true),
                    _ => return Err(error),
                }
            }
        }
    }
}

/// Whether a report is about displays (`true`) or about devices that this
/// crate looks at (`false`). `None` for everything else that a PC reports.
fn about(report: &[u8]) -> Option<bool> {
    let subsystem = properties(report).split(|&byte| byte == 0).find_map(|property| property.strip_prefix(b"SUBSYSTEM="))?;
    match subsystem {
        b"drm" => Some(true),
        b"usb" | b"hid" | b"hidraw" => Some(false),
        _ => None,
    }
}

/// The part of a report with its `NAME=value` in it. The kernel's begin with a
/// line of text, udev's with a head that says where they start.
fn properties(report: &[u8]) -> &[u8] {
    const UDEV: &[u8] = b"libudev\0";
    /// After the name, a sign and the length of the head.
    const START: std::ops::Range<usize> = 16..20;
    if !report.starts_with(UDEV) {
        return report;
    }
    let start = report.get(START).and_then(|bytes| Some(u32::from_ne_bytes(bytes.try_into().ok()?)));
    start.and_then(|start| report.get(usize::try_from(start).ok()?..)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    use super::*;
    use crate::watcher::Message;

    const PLUGGED_IN: &[u8] = b"add@/devices/pci0000:00/0000:00:14.0/usb1/1-6\0ACTION=add\0DEVPATH=/devices/pci0000:00\0SUBSYSTEM=usb\0SEQNUM=5\0";
    const VIDEO_CABLE: &[u8] = b"change@/devices/pci0000:00/drm/card1\0ACTION=change\0SUBSYSTEM=drm\0HOTPLUG=1\0";

    fn from_udev(properties: &[u8]) -> Vec<u8> {
        let head = [&b"libudev\0"[..], &[0xfe, 0xed, 0xca, 0xfe], &40u32.to_ne_bytes(), &40u32.to_ne_bytes()].concat();
        let mut report = [head, (properties.len() as u32).to_ne_bytes().to_vec()].concat();
        report.resize(40, 0xff);
        report.extend(properties);
        report
    }

    #[test]
    fn reports_say_what_they_are_about() {
        assert_eq!(about(PLUGGED_IN), Some(false));
        assert_eq!(about(VIDEO_CABLE), Some(true));
        assert_eq!(about(&from_udev(b"ACTION=add\0SUBSYSTEM=hidraw\0DEVNAME=/dev/hidraw3\0")), Some(false));
        assert_eq!(about(&from_udev(b"SUBSYSTEM=drm\0")), Some(true));
        assert_eq!(about(b"add@/devices/x\0ACTION=add\0SUBSYSTEM=block\0"), None);
        for odd in [&b""[..], b"\0\0", b"libudev\0", &from_udev(b"")[..18], b"SUBSYSTEM"] {
            assert_eq!(about(odd), None);
        }
        let mut lies = from_udev(b"SUBSYSTEM=usb\0");
        lies[16..20].copy_from_slice(&u32::MAX.to_ne_bytes());
        assert_eq!(about(&lies), None);
    }

    #[test]
    fn reports_reach_the_watcher_until_it_is_gone() {
        let (mut kernel, ours) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let (nudge, inbox) = Nudge::for_tests();
        let notifications = Notifications::listen(ours.into(), nudge).unwrap();
        for (report, display) in [(PLUGGED_IN, false), (VIDEO_CABLE, true)] {
            kernel.write_all(report).unwrap();
            let told = inbox.recv_timeout(Duration::from_secs(20)).unwrap();
            assert!(matches!(told, Message::Changed { displays } if displays == display), "{told:?}");
        }
        drop(notifications);
        assert_eq!(inbox.recv_timeout(Duration::from_secs(20)).unwrap_err(), RecvTimeoutError::Disconnected, "the thread has ended");
    }

    #[test]
    fn the_kernels_socket_can_be_opened() {
        let (nudge, _inbox) = Nudge::for_tests();
        drop(Notifications::start(nudge).unwrap());
    }
}
