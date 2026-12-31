//! Tests of the Personalize page: everything is found, notices changes and
//! resets them.

use super::*;
use openvrx_brand::color::{Mode, Rgb, Swatches};
use openvrx_brand::elements::Element;
use openvrx_brand::look::{Corners, Density, FontChoice, StatusColors};
use openvrx_brand::own_icon::{IconPlace, OwnIcon};

use crate::pages::find::tests::{place_of, Shown};

fn found(query: &str) -> Vec<&'static str> {
    GROUPS.iter().filter(|group| group.matches(&query.to_lowercase())).map(|group| group.title).collect()
}

#[test]
fn settings_are_found_by_what_people_call_them() {
    for (query, title) in [
        ("font", "Text"),
        ("Dark", "Light and dark"),
        ("color blind", "Status colors"),
        ("battery", "What it shows"),
        ("wallpaper", "Background"),
        ("colour", "Palette"),
        ("rounded", "Shape and spacing"),
        ("sound", "Sound"),
        ("panorama", "Scene"),
        ("scale surroundings", "Scene"),
        ("dome headset", "In the headset"),
        ("notifications corner", "Notifications"),
        ("export", "Your themes"),
        ("laser", "Dashboard in the headset"),
        ("tooltip", "Settings and controls"),
        ("power button picture", "Buttons and pages"),
    ] {
        assert!(found(query).contains(&title), "{query}: {:?}", found(query));
    }
    assert!(found("toaster").is_empty());
}

#[test]
fn every_section_has_groups() {
    for section in Section::ALL {
        assert!(GROUPS.iter().any(|group| group.section == section), "{section:?}");
    }
}

/// Preferences with something changed in every group.
fn changed() -> Prefs {
    let mut prefs = Prefs::default();
    let mut look = prefs.look.clone();
    look.mode = Mode::Dark;
    look.accent = Some(Rgb(200, 30, 90));
    look.swatches.slate = Rgb(60, 60, 120);
    look.status_colors = StatusColors::COLOR_BLIND_SAFE;
    look.role_colors.left = Some(Rgb(1, 2, 3));
    look.corners = Corners::Round;
    look.density = Density::Roomy;
    look.font = FontChoice::Family("Georgia".into());
    prefs.set_look(look);
    prefs.text_scale = 1.2;
    prefs.zoom = 1.25;
    prefs.status_layout.batteries = !prefs.status_layout.batteries;
    prefs.skin.background.gradient.stops = vec![crate::skin::Rgba8([1, 2, 3, 255])];
    prefs.skin.corner_radius = 3.0;
    prefs.skin.logo.size = 25.0;
    prefs.skin.icons.size = 60.0;
    let icon = openvrx_assets::tint::DeviceIcon { scale: Some(1.5), ..Default::default() };
    prefs.skin.icons.kinds.insert(openvrx_assets::IconKind::Headset, icon.clone());
    prefs.skin.icons.devices.insert("LHR-00000001".into(), icon);
    prefs.notices.seconds = 12.0;
    prefs.notices.sound = crate::prefs::NoticeSound::All;
    prefs.environment.brightness = 0.6;
    prefs.environment.dome = openvrx_config::DomeConfig { enabled: true, size: 9.0, camera_height: 1.2 };
    prefs.environment.horizon = Rgb(1, 2, 3);
    prefs.environment.grid_spacing = 0.5;
    prefs.look.elements.edit(Element::Card, |s| s.corner = Some(3.0));
    prefs.look.elements.edit(Element::Toast, |s| s.size = Some(1.5));
    prefs.look.elements.edit(Element::DashBeam, |s| s.size = Some(1.5));
    prefs.look.icons.set(IconPlace::DashPower, OwnIcon { scale: 1.2, ..OwnIcon::default() });
    prefs
}

#[test]
fn every_group_notices_changes_and_resets_them() {
    assert!(GROUPS.iter().all(|group| !group.is_changed(&Prefs::default())));
    let mut prefs = changed();
    for group in GROUPS {
        let Some(reset) = group.reset else { continue };
        assert!(group.is_changed(&prefs), "{} doesn't notice a change", group.title);
        reset(&mut prefs);
        assert!(!group.is_changed(&prefs), "{} isn't reset", group.title);
    }
    assert_eq!(prefs, Prefs::default(), "together the groups reset everything");
    assert_eq!(prefs.look.swatches, Swatches::COASTAL);
}

#[test]
fn the_hint_about_the_colors_of_device_icons_leads_to_them() {
    let mut shown = Shown::new("personalize-hint");
    shown.size = egui::vec2(1300.0, 3000.0);
    shown.window.page = crate::app::Page::Personalize;
    let mut finds = |section, text: &str| {
        shown.state.personalize.go(section);
        let output = (0..5).map(|_| shown.frame(Vec::new(), |_, _| {})).last().unwrap();
        assert!(!place_of(&output, text).is_empty(), "{text}");
    };
    let icons = GROUPS.iter().find(|group| group.title == "All device icons").unwrap();
    let place = format!("{} → {} → By device", icons.section.label(), icons.title);
    finds(Section::Colors, &format!("The device icons can have these colors too: {place}."));
    finds(icons.section, icons.title);
    finds(icons.section, "By device");
}

#[test]
fn resetting_everything_leaves_other_settings_alone() {
    let mut prefs = Prefs { start_minimized: true, advanced: true, ..changed() };
    prefs.personalize_like(&Prefs::default());
    assert_eq!(prefs, Prefs { start_minimized: true, advanced: true, ..Prefs::default() });
}

#[test]
fn a_search_that_finds_one_element_opens_it() {
    for (query, element) in [("main button", Element::ButtonPrimary), ("laser ray", Element::DashBeam), ("toast popup", Element::Toast)] {
        let mut state = State::default();
        state.search(query);
        assert_eq!(state.elements.open, Some(element), "{query}");
    }
    let mut state = State::default();
    state.search("button");
    assert_eq!(state.elements.open, None, "more than one is found");
}

#[test]
fn the_picture_chosen_last_for_an_icon_counts_and_the_page_waits_for_it() {
    use editors::Pick;
    let ctx = egui::Context::default();
    let delay = |state: &State| {
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| editors::keep_awake(ui, state));
        });
        output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    };
    let mut state = State::default();
    // egui's first frames ask for more by themselves.
    for _ in 0..3 {
        delay(&state);
    }
    let soon = std::time::Duration::from_millis(100);
    assert!(delay(&state) > soon);
    let (slow, first) = std::sync::mpsc::channel();
    let (_quick, second) = std::sync::mpsc::channel();
    editors::wait_for(&mut state, Pick::ButtonIcon(IconPlace::DashRoom), first);
    editors::wait_for(&mut state, Pick::ButtonIcon(IconPlace::DashRoom), second);
    assert!(slow.send(Ok("C:/icons/large.png".into())).is_err(), "nobody waits for the first one any more");
    let (_other, third) = std::sync::mpsc::channel();
    editors::wait_for(&mut state, Pick::ButtonIcon(IconPlace::PageRoom), third);
    assert_eq!(state.importing.len(), 2, "another icon has a picture of its own");
    assert!(delay(&state) <= soon, "the window doesn't sleep until the mouse moves");
}
