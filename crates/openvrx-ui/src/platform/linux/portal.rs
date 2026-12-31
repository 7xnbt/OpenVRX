//! What the desktop does for programs, whichever desktop it is: file dialogs
//! and the light or dark look (xdg-desktop-portal), and showing a file in the
//! file manager.  All of it is asked over D-Bus.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, Once, PoisonError};
use std::time::Duration;

use openvrx_brand::color::Mode;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use super::dialogs::Filter;

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const REQUEST: &str = "org.freedesktop.portal.Request";
const FILES: &str = "org.freedesktop.portal.FileChooser";
const SETTINGS: &str = "org.freedesktop.portal.Settings";
/// Where the portal keeps the look, and what it calls it there.
const LOOK: (&str, &str) = ("org.freedesktop.appearance", "color-scheme");

/// Show the desktop's file dialog and wait for the choice; `None` when it was
/// cancelled.  With `save_as`, a name, it is one for saving.  An error means
/// that no dialog was shown.
pub fn choose_file(title: &str, filters: &[Filter], save_as: Option<&str>) -> Result<Option<PathBuf>, String> {
    let connection = Connection::session().map_err(|e| format!("there is no session bus: {e}"))?;
    choose_over(&connection, title, filters, save_as).map_err(|e| format!("the desktop's portal shows no file dialog: {e}"))
}

fn choose_over(connection: &Connection, title: &str, filters: &[Filter], save_as: Option<&str>) -> zbus::Result<Option<PathBuf>> {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let files = Proxy::new(connection, PORTAL, PORTAL_PATH, FILES)?;
    // Starts the portal, and fails when it has no dialogs.
    files.get_property::<u32>("version")?;

    // The answer is a signal of an object whose name is known beforehand, so
    // that it can be listened to before the question.
    let token = format!("openvrx_{}_{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed));
    let me = connection.unique_name().map(|name| name.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
    let request = format!("{PORTAL_PATH}/request/{me}/{token}");
    let request = Proxy::new(connection, PORTAL, request, REQUEST)?;
    let mut answers = request.receive_signal("Response")?;

    // A pattern has kind 0.
    let shown = |filter: &Filter| (filter.name.clone(), filter.patterns.iter().map(|pattern| (0u32, pattern.clone())).collect::<Vec<_>>());
    let mut options: HashMap<&str, Value<'_>> = HashMap::from([("handle_token", Value::from(token.as_str()))]);
    if !filters.is_empty() {
        options.insert("filters", Value::from(filters.iter().map(shown).collect::<Vec<_>>()));
    }
    if let Some(name) = save_as {
        options.insert("current_name", Value::from(name));
    }
    let method = if save_as.is_some() { "SaveFile" } else { "OpenFile" };
    let _: OwnedObjectPath = files.call(method, &("", title, options))?;

    let answer = answers.next().ok_or_else(|| zbus::Error::Failure("the session bus is gone".into()))?;
    let (outcome, results): (u32, HashMap<String, OwnedValue>) = answer.body().deserialize()?;
    match outcome {
        0 => {
            let uris = results.get("uris").and_then(|uris| Vec::<String>::try_from(uris.try_clone().ok()?).ok()).unwrap_or_default();
            let file = uris.first().and_then(|uri| path_of(uri));
            file.map(Some).ok_or_else(|| zbus::Error::Failure(format!("it named no local file: {uris:?}")))
        }
        1 => Ok(None),
        _ => Err(zbus::Error::Failure("the dialog was ended without an answer".into())),
    }
}

/// The file a `file://` address means.
fn path_of(uri: &str) -> Option<PathBuf> {
    // Between the slashes may be the name of this PC.
    let rest = uri.strip_prefix("file://")?;
    let coded = rest[rest.find('/')?..].as_bytes();
    let mut bytes = Vec::with_capacity(coded.len());
    let mut at = 0;
    while let Some(&byte) = coded.get(at) {
        if byte == b'%' {
            let digits = std::str::from_utf8(coded.get(at + 1..at + 3)?).ok()?;
            bytes.push(u8::from_str_radix(digits, 16).ok()?);
            at += 3;
        } else {
            bytes.push(byte);
            at += 1;
        }
    }
    Some(PathBuf::from(OsString::from_vec(bytes)))
}

/// The `file://` address of a file.
fn uri_of(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// Ask the file manager to show a file selected in its folder.
pub fn show_in_folder(path: &Path) -> Result<(), String> {
    const NAME: &str = "org.freedesktop.FileManager1";
    let path = std::path::absolute(path).map_err(|e| e.to_string())?;
    let ask = || -> zbus::Result<()> {
        let connection = Connection::session()?;
        Proxy::new(&connection, NAME, "/org/freedesktop/FileManager1", NAME)?.call("ShowItems", &(vec![uri_of(&path)], ""))
    };
    ask().map_err(|e| e.to_string())
}

/// Whether apps are to be light or dark in the desktop's settings; `None`
/// when it doesn't say.  The first call waits a moment for the answer, later
/// ones don't: a thread keeps listening to the desktop.
pub fn system_mode() -> Option<Mode> {
    const FIRST: Duration = Duration::from_millis(300);
    static LISTENING: Once = Once::new();
    /// `None` until the desktop has answered.
    static KNOWN: Mutex<Option<Option<Mode>>> = Mutex::new(None);
    static ANSWERED: Condvar = Condvar::new();
    let tell = |mode| {
        *KNOWN.lock().unwrap_or_else(PoisonError::into_inner) = Some(mode);
        ANSWERED.notify_all();
    };
    LISTENING.call_once(|| {
        let spawned = std::thread::Builder::new().name("openvrx-look".into()).spawn(move || {
            let followed = Connection::session().and_then(|connection| follow_look(&connection, tell));
            if let Err(error) = followed {
                tracing::debug!(%error, "the desktop doesn't say whether apps should be light or dark");
                tell(None);
            }
        });
        if let Err(error) = spawned {
            tracing::warn!(%error, "couldn't start a thread that asks for the desktop's look");
            tell(None);
        }
    });
    let known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    static WAITED: Once = Once::new();
    if WAITED.is_completed() {
        return known.flatten();
    }
    let (known, _) = ANSWERED.wait_timeout_while(known, FIRST, |known| known.is_none()).unwrap_or_else(PoisonError::into_inner);
    WAITED.call_once(|| {});
    known.flatten()
}

/// Tell the look now and after every change, until the session bus is gone.
fn follow_look(connection: &Connection, tell: impl Fn(Option<Mode>)) -> zbus::Result<()> {
    let settings = Proxy::new(connection, PORTAL, PORTAL_PATH, SETTINGS)?;
    let changes = settings.receive_signal("SettingChanged")?;
    let now: OwnedValue = settings.call("Read", &LOOK)?;
    tell(mode_of(&now));
    for change in changes {
        let (space, key, value): (String, String, OwnedValue) = change.body().deserialize()?;
        if (space.as_str(), key.as_str()) == LOOK {
            tell(mode_of(&value));
        }
    }
    Ok(())
}

/// The portal's number for a look: 1 is dark, 2 is light, 0 is no wish.
/// `Read` wraps it twice.
fn mode_of(value: &Value<'_>) -> Option<Mode> {
    match value {
        Value::Value(inner) => mode_of(inner),
        Value::U32(1) => Some(Mode::Dark),
        Value::U32(2) => Some(Mode::Light),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufRead;
    use std::process::{Child, Command, Stdio};
    use std::sync::{mpsc, Arc};

    use zbus::blocking::connection::Builder;
    use zbus::object_server::SignalContext;

    use super::*;

    /// A bus for one test.  It starts no programs, unlike the user's, where
    /// the real portal would open a dialog.
    const SETTINGS_OF_BUS: &str = r#"<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><policy context="default">
        <allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/></policy></busconfig>"#;

    struct Bus {
        daemon: Child,
        address: String,
    }

    impl Bus {
        fn new(test: &str) -> Option<Bus> {
            let settings = std::env::temp_dir().join(format!("openvrx-ui-test-bus-{test}-{}.conf", std::process::id()));
            std::fs::write(&settings, SETTINGS_OF_BUS).unwrap();
            let mut command = Command::new("dbus-daemon");
            command.arg("--config-file").arg(&settings).args(["--nofork", "--print-address"]).stdout(Stdio::piped()).stderr(Stdio::null());
            let mut daemon = command.spawn().inspect_err(|e| eprintln!("skipped: no dbus-daemon here: {e}")).ok()?;
            let mut address = String::new();
            std::io::BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
            std::fs::remove_file(&settings).unwrap();
            Some(Bus { daemon, address: address.trim().to_owned() })
        }

        fn connect(&self) -> Connection {
            Builder::address(self.address.as_str()).unwrap().build().unwrap()
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    /// What a portal was asked: the method, the title and the options.
    type Asked = Arc<Mutex<Vec<(String, String, HashMap<String, OwnedValue>)>>>;

    /// Stands in for the desktop's file dialogs, with the user's choice.
    struct Files {
        asked: Asked,
        outcome: u32,
        uris: Vec<String>,
    }

    impl Files {
        async fn answer(&self, method: &str, title: &str, options: HashMap<String, OwnedValue>, signals: &SignalContext<'_>, caller: &str) -> OwnedObjectPath {
            let token: String = options["handle_token"].try_clone().unwrap().try_into().unwrap();
            let path = format!("{PORTAL_PATH}/request/{}/{token}", caller.trim_start_matches(':').replace('.', "_"));
            self.asked.lock().unwrap().push((method.into(), title.into(), options));
            let results = HashMap::from([("uris", Value::from(self.uris.clone()))]);
            signals.connection().emit_signal(None::<&str>, path.as_str(), REQUEST, "Response", &(self.outcome, results)).await.unwrap();
            path.try_into().unwrap()
        }
    }

    #[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
    impl Files {
        async fn open_file(
            &self,
            _parent: &str,
            title: &str,
            options: HashMap<String, OwnedValue>,
            #[zbus(signal_context)] signals: SignalContext<'_>,
            #[zbus(header)] header: zbus::message::Header<'_>,
        ) -> OwnedObjectPath {
            self.answer("OpenFile", title, options, &signals, header.sender().unwrap()).await
        }

        async fn save_file(
            &self,
            _parent: &str,
            title: &str,
            options: HashMap<String, OwnedValue>,
            #[zbus(signal_context)] signals: SignalContext<'_>,
            #[zbus(header)] header: zbus::message::Header<'_>,
        ) -> OwnedObjectPath {
            self.answer("SaveFile", title, options, &signals, header.sender().unwrap()).await
        }

        #[zbus(property, name = "version")]
        fn version(&self) -> u32 {
            3
        }
    }

    /// Stands in for the desktop's settings.
    struct Look(u32);

    #[zbus::interface(name = "org.freedesktop.portal.Settings")]
    impl Look {
        fn read(&self, space: &str, key: &str) -> OwnedValue {
            assert_eq!((space, key), LOOK);
            Value::Value(Box::new(Value::U32(self.0))).try_to_owned().unwrap()
        }
    }

    #[test]
    fn a_file_is_chosen_in_the_dialog_of_the_desktop() {
        let Some(bus) = Bus::new("files") else { return };
        let asked = Asked::default();
        let desktop = |outcome, uris: &[&str]| {
            let files = Files { asked: asked.clone(), outcome, uris: uris.iter().map(|uri| (*uri).to_owned()).collect() };
            Builder::address(bus.address.as_str()).unwrap().serve_at(PORTAL_PATH, files).unwrap().name(PORTAL).unwrap().build().unwrap()
        };
        let pictures = Filter { name: "Pictures".into(), patterns: vec!["*.[pP][nN][gG]".into()] };

        let portal = desktop(0, &["file:///home/me/a%20b%C3%A4.png"]);
        let chosen = choose_over(&bus.connect(), "Choose a picture", std::slice::from_ref(&pictures), None).unwrap();
        assert_eq!(chosen.as_deref(), Some(Path::new("/home/me/a bä.png")));
        let saved = choose_over(&bus.connect(), "Export", &[], Some("mine.toml")).unwrap();
        assert!(saved.is_some());
        {
            let asked = asked.lock().unwrap();
            let [(open, title, options), (save, _, saving)] = &asked[..] else { panic!("{asked:?}") };
            assert_eq!((open.as_str(), title.as_str(), save.as_str()), ("OpenFile", "Choose a picture", "SaveFile"));
            assert_eq!(options["filters"].value_signature(), "a(sa(us))");
            assert!(!options.contains_key("current_name"));
            assert_eq!(String::try_from(saving["current_name"].try_clone().unwrap()).unwrap(), "mine.toml");
        }
        portal.close().unwrap();

        let portal = desktop(1, &[]);
        assert_eq!(choose_over(&bus.connect(), "Choose", &[], None).unwrap(), None, "cancelled");
        portal.close().unwrap();
        assert!(choose_over(&bus.connect(), "Choose", &[], None).is_err(), "there is no portal any more");
    }

    #[test]
    fn the_look_of_the_desktop_is_followed() {
        let Some(bus) = Bus::new("look") else { return };
        let portal = Builder::address(bus.address.as_str()).unwrap().serve_at(PORTAL_PATH, Look(1)).unwrap().name(PORTAL).unwrap().build().unwrap();
        let (tx, rx) = mpsc::channel();
        let connection = bus.connect();
        let follower = std::thread::spawn(move || follow_look(&connection, move |mode| tx.send(mode).unwrap()));
        let next = || rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(next(), Some(Mode::Dark));
        let change = |key: &str, look: u32| {
            portal.emit_signal(None::<&str>, PORTAL_PATH, SETTINGS, "SettingChanged", &(LOOK.0, key, Value::U32(look))).unwrap();
        };
        change("accent-color", 1);
        change(LOOK.1, 2);
        assert_eq!(next(), Some(Mode::Light));
        change(LOOK.1, 0);
        assert_eq!(next(), None, "the user has no wish");
        drop(bus);
        // The bus is gone, which ends it one way or the other.
        let _ = follower.join().unwrap();
    }

    #[test]
    fn addresses_of_files_are_read_and_written() {
        for (path, uri) in [("/a/b.png", "file:///a/b.png"), ("/a b/%/ä?#", "file:///a%20b/%25/%C3%A4%3F%23")] {
            assert_eq!(uri_of(Path::new(path)), uri);
            assert_eq!(path_of(uri).as_deref(), Some(Path::new(path)));
        }
        assert_eq!(path_of("file://pc/a").as_deref(), Some(Path::new("/a")));
        for uri in ["https://example.org/a", "file://", "file:///a%2", "file:///a%zz"] {
            assert_eq!(path_of(uri), None, "{uri}");
        }
    }
}
