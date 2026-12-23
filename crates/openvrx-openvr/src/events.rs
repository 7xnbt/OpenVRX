//! What happened, for programs that ask.
//!
//! The runtime publishes events for everybody in one ring.  A program reads
//! them with several methods: some give what concerns the program or
//! everybody, others what concerns one of its overlays.  So events are taken
//! from the ring into a queue per overlay and one for the rest, whichever
//! method is called.
//!
//! What concerns everybody is in all of these queues: many programs only ask
//! for the events of their overlay.
//!
//! Some events don't come from the runtime: buttons of controllers (made
//! here from what the old input methods return), and that the program should
//! quit.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;

use openvrx_client::RuntimeLink;
use openvrx_core::properties::id as prop;
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::events as kind;
use openvrx_ipc::shared::AppEvent;

use crate::handles;
use crate::interfaces::{input, notifications, overlay};
use crate::program::{lock, Program};
use crate::types::{class, ControllerState, Event, DEVICE_COUNT, NO_DEVICE};

/// `VREvent_ButtonPress`; the next ones are unpress, touch and untouch.
const BUTTON_PRESS: u32 = 200;
/// Most events kept in a queue.  Of a program that doesn't read them, the
/// oldest are lost.
const MOST: usize = 512;

/// Something that happened.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Happened {
    /// Order of everything that happened.
    order: u64,
    /// When, on the shared clock.
    pub at_ns: u64,
    /// `EVREventType`.
    pub kind: u32,
    /// The device it is about, or [`NO_DEVICE`].
    pub device: u32,
    /// Overlay of this program whose event it is; 0 for none.
    pub overlay: u32,
    /// `VREvent_Data_t`.
    pub data: [u64; 6],
    /// It is in the program's queue as well.
    copy: bool,
}

impl Happened {
    /// As the program gets it.
    pub fn event(&self, now_ns: u64) -> Event {
        Event {
            kind: self.kind,
            device: self.device,
            age: now_ns.saturating_sub(self.at_ns) as f32 / 1e9,
            data: self.data,
            ..Event::default()
        }
    }
}

/// Two numbers of four bytes as they lie in memory.
fn pair(low: u32, high: u32) -> u64 {
    u64::from(low) | u64::from(high) << 32
}

#[derive(Default)]
struct Queues {
    /// Newest event taken from the ring.
    cursor: u64,
    /// The program knows that it should quit.
    quitting: bool,
    /// Buttons of each controller when they were looked at last.
    buttons: HashMap<u32, ControllerState>,
    program: VecDeque<Happened>,
    /// The pointer on the program's overlays.
    pointing: Option<overlay::Pointing>,
    /// Notices that are gone since the last look.
    gone_notices: Vec<u32>,
    /// One for each overlay the program has.
    overlays: BTreeMap<u32, VecDeque<Happened>>,
}

fn push(queue: &mut VecDeque<Happened>, happened: Happened) {
    if queue.len() >= MOST {
        queue.pop_front();
    }
    queue.push_back(happened);
}

impl Queues {
    fn add(&mut self, happened: Happened) {
        match happened.overlay {
            0 => push(&mut self.program, happened),
            // The overlay may be gone already.
            overlay => {
                if let Some(queue) = self.overlays.get_mut(&overlay) {
                    push(queue, happened);
                }
            }
        }
    }

    /// Something that concerns everybody.
    fn add_for_all(&mut self, happened: Happened) {
        for queue in self.overlays.values_mut() {
            push(queue, Happened { copy: true, ..happened });
        }
        self.add(happened);
    }

    /// Something that didn't come from the runtime.
    fn own(&self, kind: u32, device: u32, overlay: u32, data: [u64; 6]) -> Happened {
        Happened { order: self.cursor, at_ns: shared_now_ns(), kind, device, overlay, data, copy: false }
    }
}

/// The events of a program.
pub struct Events {
    queues: Mutex<Queues>,
}

impl Events {
    /// Begin now.  Nothing tells a program of what happened before, and as
    /// with SteamVR that includes the devices that are there already.
    pub(crate) fn new(link: &RuntimeLink) -> Self {
        Self { queues: Mutex::new(Queues { cursor: link.newest_event(), ..Queues::default() }) }
    }

    /// The next event that isn't about one overlay of the program.
    pub fn next(&self, program: &Program) -> Option<Happened> {
        self.taken(program, |queues| queues.program.pop_front())
    }

    /// See what is new without taking any of it.
    pub fn look(&self, program: &Program) {
        self.taken(program, |_| ());
    }

    /// Take something of what is there.
    fn taken<T>(&self, program: &Program, take: impl FnOnce(&mut Queues) -> T) -> T {
        let mut queues = lock(&self.queues);
        let before = queues.pointing;
        refill(&mut queues, program);
        let pointing = Some(queues.pointing).filter(|pointing| *pointing != before);
        let gone = std::mem::take(&mut queues.gone_notices);
        let result = take(&mut queues);
        drop(queues);
        gone.into_iter().for_each(|notice| notifications::gone(program, notice));
        overlay::follow(program, pointing);
        result
    }

    /// The next event of one of the program's overlays.
    pub fn next_of_overlay(&self, program: &Program, overlay: u32) -> Option<Happened> {
        self.taken(program, |queues| queues.overlays.get_mut(&overlay)?.pop_front())
    }

    /// The next event, whatever it is about.
    pub fn next_of_all(&self, program: &Program) -> Option<Happened> {
        self.taken(program, |queues| {
            for queue in queues.overlays.values_mut() {
                // Those are in the program's queue.
                while queue.front().is_some_and(|happened| happened.copy) {
                    queue.pop_front();
                }
            }
            let every = std::iter::once(&mut queues.program).chain(queues.overlays.values_mut());
            every.filter(|queue| !queue.is_empty()).min_by_key(|queue| queue[0].order)?.pop_front()
        })
    }

    /// Tell the program something that only the library knows.  `overlay` is
    /// 0 unless it is about one.
    pub fn add(&self, kind: u32, device: u32, overlay: u32, data: [u64; 6]) {
        let mut queues = lock(&self.queues);
        let happened = queues.own(kind, device, overlay, data);
        queues.add(happened);
    }

    /// The program has a new overlay.  From now on there is a queue for it.
    pub fn watch_overlay(&self, overlay: u32) {
        lock(&self.queues).overlays.entry(overlay).or_default();
    }

    /// An overlay is gone, and with it what happened to it.
    pub fn forget_overlay(&self, overlay: u32) {
        let mut queues = lock(&self.queues);
        queues.overlays.remove(&overlay);
        queues.pointing.take_if(|pointing| pointing.overlay() == overlay);
    }
}

/// Take what is new from everywhere.
fn refill(queues: &mut Queues, program: &Program) {
    let session = program.session();
    let id = session.as_ref().map_or(0, |s| s.id());
    while let Some(event) = program.link().next_event(&mut queues.cursor, id) {
        if event.kind >= kind::OWN || event.kind == kind::QUIT {
            continue;
        }
        let happened = Happened {
            order: event.number,
            at_ns: event.at_ns,
            kind: event.kind,
            device: event.device,
            // An event for everybody is about somebody's overlay; one for
            // this program is for whoever looks after its overlay.
            overlay: if event.session == 0 { 0 } else { event.overlay },
            data: data_of(&event, program),
            copy: false,
        };
        if event.session == 0 {
            queues.add_for_all(happened);
        } else {
            queues.pointing = overlay::after(queues.pointing, &happened);
            if event.kind == kind::NOTICE_DESTROYED {
                queues.gone_notices.push(event.data[2]);
            }
            queues.add(happened);
        }
    }
    refill_buttons(queues, program);
    let quitting = session.map_or(!program.link().is_alive(), |s| s.should_quit());
    if is_news(&mut queues.quitting, quitting) {
        tracing::info!("the program is asked to quit");
        // `VREvent_Process_t`: the process, the one before, and whether it
        // is forced and the connection lost.
        let lost = u32::from(!program.link().is_alive()) << 8;
        let quit = queues.own(kind::QUIT, NO_DEVICE, 0, [pair(std::process::id(), 0), u64::from(lost), 0, 0, 0, 0]);
        queues.add_for_all(quit);
    }
}

/// Whether a program has to be told that it is to quit: once, and again when
/// that was taken back meanwhile, because the user didn't start the game
/// after all that it was to make room for.
fn is_news(told: &mut bool, quitting: bool) -> bool {
    !std::mem::replace(told, quitting) && quitting
}

/// Button events for programs that use the old input methods.
fn refill_buttons(queues: &mut Queues, program: &Program) {
    for device in 0..DEVICE_COUNT {
        if !matches!(program.class(device), class::HEADSET | class::CONTROLLER | class::TRACKER) {
            continue;
        }
        let Some(new) = input::old_state(program, device) else {
            queues.buttons.remove(&device);
            continue;
        };
        let old = queues.buttons.insert(device, new).unwrap_or_default();
        for (first, old, new) in [(BUTTON_PRESS, old.pressed, new.pressed), (BUTTON_PRESS + 2, old.touched, new.touched)] {
            for button in (0..64).filter(|b| (old ^ new) >> b & 1 != 0) {
                let released = u32::from(new >> button & 1 == 0);
                let happened = queues.own(first + released, device, 0, [button, 0, 0, 0, 0, 0]);
                queues.add(happened);
            }
        }
    }
}

/// The data of an event the way OpenVR lays it out, with this library's
/// handles.
fn data_of(event: &AppEvent, program: &Program) -> [u64; 6] {
    let word = |i: usize| event.data[i];
    let mut data = [0; 6];
    for (i, value) in data.iter_mut().take(4).enumerate() {
        *value = pair(word(2 * i), word(2 * i + 1));
    }
    match event.kind {
        // Container, number of the property.
        kind::PROPERTY_CHANGED => data[0] = handles::container(event.device),
        // Text, user value, overlay.
        kind::KEYBOARD_CLOSED..=kind::KEYBOARD_CLOSED_ANYWHERE => data[2] = handles::overlay(word(4)),
        // Universe before, universe now.
        kind::CHAPERONE_DATA_CHANGED..=kind::CHAPERONE_SETTINGS_CHANGED => {
            let universe = program.link().device(0).and_then(|d| d.properties.uint64(prop::CURRENT_UNIVERSE_ID)).unwrap_or(0);
            data[0] = universe;
            data[1] = universe;
        }
        // Positions and amounts of the pointer, and notices.
        kind::MOUSE_MOVE..=kind::MOUSE_BUTTON_UP | kind::SCROLL_DISCRETE | kind::SCROLL_SMOOTH | kind::NOTICE_DESTROYED => {}
        // Overlay, input source, memory block, pointer.
        _ if event.overlay != 0 => data = [handles::overlay(event.overlay), 0, 0, 0, 0, 0],
        _ => {}
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_told_to_quit_once_each_time() {
        let mut told = false;
        let news = [false, true, true, false, false, true, true].map(|quitting| is_news(&mut told, quitting));
        assert_eq!(news, [false, true, false, false, false, true, false]);
    }
}
