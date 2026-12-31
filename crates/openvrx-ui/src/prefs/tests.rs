//! Tests of the preferences: every setting survives a file, and broken
//! values cost only themselves.

use openvrx_brand::color::{Rgb, Swatches};
use openvrx_brand::elements::{Element, Elements, Paint, Role};
use openvrx_brand::look::{Corners, Density, FontChoice, RoleColors, StatusColors};
use openvrx_brand::own_icon::{IconPlace, OwnIcon, OwnIcons, Shape};

use super::*;

/// Preferences in which every setting of the look and of the window has
/// another value than its default.
fn changed() -> Prefs {
    Prefs {
        look: Look {
            mode: Mode::Dark,
            accent: Some(Rgb(1, 2, 3)),
            corners: Corners::Round,
            density: Density::Roomy,
            font: FontChoice::File("C:/fonts/mine.ttf".into()),
            swatches: Swatches { sand: Rgb(9, 8, 7), ..Swatches::COASTAL },
            status_colors: StatusColors::COLOR_BLIND_SAFE,
            role_colors: RoleColors { left: Some(Rgb(4, 5, 6)), ..RoleColors::default() },
            elements: elements(),
            icons: own_icons(),
            // Never saved: only the headset's dashboard has it.
            night: false,
            hued: false,
        },
        vr_view: VrViewPrefs { eyes: EyeMode::Spectator, open: true, hide_boundary: true, hide_bar: true, ..VrViewPrefs::default() },
        auto_mode: AutoMode { follow: Follow::Schedule, light_from: TimeOfDay::at(6, 15), dark_from: TimeOfDay::at(20, 45) },
        reduce_motion: true,
        text_scale: 1.2,
        zoom: 1.25,
        skin: Skin { corner_radius: 4.0, ..Skin::default() },
        surfaces: Surfaces { menus: false, notifications: true, sidebar: true },
        status_layout: StatusLayout {
            title: "Living room".into(),
            batteries: true,
            order: vec![DeviceKind::Trackers, DeviceKind::Headset, DeviceKind::Controllers, DeviceKind::BaseStations, DeviceKind::Other],
            hidden: vec![DeviceKind::BaseStations],
        },
        environment: EnvironmentPrefs {
            horizon: Rgb(11, 21, 31),
            ground: Rgb(12, 22, 32),
            grid_color: Some(Rgb(13, 23, 33)),
            grid_spacing: 0.5,
            brightness: 1.25,
            panorama: Some("C:/pictures/hall.jpg".into()),
            ..EnvironmentPrefs::default()
        },
        notices: Notices {
            level: NoticeLevel::Everything,
            place: NoticePlace::TopRight,
            seconds: 8.0,
            most: 5,
            sound: NoticeSound::Problems,
            sound_file: Some("C:/sounds/ding.wav".into()),
        },
        status_pos: Some([10.0, 20.0]),
        check_for_updates: false,
        windows: BTreeMap::from([("settings".into(), WindowPlace { pos: [10.0, 20.0], size: [900.0, 600.0] })]),
        ..Prefs::default()
    }
}

#[test]
fn every_setting_survives_saving_and_loading() {
    for prefs in [Prefs::default(), changed()] {
        let text = toml::to_string_pretty(&prefs).unwrap();
        assert_eq!(Prefs::parse(&text), (prefs, vec![]), "{text}");
    }
    let (partial, problems) = Prefs::parse("reduce_motion = true");
    assert_eq!((partial, problems), (Prefs { reduce_motion: true, ..Prefs::default() }, vec![]));
}

#[test]
fn other_programs_can_read_the_look_from_the_file() {
    let prefs = changed();
    let text = toml::to_string_pretty(&prefs).unwrap();
    assert_eq!(toml::from_str::<Appearance>(&text).unwrap(), prefs.appearance());
}

/// As version 0.1 wrote it before themes existed.
const OLD_FILE: &str = r##"mode = "dark"
reduce_motion = false
text_scale = 1.1
zoom = 1.0
start_runtime_on_launch = true
hardware = "simulated"
sim_profile = "index"
notifications = false
status_graph = true
last_category = "personalize"
status_pos = [100.0, 200.0]

[swatches]
sand = "#112233"
taupe = "#B7AFA3"
sage = "#C1DAD6"
ice = "#F5FAFA"
sky = "#ACD1E9"
slate = "#6D929B"

[skin]
corner_radius = 12.0
shadow = true
opacity = 1.0
show_title = true
always_on_top = false

[skin.background]
kind = "radial"
center = [0.2, 0.1]
fit = "cover"
dim = 0.25

[skin.icons]
size = 40.0
spacing = 13.0

[environment]
enabled = true
grid = false
time_of_day = 0.8

[windows.settings]
pos = [10.0, 20.0]
size = [800.0, 600.0]
"##;

#[test]
fn files_from_before_the_themes_keep_their_settings() {
    let (prefs, problems) = Prefs::parse(OLD_FILE);
    assert_eq!(problems, Vec::<String>::new());
    assert_eq!((prefs.look.mode, prefs.look.swatches.sand, prefs.text_scale), (Mode::Dark, Rgb(0x11, 0x22, 0x33), 1.1));
    assert_eq!((prefs.status_graph, prefs.status_pos), (true, Some([100.0, 200.0])));
    assert_eq!((prefs.skin.background.kind, prefs.skin.icons.size), (skin::FillKind::Radial, 40.0));
    // The time of day is no setting any more; the ground and horizon of the
    // surroundings are black unless chosen.
    assert_eq!((prefs.environment.grid, prefs.environment.horizon, prefs.environment.ground), (false, Rgb(0, 0, 0), Rgb(0, 0, 0)));
    assert_eq!(prefs.windows["settings"].size, [800.0, 600.0]);
    // Off meant: errors only.
    assert_eq!(prefs.notices, Notices { level: NoticeLevel::Errors, ..Notices::default() });
    // What is new has its default.
    let look = Look { mode: Mode::Dark, swatches: prefs.look.swatches, ..Look::default() };
    assert_eq!((prefs.look, prefs.status_layout, prefs.auto_mode), (look, StatusLayout::default(), AutoMode::default()));
    assert_eq!(prefs.vr_view, VrViewPrefs::default());
    assert!(prefs.check_for_updates, "nobody could turn it off yet");
    let (on, _) = Prefs::parse("notifications = true");
    assert_eq!(on, Prefs::default());
    // A newer choice wins over the old switch.
    let (both, _) = Prefs::parse("notifications = false\n[notices]\nlevel = \"warnings\"\n");
    assert_eq!(both.notices.level, NoticeLevel::Warnings);
}

#[test]
fn files_with_the_old_hardware_choice_still_load() {
    // The choice between simulated and real hardware is gone: the runtime
    // always uses what is plugged in.
    let old = "hardware = \"simulated\"\nsim_profile = \"index\"\nstatus_graph = true\n";
    let (prefs, problems) = Prefs::parse(old);
    assert_eq!((prefs, problems), (Prefs { status_graph: true, ..Prefs::default() }, vec![]));
    let (real, problems) = Prefs::parse("hardware = \"real\"\nsim_profile = \"generic\"\n");
    assert_eq!((real, problems), (Prefs::default(), vec![]));
    // Saved again, they are left out.
    let text = toml::to_string_pretty(&Prefs::parse(old).0).unwrap();
    assert!(!text.contains("hardware") && !text.contains("sim_profile"), "{text}");
}

#[test]
fn files_of_the_larger_window_open_at_the_new_sizes() {
    let old = "[skin.icons]\nsize = 56.0\nspacing = 14.0\nbattery = true\nlabels = false\n[windows.settings]\npos = [10.0, \
        20.0]\nsize = [1080.0, 720.0]\n";
    let (mut prefs, problems) = Prefs::parse(old);
    assert_eq!((&prefs, problems), (&Prefs::default(), vec![]));
    // Saved again, they are kept.
    prefs.windows.insert("settings".into(), WindowPlace { pos: [10.0, 20.0], size: [1080.0, 720.0] });
    assert_eq!(Prefs::parse(&toml::to_string_pretty(&prefs).unwrap()).0, prefs);
}

#[test]
fn menus_follow_the_window_until_somebody_switches_that_off() {
    // As the versions before wrote it, whose default was off.
    let old = "[surfaces]\nmenus = false\nnotifications = true\nsidebar = false\n";
    let (mut prefs, problems) = Prefs::parse(old);
    assert_eq!((&prefs.surfaces, problems), (&Surfaces { menus: true, notifications: true, sidebar: false }, vec![]));
    // Switched off now, it stays off.
    prefs.surfaces.menus = false;
    let text = toml::to_string_pretty(&prefs).unwrap();
    assert_eq!(Prefs::parse(&text), (prefs, vec![]), "{text}");
}

#[test]
fn the_status_window_follows_a_look_that_stands_alone() {
    let (prefs, problems) = Prefs::parse("mode = \"dark\"");
    assert!(problems.is_empty());
    assert_eq!(prefs.skin, Skin::stock(&Basis::of(&prefs.look)));
    assert_ne!(prefs.skin, Skin::default());
}

#[test]
fn a_broken_value_costs_only_itself() {
    let prefs = changed();
    let text = toml::to_string_pretty(&prefs).unwrap();
    // One broken value after another, in every part of the file.
    for (good, broken, fix) in [
        ("mode = \"dark\"", "mode = \"dusk\"", &(|p: &mut Prefs| p.look.mode = Mode::Light) as &dyn Fn(&mut Prefs)),
        ("accent = \"#010203\"", "accent = \"red\"", &|p| p.look.accent = None),
        ("corners = \"round\"", "corners = 3", &|p| p.look.corners = Corners::Soft),
        ("density = \"roomy\"", "density = \"huge\"", &|p| p.look.density = Density::Normal),
        ("sand = \"#090807\"", "sand = \"#0908\"", &|p| p.look.swatches.sand = Swatches::COASTAL.sand),
        ("left = \"#040506\"", "left = true", &|p| p.look.role_colors.left = None),
        ("follow = \"schedule\"", "follow = \"moon\"", &|p| p.auto_mode.follow = Follow::Off),
        ("dark_from = \"20:45\"", "dark_from = \"25:45\"", &|p| p.auto_mode.dark_from = AutoMode::default().dark_from),
        ("zoom = 1.25", "zoom = \"1.25\"", &|p| p.zoom = 1.0),
        ("sidebar = true", "sidebar = 1", &|p| p.surfaces.sidebar = false),
        ("batteries = true", "batteries = \"yes\"", &|p| p.status_layout.batteries = false),
        ("grid_spacing = 0.5", "grid_spacing = []", &|p| p.environment.grid_spacing = EnvironmentPrefs::default().grid_spacing),
        ("eyes = \"spectator\"", "eyes = \"third\"", &|p| p.vr_view.eyes = EyeMode::Both),
        ("place = \"top_right\"", "place = \"left\"", &|p| p.notices.place = NoticePlace::StatusWindow),
        ("most = 5", "most = -5", &|p| p.notices.most = 3),
        ("zoom = 1.25", "zoom = = 1.25", &|p| p.zoom = 1.0),
    ("corner = 4.0", "corner = \"wide\"", &|p| p.look.elements.set(Element::Card, Default::default())),
    ("size = 1.5", "size = [1.5]", &|p| p.look.elements.set(Element::DashBeam, Default::default())),
    ] {
        assert_eq!(text.matches(good).count(), 1, "{good} in {text}");
        let mut wanted = prefs.clone();
        fix(&mut wanted);
        let (read, problems) = Prefs::parse(&text.replace(good, broken));
        assert_eq!(read, wanted, "with {broken}");
        assert_eq!(problems.len(), 1, "with {broken}: {problems:?}");
    }
    // All at once: the rest still stands.
    let (read, problems) = Prefs::parse(
        "mode = 1\nzoom = 1.5\ntext_scale = \"x\"\n[skin]\ncorner_radius = \"wide\"\nopacity = 0.5\n[notices]\nmost = 2\nlevel = 0\n",
    );
    assert_eq!((read.zoom, read.skin.opacity, read.notices.most, problems.len()), (1.5, 0.5, 2, 4));
}

/// Single elements with a few of their settings changed.
fn elements() -> Elements {
    let mut elements = Elements::default();
    elements.edit(Element::Card, |s| s.corner = Some(4.0));
    elements.edit(Element::ButtonPrimary, |s| s.fill = Some(Paint::role(Role::Ok).with_opacity(0.5)));
    elements.edit(Element::DashBeam, |s| s.size = Some(1.5));
    elements
}

/// One of OpenVRX's own icons with everything changed.
fn own_icons() -> OwnIcons {
    let mut icons = OwnIcons::default();
    let picture = Some("C:/pictures/room.png".into());
    icons.set(IconPlace::DashRoom, OwnIcon { picture, shape: Shape::Circle, recolor: true, color: Some(Rgb(7, 8, 9)), scale: 1.25 });
    icons
}

#[test]
fn icons_of_buttons_are_brought_into_their_limits_one_by_one() {
    let (prefs, problems) = Prefs::parse("[icons.dash_room]\nscale = 90.0\n[icons.page_about]\nscale = 1.2\nshape = \"star\"\n");
    assert_eq!(prefs.look.icons.get(IconPlace::DashRoom).unwrap().scale, 1.5);
    assert_eq!(prefs.look.icons.get(IconPlace::PageAbout), Some(&OwnIcon { scale: 1.2, ..OwnIcon::default() }));
    assert!(problems.len() == 1 && problems[0].contains("icons.page_about.shape"), "{problems:?}");
}

#[test]
fn numbers_out_of_range_are_brought_back() {
    let (prefs, problems) = Prefs::parse("zoom = 9.0\ntext_scale = 0.0\n[skin]\ncorner_radius = 400.0\n[notices]\nseconds = 900\nmost = 90\n");
    assert_eq!((prefs.zoom, prefs.text_scale, prefs.skin.corner_radius), (2.0, 1.0, 40.0));
    assert_eq!((prefs.notices.seconds, prefs.notices.most), (30.0, 6));
    assert!(problems.is_empty());
}

#[test]
fn a_broken_file_is_kept_next_to_the_new_one() {
    let dir = std::env::temp_dir().join(format!("openvrx-prefs-{}", std::process::id()));
    let path = dir.join("ui.toml");
    let missing = Prefs::load_from(&path);
    assert!(missing.notice.is_none() && missing.save && missing.prefs == Prefs::default());

    let broken = "zoom = 1.5\nmode = \"dusk\"\nthis is no setting\n";
    write_atomic(&path, broken).unwrap();
    let loaded = Prefs::load_from(&path);
    assert_eq!(loaded.prefs, Prefs { zoom: 1.5, ..Prefs::default() });
    let notice = loaded.notice.expect("the user is told");
    assert!(notice.body.contains("mode: ") && notice.body.contains("line 3: ") && notice.body.contains("ui.toml.broken"), "{}", notice.body);
    loaded.prefs.save_to(&path).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("ui.toml.broken")).unwrap(), broken);
    let again = Prefs::load_from(&path);
    assert!(again.notice.is_none() && again.prefs == loaded.prefs);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "no temporary file is left");

    // A file that can't be read is never written over.
    let locked = Prefs::load_from(&dir);
    assert!(!locked.save && locked.notice.is_some_and(|n| n.tone == Tone::Bad));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_automatic_look_and_the_users_choice_dont_fight() {
    let mut prefs = Prefs { auto_mode: AutoMode { follow: Follow::Windows, ..AutoMode::default() }, ..Prefs::default() };
    assert!(prefs.follow_mode(Some(Mode::Dark), None));
    assert_eq!((prefs.look.mode, &prefs.skin), (Mode::Dark, &Skin::stock(&Basis::of(&prefs.look))));
    assert!(!prefs.follow_mode(Some(Mode::Dark), None), "nothing to change");
    prefs.choose_mode(Mode::Light);
    assert!(!prefs.follow_mode(Some(Mode::Dark), None));
    assert_eq!((prefs.look.mode, prefs.skin), (Mode::Light, Skin::default()));
}

#[test]
fn windows_stay_where_they_are_when_the_interface_grows() {
    let mut prefs = changed();
    prefs.move_windows(1.25);
    assert_eq!((prefs.status_pos, prefs.windows["settings"].pos), (Some([8.0, 16.0]), [8.0, 16.0]));
    assert_eq!(prefs.windows["settings"].size, [900.0, 600.0], "a size is for what is in it");
}

#[test]
fn a_summary_names_the_first_problems() {
    let problems: Vec<String> = ["a: bad", "b: worse.", "c", "d"].map(String::from).to_vec();
    assert_eq!(summary(&problems[..1]), "a: bad.");
    assert_eq!(summary(&problems[..2]), "a: bad; b: worse.");
    assert_eq!(summary(&problems[..3]), "a: bad; b: worse; and one more.");
    assert_eq!(summary(&problems), "a: bad; b: worse; and 2 more.");
}

#[test]
fn old_defaults_become_the_calmer_ones_and_choices_stay() {
    let old = |ground: &str, kind: &str| {
        format!(
            "[skin.background]\nkind = \"{kind}\"\n[skin.background.gradient]\nstops = [\"#F5FAFA\", \"#C1DAD6\"]\n\
             [environment]\ntime_of_day = 0.4\nhorizon = \"#F5FAFA\"\nground = \"{ground}\"\n"
        )
    };
    let (prefs, problems) = Prefs::parse(&old("#E8D0A9", "linear"));
    assert_eq!(problems, Vec::<String>::new());
    assert_eq!((prefs.environment.horizon, prefs.environment.ground), (Rgb(0, 0, 0), Rgb(0, 0, 0)));
    assert_eq!(prefs.skin.background, Skin::default().background);
    let (prefs, _) = Prefs::parse(&old("#102030", "radial"));
    assert_eq!(prefs.environment.ground, Rgb(0x10, 0x20, 0x30));
    assert_eq!(prefs.skin.background.kind, crate::skin::FillKind::Radial);
}
