//! Tests of the Personalize page: everything is found, notices changes and
//! resets them.

use super::*;
use openvrx_brand::color::{Mode, Rgb, Swatches};
use openvrx_brand::elements::Element;
use openvrx_brand::look::{Corners, Density, FontChoice, StatusColors};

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
        ("notifications corner", "Notifications"),
        ("export", "Your themes"),
        ("laser", "Dashboard in the headset"),
        ("tooltip", "Settings and controls"),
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
    prefs.notices.seconds = 12.0;
    prefs.notices.sound = crate::prefs::NoticeSound::All;
    prefs.environment.brightness = 0.6;
    prefs.environment.horizon = Rgb(1, 2, 3);
    prefs.environment.grid_spacing = 0.5;
    prefs.look.elements.edit(Element::Card, |s| s.corner = Some(3.0));
    prefs.look.elements.edit(Element::Toast, |s| s.size = Some(1.5));
    prefs.look.elements.edit(Element::DashBeam, |s| s.size = Some(1.5));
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
