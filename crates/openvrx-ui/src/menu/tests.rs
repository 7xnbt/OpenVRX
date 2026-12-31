//! Tests of the menus.

use openvrx_brand::theme::ThemeOptions;

use super::*;
use crate::app::{RuntimeView, WindowKind};
use crate::model::test_device;
use crate::skin::{Border, FillKind, Rgba8};
use openvrx_core::device::DeviceClass;
use openvrx_core::DeviceSnapshot;

fn devices() -> Vec<DeviceSnapshot> {
    let classes = [
        DeviceClass::HeadMountedDisplay,
        DeviceClass::Controller,
        DeviceClass::GenericTracker,
        DeviceClass::TrackingReference,
        DeviceClass::Accessory,
    ];
    classes.into_iter().enumerate().map(|(i, class)| test_device(i as u32, class)).collect()
}

fn env(view: RuntimeView, devices: &[DeviceSnapshot]) -> MenuEnv<'_> {
    static PREFS: std::sync::LazyLock<Prefs> = std::sync::LazyLock::new(Prefs::default);
    MenuEnv { view, connected: view == RuntimeView::Running, devices, dashboard: false, prefs: &PREFS }
}

/// A context with the app's fonts.
fn context() -> egui::Context {
    let ctx = egui::Context::default();
    openvrx_brand::theme::install(&ctx, &ThemeOptions::default());
    let _ = ctx.run(egui::RawInput::default(), |_| {});
    ctx
}

#[test]
fn the_main_menu_has_steamvrs_height_and_explains_itself() {
    let ctx = context();
    let devices = devices();
    for view in [RuntimeView::Running, RuntimeView::Starting, RuntimeView::Stopping, RuntimeView::Stopped] {
        let env = env(view, &devices);
        let main = main_menu(&env);
        // SteamVR's menu is 385 high; OpenVRX has the headset's camera instead
        // of its media player row.
        assert_eq!(box_size(&ctx, &main).y, 385.0);
        let subs = main.iter().filter_map(|e| if let Entry::Sub { items, .. } = e { Some(items) } else { None });
        let menus: Vec<Vec<Entry>> = devices.iter().map(|d| device_menu(&env, d.descriptor.id.0)).collect();
        for entry in main.iter().chain(subs.flatten()).chain(menus.iter().flatten()) {
            assert_ne!(entry.why(), Some(""), "{} is greyed out without a reason", entry.label());
        }
    }
    // A device that went away has no menu.
    assert!(device_menu(&env(RuntimeView::Running, &devices), 99).is_empty());
}

/// What the box of a menu is painted of, from below, without its shadow.
fn boxes(prefs: &Prefs) -> Vec<egui::epaint::RectShape> {
    let mut background = BackgroundCache::default();
    let output = context().run(egui::RawInput::default(), |ctx| {
        let paper = Paper::new(ctx, prefs, Element::Menu, &mut background, 0.0);
        paper.paint(&ctx.layer_painter(egui::LayerId::background()), &mut background, Rect::from_min_size(Pos2::ZERO, vec2(210.0, 385.0)));
    });
    let boxes = output.shapes.into_iter().filter_map(|shape| if let egui::Shape::Rect(rect) = shape.shape { Some(rect) } else { None });
    boxes.filter(|rect| rect.blur_width == 0.0).collect()
}

#[test]
fn menus_have_the_windows_background_unless_that_is_switched_off() {
    let mut prefs = Prefs::default();
    prefs.skin.background.kind = FillKind::Solid;
    prefs.skin.background.gradient.stops = vec![Rgba8([12, 80, 40, 255])];
    let has = |prefs: &Prefs, color| boxes(prefs).iter().any(|rect| rect.fill == color);
    assert!(has(&prefs, Color32::from_rgb(12, 80, 40)));
    // A gradient is painted as one.
    prefs.skin.background.kind = FillKind::Linear;
    assert!(boxes(&prefs).iter().any(|rect| rect.brush.is_some()));
    prefs.surfaces.menus = false;
    let plain = boxes(&prefs);
    assert!(plain.iter().all(|rect| rect.brush.is_none()) && plain[0].fill == openvrx_brand::theme::palette().surface_top);
}

#[test]
fn the_windows_corners_and_border_are_made_to_fit_a_menu() {
    let mut prefs = Prefs::default();
    prefs.skin.border = Border { enabled: true, width: 6.0, color: Rgba8([200, 0, 0, 255]) };
    for (round, fits) in [(0.0, 0), (5.0, 5), (30.0, 8)] {
        prefs.skin.corner_radius = round;
        let boxes = boxes(&prefs);
        assert!(boxes.iter().all(|rect| rect.corner_radius == CornerRadius::same(fits)), "{round}");
        let border = boxes.last().unwrap().stroke;
        assert_eq!((border.width, border.color), (2.0, Color32::from_rgb(200, 0, 0)));
    }
    // Over the window, whose background is the same, a line is always there.
    let lines = [Border { enabled: false, ..prefs.skin.border.clone() }, Border { color: prefs.skin.background.gradient.stops[0], ..prefs.skin.border.clone() }];
    for line in lines {
        prefs.skin.border = line;
        let border = boxes(&prefs).last().unwrap().stroke;
        assert!(border.width == BORDER && border.color.a() > 40, "{border:?}");
    }
}

#[test]
fn what_lies_behind_a_menu_doesnt_get_in_between_its_words() {
    let mut prefs = Prefs::default();
    prefs.skin.background.kind = FillKind::Solid;
    for (opacity, color) in [(1.0, [240, 240, 240, 255]), (0.2, [240, 240, 240, 255]), (0.9, [240, 240, 240, 30]), (1.0, [0, 0, 0, 0])] {
        prefs.skin.opacity = opacity;
        prefs.skin.background.gradient.stops = vec![Rgba8(color)];
        let through = boxes(&prefs).iter().fold(1.0, |through, rect| through * (1.0 - f32::from(rect.fill.a()) / 255.0));
        assert!(through <= 0.13, "{through} of it at {opacity} and {color:?}");
    }
}

#[test]
fn menus_stay_on_the_monitor_they_open_on() {
    let main = Rect::from_min_max(pos2(0.0, 0.0), pos2(2560.0, 1383.0));
    // A portrait monitor left of the main one, a bit higher.
    let side = Rect::from_min_max(pos2(-1080.0, -555.0), pos2(0.0, 1365.0));
    let subs = [(9, 190.0, vec2(195.0, 246.0)), (16, 330.0, vec2(190.0, 138.0))];
    for screen in [main, side] {
        for at in [screen.min, screen.center(), screen.max, screen.left_bottom(), screen.right_top()] {
            let place = Placement::new(Rect::from_pos(at), vec2(210.0, 385.0), &subs, Some(screen));
            for rect in std::iter::once(place.main).chain(place.subs.iter().map(|(_, rect)| *rect)) {
                assert!(screen.contains_rect(rect), "{at:?} on {screen:?}: {rect:?}");
                assert!(place.window().contains_rect(rect));
            }
            // The notes have room, too.
            let notes = place.window().shrink(SHADOW).x_range();
            assert!(screen.x_range().contains(notes.min) && screen.x_range().contains(notes.max), "{at:?} on {screen:?}: {notes:?}");
        }
    }
}

#[test]
fn menus_open_next_to_what_was_clicked() {
    let screen = Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(2560.0, 1383.0)));
    let size = vec2(210.0, 385.0);
    let subs = [(9, 190.0, vec2(195.0, 246.0))];
    let anchor = Rect::from_min_size(pos2(700.0, 300.0), vec2(1.0, 33.0));
    let place = Placement::new(anchor, size, &subs, screen);
    assert_eq!(place.main.min, anchor.left_bottom());
    // The submenu is level with its row, reaching over the menu's edge.
    assert_eq!(place.sub(9).unwrap().min, pos2(700.0 + 210.0 - OVERLAP, 333.0 + 190.0 - BORDER));
    // Near the bottom the menu opens upwards, and near the right edge the
    // submenus open on the left.
    let place = Placement::new(Rect::from_min_size(pos2(2300.0, 1200.0), vec2(1.0, 33.0)), size, &subs, screen);
    assert_eq!(place.main.left_bottom(), pos2(2300.0, 1200.0));
    assert_eq!(place.sub(9).unwrap().right(), 2300.0 + OVERLAP);
}

#[test]
fn submenus_follow_the_pointer_but_let_it_cut_the_corner() {
    let mut menu = OpenMenu::new(MenuKind::Main, Rect::ZERO);
    // Row 9 has a submenu, rows 10 and 11 don't.
    menu.point_at(9, true, true, 1.0);
    assert_eq!((menu.row, menu.sub), (Some(9), Some(9)));
    // Crossing row 10 on the way into the submenu keeps it open.
    menu.point_at(10, false, true, 1.5);
    assert_eq!((menu.row, menu.sub), (Some(10), Some(9)));
    menu.point_into_sub(2, true, 1.6);
    assert_eq!((menu.row, menu.sub, menu.sub_row), (Some(9), Some(9), Some(2)));
    // Staying on another row closes it, moving or not.
    menu.point_at(11, false, true, 2.0);
    menu.point_at(11, false, false, 2.0 + SUBMENU_DELAY);
    assert_eq!((menu.row, menu.sub, menu.sub_row), (Some(11), None, None));
}

#[test]
fn the_arrow_keys_reach_every_entry_that_does_something() {
    let ctx = context();
    let devices = devices();
    let entries = main_menu(&env(RuntimeView::Running, &devices));
    let mut menu = OpenMenu::new(MenuKind::Main, Rect::ZERO);
    let press = |menu: &mut OpenMenu, key: Key| {
        let events = vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }];
        let mut chosen = None;
        let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| chosen = menu.keyboard(ui, &entries).or(chosen.take()));
        });
        chosen
    };
    let usable: Vec<usize> = (0..entries.len()).filter(|i| entries[*i].usable()).collect();
    for i in usable.iter().chain([&usable[0]]) {
        press(&mut menu, Key::ArrowDown);
        assert_eq!(menu.row, Some(*i));
    }
    press(&mut menu, Key::ArrowUp);
    assert_eq!(menu.row.map(|i| entries[i].label()), Some("Quit"));
    assert!(matches!(press(&mut menu, Key::Enter), Some(AppAction::Exit)));

    // Into a submenu and out again.
    menu.row = entries.iter().position(|e| e.label() == "Help");
    assert!(press(&mut menu, Key::ArrowRight).is_none());
    assert_eq!((menu.sub, menu.sub_row), (menu.row, Some(0)));
    assert!(matches!(press(&mut menu, Key::Enter), Some(AppAction::Open(WindowKind::Guide))));
    press(&mut menu, Key::ArrowLeft);
    assert_eq!(menu.sub_row, None);
}

#[test]
fn the_menus_leave_out_the_media_player_and_overlay_viewer() {
    let devices = devices();
    let main = main_menu(&env(RuntimeView::Running, &devices));
    let subs = main.iter().filter_map(|e| if let Entry::Sub { items, .. } = e { Some(items) } else { None });
    for entry in main.iter().chain(subs.flatten()) {
        assert!(!["Media player", "Overlay viewer"].contains(&entry.label()), "{} is still in the menu", entry.label());
    }
}

#[test]
fn a_problem_can_be_reported_while_nothing_runs() {
    for view in [RuntimeView::Running, RuntimeView::Starting, RuntimeView::Stopping, RuntimeView::Stopped] {
        let main = main_menu(&env(view, &[]));
        let find = |list: &[Entry], label: &str| list.iter().any(|e| e.label() == label && e.usable());
        assert!(find(&main, "Create system report"), "{view:?}");
        let help = main.iter().find_map(|e| if let Entry::Sub { label: "Help", items, .. } = e { Some(items) } else { None });
        assert!(find(help.unwrap(), "Report a problem"), "{view:?}");
    }
}

#[test]
fn a_device_is_turned_off_only_when_its_driver_can_do_it() {
    let mut devices = devices();
    let turn_off = |devices: &[DeviceSnapshot], id: u32| {
        let env = env(RuntimeView::Running, devices);
        device_menu(&env, id).into_iter().find(|e| e.label().starts_with("Turn off"))
    };
    // The test devices' drivers say nothing about it.
    let entry = turn_off(&devices, 1).expect("controllers have the line");
    assert!(!entry.usable() && entry.why() == Some(openvrx_ipc::turn_off::CANT));
    devices[1].can_power_off = true;
    devices[2].can_power_off = true;
    let entry = turn_off(&devices, 1).unwrap();
    assert!(entry.usable() && entry.label() == "Turn off controller");
    assert!(turn_off(&devices, 2).unwrap().usable(), "trackers too");
    devices[1].connected = false;
    assert_eq!(turn_off(&devices, 1).unwrap().why(), Some("It is off."));
    // Never the headset or a base station.
    devices[0].can_power_off = true;
    devices[3].can_power_off = true;
    assert!(turn_off(&devices, 0).is_none() && turn_off(&devices, 3).is_none());
}
