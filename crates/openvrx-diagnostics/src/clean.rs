//! Taking names and serial numbers out of logs that are to be shared.
//!
//! A [`Cleaner`] first reads everything that goes into a report, to learn
//! which serial numbers there are, and then replaces them.  The same one gets
//! the same stand-in everywhere, so that lines can still be matched to each
//! other.  What it doesn't recognize stays in, so nobody may be told that the
//! result is anonymous.

use std::collections::HashMap;
use std::ops::Range;

const PERSON: &str = "<user>";
const PC: &str = "<pc>";
const EMAIL: &str = "<e-mail>";
const ADDRESS: &str = "<address>";
const STEAM_ID: &str = "<Steam id>";

/// Fewer letters and digits than this are no serial number: many devices
/// have one like `0` or `0001`, which would be found all over a log.
const SHORTEST_SERIAL: usize = 5;
/// Names shorter than this are only replaced as they are written: `max` is
/// also a word.
const SHORT_NAME: usize = 4;
/// Folders next to those of people.
const NOBODYS: [&str; 4] = ["public", "default", "default user", "all users"];

/// What is known to be private before anything was read.
#[derive(Debug, Clone, Default)]
pub struct Names {
    /// Names of the user: of the account, and of its folder.
    pub people: Vec<String>,
    /// Names of the PC and its domain.
    pub pcs: Vec<String>,
    /// Serial numbers of devices.
    pub serials: Vec<String>,
}

impl Names {
    /// Those Windows knows.
    pub fn of_this_pc() -> Self {
        let read = |name: &str| std::env::var_os(name).map(|value| value.to_string_lossy().into_owned());
        let folder = std::env::var_os("USERPROFILE").and_then(|home| Some(std::path::Path::new(&home).file_name()?.to_string_lossy().into_owned()));
        Self {
            people: read("USERNAME").into_iter().chain(folder).collect(),
            pcs: ["COMPUTERNAME", "HOSTNAME", "USERDOMAIN"].into_iter().filter_map(read).collect(),
            serials: Vec::new(),
        }
    }
}

/// Replaces names and serial numbers.
#[derive(Debug, Default)]
pub struct Cleaner {
    /// Names and what stands for them.
    names: Vec<(String, &'static str)>,
    /// The ways to write each serial number, in lower case, and its number.
    serials: HashMap<String, usize>,
    devices: usize,
}

impl Cleaner {
    /// One that knows these names.
    pub fn new(names: &Names) -> Self {
        let known = |list: &[String], stand_in| -> Vec<(String, &'static str)> {
            list.iter().map(|name| name.trim()).filter(|name| !name.is_empty()).map(|name| (name.to_owned(), stand_in)).collect()
        };
        let mut cleaner = Self { names: known(&names.people, PERSON), ..Self::default() };
        cleaner.names.extend(known(&names.pcs, PC));
        for serial in &names.serials {
            cleaner.add_serial(serial);
        }
        cleaner
    }

    /// Learn the serial numbers in a text.
    pub fn learn(&mut self, text: &str) {
        let lower = text.to_ascii_lowercase();
        for start in ["lhr-", "lhb-"] {
            for at in starts_of(&lower, start) {
                let end = run_end(&lower, at + start.len());
                if end - at >= start.len() + 4 {
                    self.add_serial(&lower[at..end]);
                }
            }
        }
        for marker in ["s/n", "serial"] {
            for at in starts_of(&lower, marker) {
                self.learn_labeled(&lower, at + marker.len());
            }
        }
        // Radio receivers: `AB12CD34EF-LYM`.
        for (at, _) in text.match_indices('-') {
            let (start, end) = (run_start(text, at), run_end(text, at + 1));
            let kind = &text[at + 1..end];
            let is_kind = kind.len() == 3
                && (kind.bytes().all(|b| b.is_ascii_uppercase()) || ["ym", "yx", "yb"].iter().any(|end| kind.ends_with(end)));
            if is_kind && at - start >= 8 && is_hex(&text[start..at]) {
                self.add_serial(&text[start..end]);
            }
        }
        // `base 12AB34CD`, `basestation 313219277`, `HTC BS 12AB34`.
        for (marker, decimal) in [("base ", false), ("basestation ", true), ("base station ", false), ("htc bs ", false)] {
            for at in starts_of(&lower, marker) {
                let start = at + marker.len();
                let start = if lower[start..].starts_with("0x") { start + 2 } else { start };
                let id = &lower[start..run_end(&lower, start)];
                let digits = id.bytes().all(|b| b.is_ascii_digit());
                if decimal && digits {
                    if let Ok(number) = id.parse::<u32>() {
                        self.add(&[id.to_owned(), format!("{number:08x}")]);
                    }
                } else if (6..=8).contains(&id.len()) && is_hex(id) {
                    self.add_base_station(id);
                }
            }
        }
        // Windows' name of a USB device ends with its serial number, or with
        // one Windows made up, which has an `&`.
        for (at, _) in lower.match_indices("pid_") {
            let rest = &lower[at..];
            let Some(separator) = rest.find(['\\', '#']).filter(|length| *length <= 24) else { continue };
            let value = rest[separator..].trim_start_matches(['\\', '#']);
            let end = value.find(|c: char| !(c.is_alphanumeric() || "-_.&".contains(c))).unwrap_or(value.len());
            if !value[..end].contains('&') {
                self.add_labeled(&value[..end]);
            }
        }
        // OpenVRX's own names of what is plugged in: `key=htc_vive/X`.
        for at in starts_of(&lower, "key=") {
            let rest = &lower[at + 4..];
            let kind = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
            if let Some(value) = rest[kind..].strip_prefix('/') {
                self.add_labeled(value.split(char::is_whitespace).next().unwrap_or_default());
            }
        }
        // The Vive's driver: vendor, product and serial number of the panel.
        for (at, marker) in lower.match_indices("hmddeviceconnect(") {
            let numbers = lower[at + marker.len()..].split([')', '\n']).next().unwrap_or_default();
            self.add_labeled(numbers.split(',').nth(2).unwrap_or_default().trim());
        }
        // The Vive's driver names files after the panel they are for.
        for (at, _) in lower.match_indices("_mura") {
            self.add_labeled(&lower[run_start(&lower, at)..at]);
        }
    }

    /// Learn what stands after `serial` or `s/n`: `serial="X"`, `s/n X:`,
    /// `"serial": "X"`, `serial number X`, `serials=["X", "Y"]`.
    fn learn_labeled(&mut self, lower: &str, after: usize) {
        let rest = &lower[after..];
        let rest = rest.strip_prefix('s').unwrap_or(rest);
        let rest = rest.strip_prefix([' ', '_', '-']).and_then(|rest| rest.strip_prefix("number")).unwrap_or(rest);
        let mut value = rest.trim_start_matches(['"', ' ', ':', '=', '[', '(']);
        value = value.strip_prefix("some(").unwrap_or(value);
        let mut quoted = rest.len() > value.len() && rest[..rest.len() - value.len()].ends_with('"');
        if let Some(text) = value.strip_prefix('"') {
            (value, quoted) = (text, true);
        }
        if rest.len() == value.len() {
            return;
        }
        if !quoted {
            let end = value.find(|c: char| !(c.is_alphanumeric() || "-_.".contains(c))).unwrap_or(value.len());
            self.add_labeled(value[..end].trim_end_matches(['.', '-']));
            return;
        }
        while let Some((serial, next)) = value.split_once('"') {
            if serial.contains('\n') {
                return;
            }
            self.add_labeled(serial.trim_end_matches('\\'));
            let Some(another) = next.strip_prefix(", \"") else { return };
            // The next field of the same line has a name first.
            if another.split_once('"').is_none_or(|(_, after)| after.starts_with([':', '='])) {
                return;
            }
            value = another;
        }
    }

    /// Something that is called a serial number, if it looks like one.
    fn add_labeled(&mut self, value: &str) {
        let count = value.chars().filter(|c| c.is_alphanumeric()).count();
        let version = value.contains('.') && value.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        // Some devices have only zeros, and so has much else in a log.
        let zeros = value.chars().filter(|c| c.is_alphanumeric()).all(|c| c == '0');
        if (SHORTEST_SERIAL..=64).contains(&count) && value.bytes().any(|b| b.is_ascii_digit()) && !version && !zeros {
            self.add_serial(value);
        }
    }

    /// Know a serial number, and its parts that stand alone in some lines.
    fn add_serial(&mut self, serial: &str) {
        let serial = serial.trim().to_ascii_lowercase();
        if serial.chars().filter(|c| c.is_alphanumeric()).count() < SHORTEST_SERIAL {
            return;
        }
        if let Some(id) = serial.strip_prefix("lhb-") {
            self.add_base_station(id);
        } else if let Some(id) = serial.strip_prefix("lhr-") {
            self.add(&[serial.clone(), id.to_owned()]);
        } else if let Some((id, kind)) = serial.split_once('-').filter(|(id, kind)| kind.len() == 3 && id.len() >= 8 && is_hex(id)) {
            self.add(&[format!("{id}-{kind}"), id.to_owned()]);
        } else {
            self.add(&[serial]);
        }
    }

    /// A base station's number is written in three ways.
    fn add_base_station(&mut self, id: &str) {
        let mut ways = vec![format!("lhb-{id}"), id.to_owned()];
        if let Ok(number) = u32::from_str_radix(id, 16) {
            ways.push(number.to_string());
        }
        self.add(&ways);
    }

    /// Know several ways to write one serial number.
    fn add(&mut self, ways: &[String]) {
        let known = ways.iter().find_map(|way| self.serials.get(way).copied());
        let number = known.unwrap_or_else(|| {
            self.devices += 1;
            self.devices
        });
        for way in ways.iter().filter(|way| way.len() >= SHORTEST_SERIAL) {
            self.serials.entry(way.clone()).or_insert(number);
        }
    }

    /// The text without what is known to be private.  Learn from everything
    /// first.
    pub fn clean(&self, text: &str) -> String {
        let lower = text.to_ascii_lowercase();
        let mut found: Vec<(Range<usize>, String)> = Vec::new();
        for (name, stand_in) in &self.names {
            let places = if name.chars().count() < SHORT_NAME { words(text, name) } else { words(&lower, &name.to_ascii_lowercase()) };
            found.extend(places.into_iter().map(|at| (at..at + name.len(), (*stand_in).to_owned())));
        }
        for (serial, number) in &self.serials {
            found.extend(words(&lower, serial).into_iter().map(|at| (at..at + serial.len(), format!("<device {number}>"))));
        }
        let people = self.names.iter().filter(|(_, stand_in)| *stand_in == PERSON).map(|(name, _)| name.to_ascii_lowercase()).collect::<Vec<_>>();
        found.extend(user_folders(&lower, &people).into_iter().map(|range| (range, PERSON.to_owned())));
        found.extend(emails(text).into_iter().map(|range| (range, EMAIL.to_owned())));
        found.extend(addresses(text).into_iter().map(|range| (range, ADDRESS.to_owned())));
        found.extend(steam_ids(text).into_iter().map(|range| (range, STEAM_ID.to_owned())));
        // The longest first among those that begin at the same place.
        found.sort_by(|(a, _), (b, _)| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));

        let mut clean = String::with_capacity(text.len());
        let mut done = 0;
        for (range, stand_in) in found {
            if range.start >= done {
                clean.push_str(&text[done..range.start]);
                clean.push_str(&stand_in);
            }
            // Of two that overlap, the rest of the second goes too.
            done = done.max(range.end);
        }
        clean.push_str(&text[done..]);
        clean
    }
}

/// Where the letters and digits around `at` begin.
fn run_start(text: &str, at: usize) -> usize {
    text[..at].char_indices().rev().take_while(|(_, c)| c.is_alphanumeric()).last().map_or(at, |(start, _)| start)
}

/// Where the letters and digits from `at` on end.
fn run_end(text: &str, at: usize) -> usize {
    text[at..].find(|c: char| !c.is_alphanumeric()).map_or(text.len(), |length| at + length)
}

/// Hexadecimal, and no word like `facade`.
fn is_hex(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_hexdigit()) && text.bytes().any(|b| b.is_ascii_digit())
}

/// Where a word begins with this.
fn starts_of(text: &str, start: &str) -> Vec<usize> {
    text.match_indices(start).map(|(at, _)| at).filter(|at| !text[..*at].ends_with(char::is_alphanumeric)).collect()
}

/// Where this stands as a word of its own, or as a number after `0x`.
fn words(text: &str, word: &str) -> Vec<usize> {
    let alone = |at: usize| {
        let before = &text[..at];
        let before = before.strip_suffix("0x").unwrap_or(before);
        !before.ends_with(char::is_alphanumeric) && !text[at + word.len()..].starts_with(char::is_alphanumeric)
    };
    text.match_indices(word).map(|(at, _)| at).filter(|at| alone(*at)).collect()
}

/// The names in paths like `C:\Users\name`, whosever they are, with any kind
/// and number of slashes.  Takes lower case.
fn user_folders(text: &str, people: &[String]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for at in starts_of(text, "users") {
        let rest = &text[at + 5..];
        let name = rest.trim_start_matches(['\\', '/']);
        if name.len() == rest.len() {
            continue;
        }
        let end = name.find(|c: char| "\\/\"<>|:*?\r\n".contains(c)).unwrap_or(name.len());
        // A name may have spaces, but where no folder follows, the spaces
        // may belong to the sentence.
        let length = if name[end..].starts_with(['\\', '/']) {
            end
        } else {
            let known = people.iter().filter(|person| name.starts_with(person.as_str()) && !name[person.len()..].starts_with(char::is_alphanumeric));
            let word = name[..end].find(|c: char| c.is_whitespace() || "',;)]}".contains(c)).unwrap_or(end);
            known.map(String::len).max().unwrap_or(word)
        };
        if length > 0 && !NOBODYS.contains(&&name[..length]) {
            // `name` ends where the text does.
            let start = text.len() - name.len();
            found.push(start..start + length);
        }
    }
    found
}

fn emails(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices('@') {
        let before = |c: char| c.is_alphanumeric() || "._%+-".contains(c);
        let start = text[..at].char_indices().rev().take_while(|(_, c)| before(*c)).last().map_or(at, |(start, _)| start);
        let after = &text[at + 1..];
        let end = after.find(|c: char| !(c.is_alphanumeric() || ".-".contains(c))).unwrap_or(after.len());
        let host = after[..end].trim_end_matches(['.', '-']);
        // `tool@1.2.3` is a version.
        let real = host.rsplit_once('.').is_some_and(|(name, last)| !name.is_empty() && last.len() >= 2 && last.chars().all(char::is_alphabetic));
        if start < at && real {
            found.push(start..at + 1 + host.len());
        }
    }
    found
}

/// Addresses of Bluetooth and network devices: `12:34:56:AB:CD:EF`.
fn addresses(text: &str) -> Vec<Range<usize>> {
    const LENGTH: usize = 17;
    let bytes = text.as_bytes();
    let is_one = |start: usize| {
        let part = &bytes[start..start + LENGTH];
        let separator = part[2];
        let inside = |b: u8| b.is_ascii_alphanumeric() || b == separator;
        matches!(separator, b':' | b'-')
            && part.iter().enumerate().all(|(i, b)| if i % 3 == 2 { *b == separator } else { b.is_ascii_hexdigit() })
            && !(start > 0 && inside(bytes[start - 1]))
            && !bytes.get(start + LENGTH).is_some_and(|b| inside(*b))
    };
    (0..(bytes.len() + 1).saturating_sub(LENGTH)).filter(|start| is_one(*start)).map(|start| start..start + LENGTH).collect()
}

/// The numbers of people's Steam accounts.
fn steam_ids(text: &str) -> Vec<Range<usize>> {
    let ends = |at: &usize| run_end(text, *at) == at + 17 && text[*at..at + 17].bytes().all(|b| b.is_ascii_digit());
    starts_of(text, "7656119").into_iter().filter(ends).map(|at| at..at + 17).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        Names { people: vec!["Jo Doe".into(), "jodoe".into()], pcs: vec!["DESKTOP-TEST01".into()], serials: Vec::new() }
    }

    /// Learn from a text and clean it.
    fn clean(names: &Names, text: &str) -> String {
        let mut cleaner = Cleaner::new(names);
        cleaner.learn(text);
        cleaner.clean(text)
    }

    #[test]
    fn a_users_folder_loses_the_name_however_it_is_written() {
        for (line, expected) in [
            (r"path=C:\Users\jodoe\AppData\Local\OpenVRX\openvrx.toml", r"path=C:\Users\<user>\AppData\Local\OpenVRX\openvrx.toml"),
            (r#"Some("C:\\Users\\jodoe\\AppData")"#, r#"Some("C:\\Users\\<user>\\AppData")"#),
            ("file:///C:/Users/JoDoe/x.txt", "file:///C:/Users/<user>/x.txt"),
            (r"c:\users\Jo Doe\x", r"c:\users\<user>\x"),
            (r"in C:\Users\Jo Doe there is nothing", r"in C:\Users\<user> there is nothing"),
            // Somebody else's, and one a program shortened or garbled.
            (r"C:\Users\Ann Other\x and D:\Users\JODOE~1\x", r"C:\Users\<user>\x and D:\Users\<user>\x"),
            ("C:\\Users\\Jos\u{fffd}\\x", r"C:\Users\<user>\x"),
            (r#"home="C:\Users\ann""#, r#"home="C:\Users\<user>""#),
            (r"C:\Users\ann isn't there", r"C:\Users\<user> isn't there"),
            (r"C:\Users\Public\x", r"C:\Users\Public\x"),
            (r"C:\Users\", r"C:\Users\"),
        ] {
            assert_eq!(clean(&names(), line), expected);
        }
    }

    #[test]
    fn names_go_as_words_and_leave_other_words_alone() {
        assert_eq!(clean(&names(), r#""host": "DESKTOP-TEST01 (windows/x86_64)""#), r#""host": "<pc> (windows/x86_64)""#);
        assert_eq!(clean(&names(), r"\\desktop-test01\share, jodoe_backup, jodoes"), r"\\<pc>\share, <user>_backup, jodoes");
        let short = Names { people: vec!["Ed".into()], pcs: vec!["PC".into()], serials: Vec::new() };
        let line = r"it ended, id=ed, Ed said the pc of PC2 is C:\Users\ed\x on PC";
        assert_eq!(clean(&short, line), r"it ended, id=ed, <user> said the pc of PC2 is C:\Users\<user>\x on <pc>");
        assert_eq!(clean(&Names { people: vec![String::new(), " ".into()], ..Names::default() }, "a b"), "a b");
    }

    #[test]
    fn a_serial_number_has_one_stand_in_in_every_form() {
        let text = r#"0001, 0001: s/n LHR-00000A01: HID (interface 0) driver="x"
key=some_headset/LHR-00000A01 panel=NotNeeded
Loading 'C:\config\lighthouse\lhr-00000a01\userdata\Green_9X01Y02Z03_mura_analyzes.mc'
a driver added a device serial="LHB-0000B0C1" class=TrackingReference
LHR-00000A01 H: ----- BOOTSTRAPPED base 0000B0C1 (delayed) distance 1.8m base pitch 12.0 deg -----
Preferred basestation 45249, framer provided base configuration, no base stations seen"#;
        let expected = r#"0001, 0001: s/n <device 1>: HID (interface 0) driver="x"
key=some_headset/<device 1> panel=NotNeeded
Loading 'C:\config\lighthouse\<device 1>\userdata\Green_<device 3>_mura_analyzes.mc'
a driver added a device serial="<device 2>" class=TrackingReference
<device 1> H: ----- BOOTSTRAPPED base <device 2> (delayed) distance 1.8m base pitch 12.0 deg -----
Preferred basestation <device 2>, framer provided base configuration, no base stations seen"#;
        assert_eq!(clean(&names(), text), expected);
    }

    #[test]
    fn base_stations_are_recognized_without_their_prefix() {
        for (line, expected) in [
            ("Trying to start tracking from base 1A2B3C4D: no", "Trying to start tracking from base <device 1>: no"),
            ("Preferred basestation 439041101, 0x1A2B3C4D", "Preferred basestation <device 1>, 0x<device 1>"),
            (r#"heard=["HTC BS 12AB34", "HTC BS 56CD78"]"#, r#"heard=["HTC BS <device 1>", "HTC BS <device 2>"]"#),
            (r#"heard=["LHB-1A2B3C4D"]"#, r#"heard=["<device 1>"]"#),
            ("the base facade", "the base facade"),
        ] {
            assert_eq!(clean(&names(), line), expected);
        }
    }

    #[test]
    fn receivers_and_other_devices_lose_their_serial_numbers() {
        for (line, expected) in [
            ("s/n AB12CD34EF-LYM: a radio; AB12CD34EF: opened", "s/n <device 1>: a radio; <device 1>: opened"),
            ("key=steamvr_radio/AB12CD34EF-LYM", "key=steamvr_radio/<device 1>"),
            ("s/n 12AB3456CD: a dongle\nAttempting HID Open IMU: 12AB3456CD", "s/n <device 1>: a dongle\nAttempting HID Open IMU: <device 1>"),
            (r"USB\VID_0001&PID_0002\1WMHH000X00000 there", r"USB\VID_0001&PID_0002\<device 1> there"),
            (r"\\?\hid#vid_0001&pid_0002&mi_00#8&1a2b3c4d&0&0000#", r"\\?\hid#vid_0001&pid_0002&mi_00#8&1a2b3c4d&0&0000#"),
            (r#"{ "serial": "ZZ-100-200", "class": "Controller" }"#, r#"{ "serial": "<device 1>", "class": "Controller" }"#),
            (r#"serials=["AAA-0001", "BBB-0002"]"#, r#"serials=["<device 1>", "<device 2>"]"#),
            ("serial number: QQ7788X.", "serial number: <device 1>."),
            ("key=wmr/12345-AB panel=DirectMode", "key=wmr/<device 1> panel=DirectMode"),
            ("HmdDeviceConnect( 11111, 22222, 1234567, 33 )", "HmdDeviceConnect( 11111, 22222, <device 1>, 33 )"),
        ] {
            assert_eq!(clean(&names(), line), expected);
        }
    }

    #[test]
    fn what_is_no_serial_number_stays() {
        for line in [
            "2026-12-15T07:02:16.485395Z  INFO openvrxd: the runtime starts build=0.1.1-ebf9c0a12 pid=4242",
            r#"serial="unknown" serial=0 s/n 0001: serial="1.2.3" 1.2.3 0001"#,
            r"s/n 00000000: a device, {0.0.1.00000000}.{1a2b3c4d-0000-0000-0000-000000000001}",
            "the serial port, serialized 12345678 times",
            "steamservices@firmware-win32 2020-01-02 FPGA 538(2.26/10/2), tool@1.2.3",
            "MONITOR\\ABC1234\\{4d36e96e-e325-11ce-bfc1-08002be10318}\\0001: 1920, 0",
            "written 20261229-log ebf9c0a12-dev",
        ] {
            assert_eq!(clean(&names(), line), line);
        }
    }

    #[test]
    fn addresses_of_people_and_devices_go() {
        assert_eq!(clean(&names(), "mail jo.doe+vr@mail.example.com."), "mail <e-mail>.");
        assert_eq!(clean(&names(), "jodoe@example.org"), "<e-mail>");
        assert_eq!(clean(&names(), "station 12:34:56:AB:CD:EF is on, 12-34-56-ab-cd-ef"), "station <address> is on, <address>");
        assert_eq!(clean(&names(), r"userdata\76561190000000001\x"), r"userdata\<Steam id>\x");
    }

    #[test]
    fn serial_numbers_known_beforehand_go_wherever_they_stand() {
        let names = Names { serials: vec!["XY-000001".into(), "LHR-00000002".into(), "1".into()], ..names() };
        assert_eq!(Cleaner::new(&names).clean("opened xy-000001, then 00000002, 1 more"), "opened <device 1>, then <device 2>, 1 more");
    }

    #[test]
    fn text_in_any_language_is_cleaned_without_harm() {
        let names = Names { people: vec!["Zoë".into()], ..Names::default() };
        assert_eq!(clean(&names, "è Zoë è s/n è12345é: è@è"), "è <user> è s/n <device 1>: è@è");
        for text in ["", "-", "@", "s/n", "serial=\"", "base ", "users\\", "pid_", "_mura", "0x", "\u{fffd}-LYM"] {
            assert_eq!(clean(&names, text), text);
        }
    }
}
