//! What the lines and the card say in every state, and that their buttons do
//! what they say.

use super::*;
use crate::app::Page;
use crate::pages::find::tests::{place_of, Shown};

fn newer(version: &str) -> Option<Newer> {
    Some(Newer { version: Version::parse(version).unwrap(), size: 56_901_632 })
}

#[test]
fn a_check_is_told_with_its_age() {
    let now = SystemTime::now();
    let ago = |seconds| super::ago(now - Duration::from_secs(seconds), now);
    for (seconds, text) in [
        (0, "just now"),
        (59, "just now"),
        (60, "1 minute ago"),
        (300, "5 minutes ago"),
        (3599, "59 minutes ago"),
        (3600, "1 hour ago"),
        (86_399, "23 hours ago"),
        (86_400, "1 day ago"),
        (400_000, "4 days ago"),
    ] {
        assert_eq!(ago(seconds), text, "{seconds}");
    }
    assert_eq!(super::ago(now + Duration::from_secs(50), now), "just now", "the clock was set back");
}

#[test]
fn every_state_has_a_line_and_a_button_that_fits() {
    let now = SystemTime::now();
    let line = |newer, checked, activity| line(&View { newer, checked, activity }, false, None, now);
    let known = newer("0.9.0");
    let checked = Some(now - Duration::from_secs(300));
    for (state, title, detail, offer) in [
        (line(None, None, Activity::Nothing), format!("OpenVRX {OWN}"), "Not checked for a newer version yet".to_owned(), Offer::Check),
        (line(None, checked, Activity::Nothing), "OpenVRX is up to date".into(), "Checked 5 minutes ago".into(), Offer::Check),
        (line(None, checked, Activity::Checking), "Looking for a newer version".into(), format!("You have {OWN}"), Offer::Nothing),
        (
            line(None, checked, Activity::CheckFailed(Problem::Unreachable)),
            "Couldn't look for a newer version".into(),
            "GitHub can't be reached. Is this PC online?".into(),
            Offer::Check,
        ),
        (
            line(known, checked, Activity::Nothing),
            "OpenVRX 0.9.0 is available".into(),
            format!("You have {OWN}. OpenVRX closes and starts again"),
            Offer::Update,
        ),
        (
            line(known, checked, Activity::CheckFailed(Problem::Unreachable)),
            "OpenVRX 0.9.0 is available".into(),
            format!("You have {OWN}. OpenVRX closes and starts again"),
            Offer::Update,
        ),
        (
            line(known, checked, Activity::Downloading { done: 13 << 20, total: 56_901_632 }),
            "Downloading OpenVRX 0.9.0".into(),
            "13.0 of 54.3 MB".into(),
            Offer::Cancel,
        ),
        (line(None, None, Activity::Downloading { done: 0, total: 0 }), "Downloading the update".into(), "Asking GitHub for it.".into(), Offer::Cancel),
        (line(known, checked, Activity::Starting), "Installing OpenVRX 0.9.0".into(), "OpenVRX closes and starts again".into(), Offer::Nothing),
        (
            line(known, checked, Activity::UpdateFailed(Problem::CutOff)),
            "The update didn't work".into(),
            "The download was cut off.".into(),
            Offer::TryAgain,
        ),
    ] {
        assert_eq!(state, (title, detail, offer));
    }
}

/// The Settings window at a page, a few frames after it was opened.
fn shown(name: &str, page: Page) -> Shown {
    let mut shown = Shown::new(name);
    shown.size = egui::vec2(1300.0, 1000.0);
    shown.window.page = page;
    (0..5).for_each(|_| _ = shown.frame(Vec::new(), |_, _| {}));
    shown
}

/// Where a text stands on the page, not in the sidebar.
fn places(shown: &mut Shown, text: &str) -> Vec<egui::Rect> {
    let output = shown.frame(Vec::new(), |_, _| {});
    place_of(&output, text).into_iter().filter(|place| place.left() > 230.0).collect()
}

fn says(shown: &mut Shown, text: &str) -> bool {
    !places(shown, text).is_empty()
}

#[cfg(windows)]
#[test]
fn about_has_a_card_only_when_there_is_something_to_do() {
    let mut shown = shown("updates-card", Page::About);
    let says_all = |shown: &mut Shown, texts: &[&str]| texts.iter().for_each(|text| assert!(says(shown, text), "{text}"));
    says_all(&mut shown, &["Check for updates", "Not checked for a newer version yet", "Check now"]);
    shown.state.updates.view.checked = Some(SystemTime::now());
    says_all(&mut shown, &["Check for updates", "OpenVRX is up to date", "Checked just now"]);
    assert!(!says(&mut shown, "Update"));

    shown.state.updates.view.newer = newer("9.9.9");
    let has = format!("You have {OWN}");
    says_all(&mut shown, &["OpenVRX 9.9.9 is available", &has, "Update", "54.3 MB. OpenVRX closes and starts again.", "What's new", "Check for updates"]);
    assert!(!says(&mut shown, "OpenVRX is up to date") && !says(&mut shown, "This closes the game that is running."));
    // It is the first thing on the page, above the logo's card.
    assert!(places(&mut shown, "OpenVRX 9.9.9 is available")[0].bottom() < places(&mut shown, "Check for updates")[0].top());

    shown.state.updates.view.activity = Activity::Downloading { done: 13 << 20, total: 56_901_632 };
    says_all(&mut shown, &["Downloading OpenVRX 9.9.9", "13.0 of 54.3 MB", "Cancel"]);
    shown.state.updates.view.activity = Activity::Starting;
    says_all(&mut shown, &["Installing OpenVRX 9.9.9", "OpenVRX closes and starts again"]);
    assert!(!says(&mut shown, "Update") && !says(&mut shown, "Cancel"), "it is too late for either");
    shown.state.updates.view.activity = Activity::UpdateFailed(Problem::CutOff);
    says_all(&mut shown, &["The update to 9.9.9 didn't work", &format!("You still have {OWN}"), "The download was cut off.", "Try again", "Get it from the release's page"]);
}

/// Both pages with a button for the update, where there is one.  General has
/// all on one line.
fn both_pages() -> impl Iterator<Item = Page> {
    [Page::About, Page::General].into_iter().filter(|page| HERE || *page == Page::About)
}

#[test]
fn a_game_that_runs_is_mentioned_before_it_is_closed() {
    for page in both_pages() {
        let mut shown = shown("updates-game", page);
        shown.model.live.sessions = vec![openvrx_ipc::status::SessionSummary {
            session: 1,
            api: openvrx_ipc::session::AppApi::OpenVr,
            kind: openvrx_ipc::session::AppKind::Scene,
            name: "Sample game".into(),
            app_key: "sample.game".into(),
            pid: 1,
            state: openvrx_ipc::shared::SessionState::Focused,
            fps: 90.0,
            render_size: [0, 0],
        }];
        shown.model.room_status.set_up_by = Some(openvrx_room_setup::SetupPlace::Headset);
        shown.state.updates.view.newer = newer("9.9.9");
        let has = format!("You have {OWN}. OpenVRX closes and starts again.");
        let closes = "This closes the game that is running.";
        // It may also have been started during the download, or since an
        // update failed: that has closed nothing, but the button does.
        for (activity, before, warning) in [
            (Activity::Nothing, has.as_str(), closes),
            (Activity::Downloading { done: 13 << 20, total: 56_901_632 }, "13.0 of 54.3 MB.", closes),
            (Activity::Ready, "It is installed as soon as the room setup is done.", closes),
            (Activity::UpdateFailed(Problem::Unreachable), "GitHub can't be reached. Is this PC online?", "Trying again closes the game that is running."),
        ] {
            shown.state.updates.view.activity = activity;
            let text = if page == Page::General { format!("{before} {warning}") } else { warning.to_owned() };
            assert!(says(&mut shown, &text), "{page:?}: {text}");
        }
    }
}

#[test]
fn a_download_says_what_it_waits_for_and_can_be_canceled() {
    for page in both_pages() {
        let mut shown = shown("updates-waits", page);
        let (firmware, _end) = crate::windows::firmware::Firmware::updating();
        shown.state.tools.firmware = firmware;
        (shown.state.updates.view.newer, shown.state.updates.view.activity) = (newer("9.9.9"), Activity::Ready);
        for text in ["OpenVRX 9.9.9 was downloaded", "It is installed as soon as the firmware update is done.", "Cancel"] {
            assert!(says(&mut shown, text), "{page:?}: {text}");
        }
        shown.state.tools.firmware = Default::default();
        assert!(says(&mut shown, "Installing OpenVRX 9.9.9") && !says(&mut shown, "Cancel"), "{page:?}");
    }
}

#[test]
fn an_update_waits_for_whatever_it_would_ruin() {
    use crate::windows::{firmware::Firmware, pairing::Pairing};
    use openvrx_room_setup::{RoomSetup, Seen, SetupPlace, Wizard};

    let (mut state, mut model) = (PageState::default(), Model::default());
    assert_eq!(waits_for(&state, &model, 1.0), None);
    let room = Some("It is installed as soon as the room setup is done.");
    state.room.wizard = Some(Wizard::new(&RoomSetup::default()));
    assert_eq!(waits_for(&state, &model, 1.0), None, "the first page opens by itself");
    state.room.wizard.as_mut().unwrap().next(&Seen { headset: true, head: Some((glam::Vec3::Y, 0.0)), ..Seen::default() });
    assert_eq!(waits_for(&state, &model, 1.0), room);
    // Its window may have been closed for good, which ends nothing.
    assert_eq!((waits_for(&state, &model, 590.0), waits_for(&state, &model, 610.0)), (room, None));
    state.room.wizard = None;
    model.room_status.set_up_by = Some(SetupPlace::Headset);
    assert_eq!(waits_for(&state, &model, 1.0), room);
    model.room_status.set_up_by = None;
    // The headset says for how long the user can go on with one they left.
    model.room_status.left = true;
    assert_eq!(waits_for(&state, &model, 1.0), room);
    model.room_status.left = false;
    state.tools.pairing = Pairing::started(1.0);
    assert_eq!(waits_for(&state, &model, 2.0), Some("It is installed as soon as the pairing is over."));
    assert_eq!(waits_for(&state, &model, 20.0), None);
    state.tools.firmware = Firmware::updating().0;
    assert_eq!(waits_for(&state, &model, 20.0), Some("It is installed as soon as the firmware update is done."));
}

#[test]
fn the_switch_is_saved() {
    for page in [Page::About, Page::General] {
        let mut shown = shown("updates-switch", page);
        if !HERE {
            assert!(says(&mut shown, "Updates come with the package that OpenVRX was installed with"));
            continue;
        }
        for (choice, on) in [("Off", false), ("On", true)] {
            let line = places(&mut shown, "Check for updates")[0];
            let choices = places(&mut shown, choice);
            let off = |place: &egui::Rect| (place.center().y - line.center().y).abs();
            let beside = choices.iter().filter(|place| off(place) < 24.0 && place.left() > line.right());
            let button = beside.min_by(|a, b| off(a).total_cmp(&off(b))).unwrap();
            shown.actions.clear();
            shown.click(button.center());
            assert_eq!(shown.prefs.check_for_updates, on);
            assert!(shown.actions.iter().any(|action| matches!(action, AppAction::SavePrefs)));
        }
    }
}

/// The buttons, with an updater whose GitHub never answers.
#[cfg(windows)]
#[test]
fn the_buttons_do_what_they_say() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let folder = std::env::temp_dir().join(format!("openvrx-ui-test-updates-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("last.json"), r#"{"checked":1700000000,"version":"9.9.9","size":56901632}"#).unwrap();
    let program = folder.join("openvrx.exe");
    std::fs::write(&program, "the old version").unwrap();
    let address = Some(format!("http://{}/latest", silent.local_addr().unwrap()));
    for page in [Page::About, Page::General] {
        let mut shown = shown("updates-buttons", page);
        shown.prefs.check_for_updates = false;
        let options = openvrx_update::Options { program: program.clone(), folder: folder.clone(), address: address.clone(), automatic: false };
        shown.state.updates.start(Updater::start(options, || {}));
        for _ in 0..2 {
            // The first thing on the page that says so.
            let update = places(&mut shown, "Update")[0].center();
            shown.click(update);
            assert!(matches!(shown.state.updates.view.activity, Activity::Downloading { done: 0, .. }), "{:?}", shown.state.updates.view);
            let cancel = places(&mut shown, "Cancel")[0].center();
            shown.click(cancel);
            assert_eq!(shown.state.updates.view.activity, Activity::Nothing);
        }
        // Without a newer version the same place offers to look for one.
        shown.state.updates.view.newer = None;
        let check = places(&mut shown, "Check now")[0].center();
        shown.click(check);
        assert_eq!(shown.state.updates.view.activity, Activity::Checking);
    }
    let _ = openvrx_update::patiently(Duration::from_secs(5), || std::fs::remove_dir_all(&folder));
}
