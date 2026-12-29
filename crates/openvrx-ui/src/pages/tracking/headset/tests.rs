//! The card in every state, and against a runtime with made-up answers.

use std::sync::Arc;
use std::time::Instant;

use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};
use openvrx_ipc::headset_tracker::sample::{headset_tracker, headset_trackers};
use openvrx_ipc::server::{serve_at, ServerHub};
use openvrx_ipc::Endpoint;

use super::*;
use crate::sample::SampleRuntime;

/// The width of the page in the smallest Settings window.
const WIDTH: f32 = 520.0;

/// The card without a page around it.
struct Card {
    ctx: egui::Context,
    now: f64,
}

/// What was written, where, and whether it had to be cut.
#[derive(Debug)]
struct Written {
    text: String,
    place: Rect,
    is_cut: bool,
}

fn write_down(shape: &Shape, texts: &mut Vec<Written>) {
    match shape {
        Shape::Text(text) => {
            texts.push(Written { text: text.galley.text().to_owned(), place: text.visual_bounding_rect(), is_cut: text.galley.elided });
        }
        Shape::Vec(shapes) => shapes.iter().for_each(|shape| write_down(shape, texts)),
        _ => {}
    }
}

impl Card {
    fn new() -> Self {
        let ctx = egui::Context::default();
        openvrx_brand::theme::install_fonts(&ctx);
        Self { ctx, now: 1.0 }
    }

    /// Draw what the card has to say; returns what the user asked for and
    /// what was written.
    fn frame(&mut self, status: &HeadsetTrackerStatus, chosen: &mut Option<String>, events: Vec<Event>) -> (Option<ToolRequest>, Vec<Written>) {
        self.now += 0.1;
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, 900.0));
        let mut wanted = None;
        let output = self.ctx.run(RawInput { screen_rect: Some(screen), time: Some(self.now), events, ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let asked = match &status.state {
                    HeadsetTrackerState::Calibrating { progress, missing, .. } => calibrating(ui, status, *progress, missing),
                    _ => at_rest(ui, status, chosen),
                };
                // A frame may be laid out twice.
                wanted = wanted.take().or(asked);
            });
        });
        let mut texts = Vec::new();
        output.shapes.iter().for_each(|clipped| write_down(&clipped.shape, &mut texts));
        (wanted, texts)
    }

    fn texts(&mut self, status: &HeadsetTrackerStatus) -> Vec<Written> {
        self.frame(status, &mut None, Vec::new());
        self.frame(status, &mut None, Vec::new()).1
    }

    /// Click what is called so.  A switch has a place for each of its words.
    fn click(&mut self, status: &HeadsetTrackerStatus, chosen: &mut Option<String>, name: &str) -> Option<ToolRequest> {
        self.frame(status, chosen, Vec::new());
        let (_, texts) = self.frame(status, chosen, Vec::new());
        let place = texts.iter().rfind(|t| t.text == name).unwrap_or_else(|| panic!("there is no {name} in {texts:?}")).place;
        let at = place.center();
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.frame(status, chosen, vec![Event::PointerMoved(at)]);
        let pressed = self.frame(status, chosen, vec![button(true)]).0;
        pressed.or(self.frame(status, chosen, vec![button(false)]).0)
    }
}

#[test]
fn every_state_is_told_in_words_that_fit() {
    for (name, status) in headset_trackers() {
        let written = Card::new().texts(&status);
        assert!(written.iter().any(|t| t.text == status.words()), "{name}: {written:?}");
        for Written { text, place, is_cut } in &written {
            // Only a long name of a device is shortened, in the list.
            assert!(!is_cut || status.devices.iter().any(|device| *text == label(device)), "{name}: {text} doesn't fit");
            assert!(place.right() <= WIDTH && place.bottom() < 900.0, "{name}: {text} is at {place:?}");
        }
        let has = |words: &str| written.iter().any(|t| t.text.contains(words));
        for words in [status.problem.clone(), status.disagreement.map(|off| off.words())].into_iter().flatten() {
            assert!(has(&words), "{name}: {words}");
        }
        assert_eq!(has(WHAT_TO_CONNECT), name == "no-device", "{name}");
    }
}

#[test]
fn the_buttons_ask_for_what_they_say() {
    let mut chosen = None;
    let calibrate = |serial: &str| Some(ToolRequest::CalibrateHeadsetTracker { serial: serial.into() });
    let turn_on = |serial: &str| Some(ToolRequest::UseHeadsetTracker { on: true, serial: Some(serial.into()) });
    let new = headset_tracker("new");
    assert_eq!(Card::new().click(&new, &mut chosen, "On"), turn_on("LHR-00000001"));
    let mut card = Card::new();
    card.click(&new, &mut chosen, &label(&new.devices[0]));
    assert_eq!(card.click(&new, &mut chosen, &label(&new.devices[1])), None, "it is off");
    assert_eq!(chosen.as_deref(), Some("LHR-00000002"));
    assert_eq!(Card::new().click(&new, &mut chosen, "On"), turn_on("LHR-00000002"));
    chosen = None;
    // While it is on, another device is used at once.
    let (working, mut card) = (headset_tracker("working"), Card::new());
    card.click(&working, &mut chosen, &label(&working.devices[0]));
    assert_eq!(card.click(&working, &mut chosen, &label(&working.devices[1])), turn_on("LHR-00000002"));
    chosen = Some("LHR-00000003".into());
    assert_eq!(Card::new().click(&headset_tracker("off"), &mut chosen, "Calibrate again"), None, "that one is off");
    chosen = None;
    let mut click = |state: &str, name: &str| Card::new().click(&headset_tracker(state), &mut chosen, name);
    assert_eq!(click("calibrating", "Cancel"), Some(ToolRequest::CancelHeadsetTrackerCalibration));
    assert_eq!(click("working", "Off"), Some(ToolRequest::UseHeadsetTracker { on: false, serial: None }));
    assert_eq!(click("off", "On"), turn_on("LHR-00000001"));
    assert_eq!(click("working", "Calibrate again"), calibrate("LHR-00000001"));
    assert_eq!(click("working", "Forget"), Some(ToolRequest::ForgetHeadsetTrackerCalibration));
}

#[test]
fn only_what_is_possible_is_offered() {
    for (name, again, switch) in [("not-needed", false, false), ("other-driver", false, false), ("no-device", false, false), ("new", false, true), ("off", true, true)] {
        let written = Card::new().texts(&headset_tracker(name));
        let has = |words: &str| written.iter().any(|t| t.text == words);
        assert_eq!((has("Calibrate again"), has("Use it")), (again, switch), "{name}");
    }
}

#[test]
fn the_card_follows_the_runtime() {
    let name = format!("openvrx-ui-headset-tracker-{}", std::process::id());
    let address = if cfg!(windows) { Endpoint::NamedPipe(format!(r"\\.\pipe\{name}")) } else { Endpoint::Unix(std::env::temp_dir().join(name)) };
    let (end, ended) = tokio::sync::watch::channel(false);
    let hub = ServerHub::default();
    let (service, listen) = (Arc::new(SampleRuntime::new(true, None, hub.clone())), address.clone());
    let server = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(serve_at(listen, service, hub, ended)).unwrap();
    });
    let backend = Backend::start(egui::Context::default(), address);
    let mut tracker = HeadsetTracker::default();
    let begun = Instant::now();
    let until = |tracker: &mut HeadsetTracker, what: &str, is_so: fn(&HeadsetTracker) -> bool| {
        while !is_so(tracker) {
            assert!(begun.elapsed() < Duration::from_secs(20), "waited too long until {what}: {:?} {:?}", tracker.status, tracker.error);
            tracker.poll(&backend, true, begun.elapsed().as_secs_f64());
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    until(&mut tracker, "the devices are there", |t| t.status.as_ref().is_some_and(|s| !s.devices.is_empty()));
    tracker.act(&backend, ToolRequest::CalibrateHeadsetTracker { serial: "LHR-00000009".into() }, 0.0);
    until(&mut tracker, "it is refused", |t| t.refused.is_some());
    assert!(tracker.refused.as_ref().unwrap().contains("LHR-00000009"), "{:?}", tracker.refused);
    let then = tracker.refused_at;
    tracker.poll(&backend, true, then + REFUSAL_SHOWN - 0.1);
    assert!(tracker.refused.is_some());
    tracker.poll(&backend, true, then + REFUSAL_SHOWN + 0.1);
    assert_eq!(tracker.refused, None, "that was a while ago");
    tracker.act(&backend, ToolRequest::CalibrateHeadsetTracker { serial: "LHR-00000001".into() }, 0.0);
    assert_eq!(tracker.refused, None, "that was the time before");
    until(&mut tracker, "it calibrates", |t| t.status.as_ref().is_some_and(|s| s.title() == "Calibrating"));
    tracker.act(&backend, ToolRequest::CancelHeadsetTrackerCalibration, 0.0);
    until(&mut tracker, "it is given up", |t| t.status.as_ref().is_some_and(|s| s.title() == "Off"));
    // Without a runtime nothing is known.
    tracker.poll(&backend, false, begun.elapsed().as_secs_f64());
    assert!(tracker.status.is_none() && tracker.error.is_none());
    end.send_replace(true);
    drop(backend);
    server.join().unwrap();
}
