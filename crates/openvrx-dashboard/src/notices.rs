//! Which message is in view, and for how long.

use std::collections::HashMap;

use openvrx_brand::icons;
use openvrx_brand::theme::Tone;
use openvrx_ipc::session::Notice as ProgramNotice;

use crate::state::{Device, Notice};

/// How long a message is shown.
const SECONDS: f32 = 6.0;
/// At most this many wait; older ones are worth nothing by then.
const MOST: usize = 12;
/// A battery is low here, and as good as empty there.
const LOW: f32 = 0.15;
const EMPTY: f32 = 0.05;
/// It must have been charged by this much before it is low again.
const RECHARGED: f32 = 0.05;

struct Entry {
    notice: Notice,
    /// The number the runtime knows it by, if it is another program's.
    program: Option<u32>,
    /// Seconds it was in view.
    seen: f32,
}

impl Entry {
    fn is_over(&self) -> bool {
        self.seen >= SECONDS
    }
}

/// The messages that are waiting or in view.
#[derive(Default)]
pub struct Notices {
    entries: Vec<Entry>,
    last: u64,
    /// Other programs' notices that the runtime can forget, and whether it
    /// was told.
    finished: Vec<(u32, bool)>,
}

impl Notices {
    /// Add one of the dashboard's own.
    pub fn add(&mut self, icon: &'static str, tone: Tone, title: &str, text: &str) {
        self.last += 1;
        let notice = Notice { id: self.last, icon, tone, title: title.to_owned(), text: text.to_owned(), lasting: false };
        // The same thing twice is one message.
        self.entries.retain(|e| e.program.is_some() || e.notice.title != notice.title || e.notice.text != notice.text);
        self.entries.push(Entry { notice, program: None, seen: 0.0 });
        if self.entries.len() > MOST {
            if let Some(old) = self.entries.iter().position(|e| e.program.is_none()) {
                self.entries.remove(old);
            }
        }
    }

    /// Take over what the programs have now.
    pub fn sync(&mut self, programs: &[ProgramNotice]) {
        self.entries.retain(|e| e.program.is_none_or(|number| programs.iter().any(|p| p.notice == number)));
        for program in programs {
            if self.finished.iter().any(|(number, _)| *number == program.notice) || self.entries.iter().any(|e| e.program == Some(program.notice)) {
                continue;
            }
            self.last += 1;
            let notice = Notice {
                id: self.last,
                icon: icons::BELL,
                tone: Tone::Accent,
                title: program.from.clone(),
                text: program.text.clone(),
                lasting: program.lasting,
            };
            self.entries.push(Entry { notice, program: Some(program.notice), seen: 0.0 });
        }
        self.finished.retain(|(number, _)| programs.iter().any(|p| p.notice == *number));
    }

    fn at(&self, open: bool) -> Option<usize> {
        // What nobody has seen yet comes first; what lasts comes back when
        // the dashboard is open and it can be clicked away.
        let fresh = self.entries.iter().position(|e| !e.is_over());
        fresh.or_else(|| if open { self.entries.iter().position(|e| e.notice.lasting) } else { None })
    }

    /// The message to show.
    pub fn current(&self, open: bool) -> Option<&Notice> {
        self.at(open).map(|at| &self.entries[at].notice)
    }

    /// The message was in view for `seconds` more.
    pub fn pass(&mut self, open: bool, seconds: f32) {
        let Some(at) = self.at(open) else { return };
        let entry = &mut self.entries[at];
        entry.seen += seconds;
        if entry.is_over() && !entry.notice.lasting {
            self.remove(at);
        }
    }

    /// The user has read the message in view.
    pub fn dismiss(&mut self, id: u64) {
        if let Some(at) = self.entries.iter().position(|e| e.notice.id == id) {
            self.remove(at);
        }
    }

    fn remove(&mut self, at: usize) {
        self.finished.extend(self.entries.remove(at).program.map(|number| (number, false)));
    }

    /// Notices of programs that have been seen since the last time, for the
    /// runtime to forget.
    pub fn take_finished(&mut self) -> Vec<u32> {
        let fresh = self.finished.iter_mut().filter_map(|(number, told)| (!std::mem::replace(told, true)).then_some(*number));
        fresh.collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Charge {
    Good,
    Low,
    Empty,
}

/// Notices when a battery gets low, once each time.
#[derive(Default)]
pub struct Batteries {
    told: HashMap<u32, Charge>,
}

impl Batteries {
    /// Look at the devices.  Returns the title and the text of messages.
    pub fn check(&mut self, devices: &[Device]) -> Vec<(String, String)> {
        let mut messages = Vec::new();
        for device in devices.iter().filter(|d| d.connected) {
            let Some(level) = device.battery else { continue };
            let told = self.told.entry(device.id).or_insert(Charge::Good);
            if device.charging || level > LOW + RECHARGED {
                *told = Charge::Good;
                continue;
            }
            let now = if level <= EMPTY {
                Charge::Empty
            } else if level <= LOW {
                Charge::Low
            } else {
                Charge::Good
            };
            if now > *told {
                *told = now;
                let text = match now {
                    Charge::Empty => format!("The battery is almost empty ({:.0} %).", level * 100.0),
                    _ => format!("The battery is low ({:.0} %).", level * 100.0),
                };
                messages.push((device.role.name().to_owned(), text));
            }
        }
        messages
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Role;

    fn program(notice: u32, lasting: bool) -> ProgramNotice {
        ProgramNotice { notice, session: 1, from: "A program".into(), text: format!("Message {notice}"), lasting }
    }

    fn shown(notices: &Notices, open: bool) -> Option<&str> {
        notices.current(open).map(|n| n.text.as_str())
    }

    #[test]
    fn messages_are_shown_one_after_the_other() {
        let mut notices = Notices::default();
        notices.add(icons::BELL, Tone::Info, "a", "first");
        notices.add(icons::BELL, Tone::Info, "b", "second");
        assert_eq!(shown(&notices, false), Some("first"));
        notices.pass(false, SECONDS);
        assert_eq!(shown(&notices, false), Some("second"));
        notices.pass(false, SECONDS / 2.0);
        assert_eq!(shown(&notices, false), Some("second"));
        notices.pass(false, SECONDS / 2.0);
        assert_eq!(shown(&notices, true), None);
    }

    #[test]
    fn a_message_that_lasts_stays_until_it_was_clicked_away() {
        let mut notices = Notices::default();
        notices.sync(&[program(7, true), program(8, false)]);
        notices.pass(false, SECONDS);
        assert_eq!(shown(&notices, false), Some("Message 8"));
        notices.pass(false, SECONDS);
        assert_eq!(notices.take_finished(), [8]);
        assert!(notices.take_finished().is_empty(), "once is enough");
        assert_eq!(shown(&notices, false), None, "it has been in view");
        // The runtime still has both: nothing starts again.
        notices.sync(&[program(7, true), program(8, false)]);
        assert_eq!(shown(&notices, true), Some("Message 7"), "now it can be clicked");
        let id = notices.current(true).unwrap().id;
        notices.dismiss(id);
        assert_eq!((notices.take_finished(), shown(&notices, true)), (vec![7], None));
        notices.sync(&[]);
        assert!(notices.finished.is_empty());
    }

    #[test]
    fn a_message_its_program_took_back_is_gone() {
        let mut notices = Notices::default();
        notices.sync(&[program(1, false), program(2, false)]);
        notices.sync(&[program(2, false)]);
        assert_eq!(shown(&notices, false), Some("Message 2"));
    }

    #[test]
    fn a_low_battery_is_mentioned_once() {
        let device = |battery: f32, charging: bool| {
            let icon = openvrx_assets::IconRequest { driver: None, key: None, kind: openvrx_assets::IconKind::LeftController, state: openvrx_assets::IconState::Ready, named: Vec::new(), own: None };
            vec![Device {
                id: 3,
                role: Role::Left,
                model: String::new(),
                serial: String::new(),
                connected: true,
                tracked: true,
                battery: Some(battery),
                charging,
                can_power_off: false,
                ipd: None,
                icon,
            }]
        };
        let mut batteries = Batteries::default();
        assert!(batteries.check(&device(0.5, false)).is_empty());
        assert_eq!(batteries.check(&device(0.15, false)).len(), 1);
        assert!(batteries.check(&device(0.17, false)).is_empty() && batteries.check(&device(0.14, false)).is_empty());
        assert!(batteries.check(&device(0.04, false))[0].1.contains("almost empty"));
        assert!(batteries.check(&device(0.04, true)).is_empty());
        assert_eq!(batteries.check(&device(0.1, false)).len(), 1, "it was charged in between");
    }
}
