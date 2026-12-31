//! Asking a server for something, whoever does it: Windows, or a test.

use std::time::{Duration, Instant};

use crate::address::Address;
use crate::version::Version;

/// How often an answer may lead on to another address.
const REDIRECTS: usize = 5;

/// What went wrong with an update, as a sentence for the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error("GitHub can't be reached. Is this PC online?")]
    Unreachable,
    #[error("GitHub took too long to answer.")]
    TooSlow,
    #[error("There is no secure connection to GitHub. The clock of this PC may be wrong, or a program looks into its connections.")]
    NotSecure,
    #[error("The connection failed (error {0}).")]
    Connection(u32),
    #[error("The proxy of this network wants a password that OpenVRX doesn't have.")]
    Proxy,
    #[error("GitHub answers no more questions from this network for now.")]
    Wait,
    #[error("GitHub answered with error {0}.")]
    Status(u32),
    #[error("The way to the download leads to an address that isn't GitHub's: {0}")]
    Elsewhere(String),
    #[error("GitHub's answer can't be read: {0}.")]
    Unreadable(String),
    #[error("OpenVRX {0} is there, but its installer isn't yet.")]
    NoInstaller(Version),
    #[error("This release has no checksum. OpenVRX can't tell whether the download is right, so it isn't installed.")]
    NoSum,
    #[error("The download was cut off.")]
    CutOff,
    #[error("The download isn't the file that was published, so it isn't installed.")]
    WrongFile,
    #[error("The download can't be saved: {0}.")]
    Disk(String),
    #[error("There isn't enough space in {folder}. {needed} MB are needed, and {free} MB are free.")]
    NoSpace { folder: String, needed: u64, free: u64 },
    #[error("Windows doesn't let OpenVRX change {0} without administrator rights, so it can't replace itself there.")]
    NoRights(String),
    #[error("OpenVRX can't replace itself in {folder}: {why}.")]
    NoPlace { folder: String, why: String },
    #[error("The installer didn't start: {0}.")]
    NotStarted(String),
    /// What the installer wrote down, or something rare.
    #[error("{0}")]
    Other(String),
    #[error("The download was canceled.")]
    Canceled,
}

/// An answer, of which nothing but the beginning is there yet.
pub struct Answer {
    pub status: u32,
    /// Where it leads on to.
    pub location: Option<String>,
    /// How many bytes follow, if the server says so.
    pub length: Option<u64>,
    pub body: Box<dyn Body>,
}

/// The bytes of an answer as they come.
pub trait Body: Send {
    /// Put the next bytes into `buffer`.  0 at the end.
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Problem>;
}

/// Something that can ask a server.
///
/// It says that it is `OpenVRX` and nothing about the user, gives up after a
/// time, and doesn't follow an answer that leads to another address.
pub trait Client: Send + Sync {
    /// Ask for `address`; `accept` says for what kind of answer.
    fn get(&self, address: &Address, accept: &str) -> Result<Answer, Problem>;
}

/// This system's client.  `None` where OpenVRX doesn't update itself.
pub(crate) fn of_this_system() -> Option<Box<dyn Client>> {
    #[cfg(windows)]
    {
        Some(Box::new(crate::winhttp::WinHttp))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Ask for `address`, and go where the answers lead as long as that is
/// allowed.
pub(crate) fn open(client: &dyn Client, address: &Address, accept: &str) -> Result<Answer, Problem> {
    let mut at = address.clone();
    for _ in 0..=REDIRECTS {
        let answer = client.get(&at, accept)?;
        match answer.status {
            200 => return Ok(answer),
            301 | 302 | 303 | 307 | 308 => {
                let location = answer.location.ok_or_else(|| Problem::Unreadable("it leads nowhere".into()))?;
                at = at.follow(&location)?;
                tracing::debug!(to = %at, "the answer leads on");
            }
            403 | 429 => return Err(Problem::Wait),
            // It comes from the proxy, and GitHub wasn't asked.
            407 => return Err(Problem::Proxy),
            status => return Err(Problem::Status(status)),
        }
    }
    Err(Problem::Unreadable("it leads from one address to the next".into()))
}

/// A short answer as text: not longer than `longest`, and there within `time`.
pub(crate) fn text(client: &dyn Client, address: &Address, accept: &str, longest: usize, time: Duration) -> Result<String, Problem> {
    let since = Instant::now();
    let mut answer = open(client, address, accept)?;
    let too_long = || Problem::Unreadable(format!("it is longer than {} KB", longest / 1024));
    if answer.length.is_some_and(|length| length > longest as u64) {
        return Err(too_long());
    }
    let mut bytes = Vec::new();
    let mut buffer = [0; 16 * 1024];
    loop {
        let read = answer.body.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read]);
        if bytes.len() > longest {
            return Err(too_long());
        }
        if since.elapsed() > time {
            return Err(Problem::TooSlow);
        }
    }
    if answer.length.is_some_and(|length| length != bytes.len() as u64) {
        return Err(Problem::Unreadable("it is cut off".into()));
    }
    String::from_utf8(bytes).map_err(|_| Problem::Unreadable("it isn't text".into()))
}

/// A client whose answers are written down before, for tests.
#[cfg(test)]
pub(crate) mod fake {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    /// One answer: status, where to, bytes, and whether it says how many.
    #[derive(Debug, Clone)]
    pub struct Page {
        pub status: u32,
        pub location: Option<String>,
        pub bytes: Vec<u8>,
        pub says_length: bool,
        /// The connection breaks after this many bytes.
        pub breaks_after: Option<usize>,
    }

    impl Page {
        pub fn of(bytes: impl Into<Vec<u8>>) -> Page {
            Page { status: 200, location: None, bytes: bytes.into(), says_length: true, breaks_after: None }
        }

        pub fn to(location: &str) -> Page {
            Page { status: 302, location: Some(location.into()), ..Page::of("") }
        }
    }

    /// Pages by their addresses, without what follows a `?`.
    #[derive(Default)]
    pub struct Pages {
        pub pages: Mutex<HashMap<String, Page>>,
        pub asked: Mutex<Vec<String>>,
    }

    impl Pages {
        pub fn with(pages: impl IntoIterator<Item = (&'static str, Page)>) -> Pages {
            Pages { pages: Mutex::new(pages.into_iter().map(|(at, page)| (at.to_owned(), page)).collect()), asked: Mutex::default() }
        }
    }

    impl Client for Pages {
        fn get(&self, address: &Address, _accept: &str) -> Result<Answer, Problem> {
            self.asked.lock().unwrap().push(address.to_string());
            let page = self.pages.lock().unwrap().get(&address.to_string()).cloned().ok_or(Problem::Unreachable)?;
            let length = page.says_length.then_some(page.bytes.len() as u64);
            Ok(Answer { status: page.status, location: page.location.clone(), length, body: Box::new(Rest { page, at: 0 }) })
        }
    }

    struct Rest {
        page: Page,
        at: usize,
    }

    impl Body for Rest {
        fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Problem> {
            if self.page.breaks_after.is_some_and(|end| self.at >= end) {
                return Err(Problem::Connection(12030));
            }
            let end = self.page.breaks_after.unwrap_or(self.page.bytes.len());
            let read = buffer.len().min(end - self.at).min(1000);
            buffer[..read].copy_from_slice(&self.page.bytes[self.at..self.at + read]);
            self.at += read;
            Ok(read)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Page, Pages};
    use super::*;
    use crate::address::Hosts;

    const START: &str = "https://github.com/start";

    fn ask(pages: &Pages) -> Result<String, Problem> {
        let address = Address::parse(START, Hosts::GitHub).unwrap();
        text(pages, &address, "*/*", 2048, Duration::from_secs(60))
    }

    #[test]
    fn answers_lead_on_only_to_githubs_addresses() {
        let files = "https://objects.githubusercontent.com/file";
        let pages = Pages::with([(START, Page::to("https://objects.githubusercontent.com/file?sig=1")), (files, Page::of("here"))]);
        assert_eq!(ask(&pages).as_deref(), Ok("here"));
        assert_eq!(*pages.asked.lock().unwrap(), [START, files]);

        for elsewhere in ["https://example.org/file", "http://objects.githubusercontent.com/file"] {
            let pages = Pages::with([(START, Page::to(elsewhere)), ("https://example.org/file", Page::of("not from GitHub"))]);
            assert_eq!(ask(&pages), Err(Problem::Elsewhere(elsewhere.into())));
            assert_eq!(*pages.asked.lock().unwrap(), [START], "it isn't even asked");
        }
    }

    #[test]
    fn a_circle_of_addresses_ends() {
        let pages = Pages::with([(START, Page::to("/start"))]);
        assert!(matches!(ask(&pages), Err(Problem::Unreadable(_))));
        assert_eq!(pages.asked.lock().unwrap().len(), REDIRECTS + 1);
        let nowhere = Page { location: None, ..Page::to("") };
        assert!(matches!(ask(&Pages::with([(START, nowhere)])), Err(Problem::Unreadable(_))));
    }

    #[test]
    fn errors_and_answers_of_the_wrong_size_are_told_apart() {
        let answers = [(404, Problem::Status(404)), (500, Problem::Status(500)), (403, Problem::Wait), (429, Problem::Wait), (407, Problem::Proxy)];
        for (status, problem) in answers {
            assert_eq!(ask(&Pages::with([(START, Page { status, ..Page::of("") })])), Err(problem));
        }
        assert!(!Problem::Proxy.to_string().contains("GitHub"), "it was never reached");
        let long = "x".repeat(2049);
        for says_length in [true, false] {
            let page = Page { says_length, ..Page::of(long.clone()) };
            assert_eq!(ask(&Pages::with([(START, page)])), Err(Problem::Unreadable("it is longer than 2 KB".into())));
        }
        assert_eq!(ask(&Pages::with([(START, Page::of("x".repeat(2048)))])).unwrap().len(), 2048);
        let broken = Page { breaks_after: Some(10), ..Page::of("x".repeat(20)) };
        assert_eq!(ask(&Pages::with([(START, broken)])), Err(Problem::Connection(12030)));
        assert_eq!(ask(&Pages::with([(START, Page::of([0xff, 0xfe]))])), Err(Problem::Unreadable("it isn't text".into())));
        assert_eq!(ask(&Pages::default()), Err(Problem::Unreachable));
    }

    #[test]
    fn an_answer_that_trickles_in_isnt_waited_for() {
        struct Slow;
        impl Body for Slow {
            fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Problem> {
                std::thread::sleep(Duration::from_millis(2));
                buffer[0] = b'x';
                Ok(1)
            }
        }
        impl Client for Slow {
            fn get(&self, _: &Address, _: &str) -> Result<Answer, Problem> {
                Ok(Answer { status: 200, location: None, length: None, body: Box::new(Slow) })
            }
        }
        let address = Address::parse(START, Hosts::GitHub).unwrap();
        assert_eq!(text(&Slow, &address, "*/*", 1 << 20, Duration::from_millis(50)), Err(Problem::TooSlow));
    }
}
