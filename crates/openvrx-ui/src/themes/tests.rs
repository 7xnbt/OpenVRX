//! Tests of the module above.

use openvrx_brand::color::{Mode, Rgb, Swatches};
use openvrx_brand::elements::{Element, Paint, Role};
use openvrx_brand::look::{Corners, Density};

use super::*;
use crate::prefs::AutoMode;
use crate::skin::{FillKind, IconSkin};

/// A folder that is removed at the end of the test.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("openvrx-themes-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // Files left in the temporary folder do no harm.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn local(name: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!("C:\\pictures\\{name}"))
    } else {
        PathBuf::from(format!("/pictures/{name}"))
    }
}

fn prefs() -> Prefs {
    let mut prefs = Prefs { surfaces: Surfaces { menus: false, ..Surfaces::default() }, ..Prefs::default() };
    prefs.look.accent = Some(Rgb(200, 30, 60));
    prefs.look.corners = Corners::Round;
    prefs.look.font = FontChoice::Family("Verdana".into());
    prefs.skin.corner_radius = 7.0;
    prefs.skin.background.kind = FillKind::Image;
    prefs.skin.background.image = Some(local("sea.jpg"));
    prefs.environment.horizon = Rgb(1, 2, 3);
    prefs.environment.panorama = Some(local("hall.jpg"));
    prefs.look.elements.edit(Element::ButtonPrimary, |s| s.corner = Some(2.0));
    prefs.look.elements.edit(Element::DashBeam, |s| s.accent = Some(Paint::role(Role::Warm)));
    prefs
}

#[test]
fn a_theme_holds_the_whole_look() {
    let prefs = prefs();
    let theme = Theme::of(&prefs, "Mine");
    let (read, problems) = Theme::parse(&theme.text().unwrap()).unwrap();
    assert_eq!((read, problems), (theme.clone(), vec![]));
    assert!(theme.is_used(&prefs) && !theme.is_used(&Prefs::default()));
    let mut other = Prefs::default();
    assert!(!theme.apply(&mut other));
    assert_eq!(other, prefs);
    assert_eq!(theme.files(), [local("sea.jpg"), local("hall.jpg")]);
}

#[test]
fn a_theme_leaves_everything_else_alone() {
    let theme = Theme::of(&prefs(), "Mine");
    let mut mine = Prefs { text_scale: 1.2, zoom: 1.5, status_graph: true, reduce_motion: true, ..Prefs::default() };
    mine.status_layout.title = "Attic".into();
    mine.notices.seconds = 9.0;
    mine.skin.always_on_top = true;
    mine.environment.enabled = false;
    let before = mine.clone();
    theme.apply(&mut mine);
    assert!(theme.is_used(&mine) && mine.skin.always_on_top && !mine.environment.enabled);
    let same = Prefs {
        look: before.look.clone(),
        skin: before.skin.clone(),
        surfaces: before.surfaces.clone(),
        environment: before.environment.clone(),
        ..mine
    };
    assert_eq!(same, before);
}

#[test]
fn a_theme_of_the_other_mode_ends_the_automatic_one() {
    let auto = |mode| Prefs {
        look: Look { mode, ..Look::default() },
        auto_mode: AutoMode { follow: Follow::Schedule, ..AutoMode::default() },
        ..Prefs::default()
    };
    let dark = Theme::of(&auto(Mode::Dark), "Dark");
    let (mut day, mut night) = (auto(Mode::Light), auto(Mode::Dark));
    assert!(dark.apply(&mut day) && day.auto_mode.follow == Follow::Off);
    assert!(!dark.apply(&mut night) && night.auto_mode.follow == Follow::Schedule);
}

#[test]
fn parts_that_are_missing_change_nothing() {
    let (theme, problems) = Theme::parse("openvrx_theme = 1\nname = \"Corners\"\n[look]\ncorners = \"sharp\"\nmode = \"dark\"\n").unwrap();
    assert_eq!((theme.skin.is_none(), theme.surfaces.is_none(), theme.environment.is_none(), problems.len()), (true, true, true, 0));
    let mut mine = Prefs::default();
    mine.environment.grid = false;
    theme.apply(&mut mine);
    assert!(theme.is_used(&mine) && !mine.environment.grid);
    assert_eq!(mine.skin, Skin::stock(&skin::Basis::of(&mine.look)), "the stock skin follows");
}

#[test]
fn themes_exported_by_earlier_versions_leave_the_menus_with_the_window() {
    let old = "openvrx_theme = 1\nname = \"Mine\"\n[skin]\ncorner_radius = 5.0\n[surfaces]\nmenus = false\nnotifications = false\nsidebar = true\n";
    let (theme, problems) = Theme::parse(old).unwrap();
    assert_eq!((&theme.surfaces, problems), (&Some(Surfaces { menus: true, notifications: false, sidebar: true }), vec![]));
    let mut mine = Prefs::default();
    theme.apply(&mut mine);
    assert!(mine.surfaces.menus && theme.is_used(&mine));
    // One saved with menus of their own brings them.
    let own = Theme::parse(&Theme::of(&prefs(), "Own").text().unwrap()).unwrap().0;
    own.apply(&mut mine);
    assert!(!mine.surfaces.menus);
}

#[test]
fn style_files_of_earlier_versions_change_the_status_window_only() {
    // As the first version wrote it, with one size changed by the user.
    let old = "openvrx_skin = 1\nname = \"Mine\"\n[skin]\ncorner_radius = 16.0\n\
        [skin.logo]\nsize = 26.0\n[skin.logo.visor]\nstops = [\"#6D929B\", \"#ACD1E9\"]\nangle = 35.0\n\
        [skin.icons]\nsize = 72.0\nspacing = 14.0\nbattery = true\nlabels = false\n";
    let (theme, problems) = Theme::parse(old).unwrap();
    let skin = Skin { icons: IconSkin { size: 72.0, ..IconSkin::default() }, ..Skin::default() };
    let expected = Theme { name: "Mine".into(), look: None, skin: Some(skin), surfaces: None, environment: None };
    assert_eq!((theme, problems), (expected, vec![]));
    // A later one keeps such sizes: they are the user's choice.
    let chosen = Skin { corner_radius: 16.0, icons: IconSkin { size: 56.0, ..IconSkin::default() }, ..Skin::default() };
    let text = format!(
        "openvrx_skin = 1\nname = \"New\"\n{}",
        toml::to_string_pretty(&Table::from_iter([("skin".to_owned(), Value::try_from(&chosen).unwrap())])).unwrap()
    );
    assert_eq!(Theme::parse(&text).unwrap().0.skin, Some(chosen));
}

#[test]
fn a_broken_theme_keeps_what_is_whole() {
    let theme = Theme::of(&prefs(), "Mine");
    let text = theme.text().unwrap().replace("corners = \"round\"", "corners = \"wavy\"").replace("[surfaces]", "[surfaces");
    let (read, problems) = Theme::parse(&text).unwrap();
    let look = Look { corners: Corners::Soft, ..theme.look.clone().unwrap() };
    assert_eq!(read, Theme { look: Some(look), surfaces: None, ..theme });
    assert!(problems.len() == 2 && problems.iter().any(|p| p.starts_with("look.corners: ")), "{problems:?}");
}

#[test]
fn other_files_are_refused() {
    let folder = Folder::new("refused");
    for (text, why) in [
        ("", "is not an OpenVRX theme"),
        ("[package]\nname = \"x\"\n", "is not an OpenVRX theme"),
        ("\u{0}\u{1}PNG\r\n\u{1a}", "is not an OpenVRX theme"),
        ("openvrx_theme = 2\n[look]\n", "newer version"),
        ("openvrx_theme = \"1\"\n[look]\n", "is not an OpenVRX theme"),
        ("openvrx_theme = 1\nname = \"Nothing\"\n", "has no look in it"),
    ] {
        let path = folder.0.join("other.toml");
        std::fs::write(&path, text).unwrap();
        let error = Theme::load(&path).expect_err(text);
        assert!(error.contains(why) && error.contains("other.toml"), "{error}");
    }
    let path = folder.0.join("large.toml");
    std::fs::write(&path, format!("openvrx_theme = 1\n[look]\n#{}", "x".repeat(MAX_FILE as usize))).unwrap();
    assert!(Theme::load(&path).unwrap_err().contains("too large"));
    assert!(Theme::load(&folder.0.join("missing.toml")).unwrap_err().contains("could not read"));
}

#[test]
fn files_on_the_network_are_not_opened_for_a_theme() {
    // To Linux, two slashes at the beginning are one.
    let share = if cfg!(windows) { "//server/share/a.jpg" } else { "smb://server/share/a.jpg" };
    for path in ["\\\\server\\share\\a.jpg", share, "\\\\?\\UNC\\server\\share\\a.jpg", "\\\\.\\pipe\\a", "a.jpg", "..\\a.jpg"] {
        let mut prefs = prefs();
        prefs.skin.background.image = Some(path.into());
        prefs.environment.panorama = Some(path.into());
        prefs.look.font = FontChoice::File(path.into());
        let (theme, problems) = Theme::parse(&Theme::of(&prefs, "Trap").text().unwrap()).unwrap();
        assert_eq!(theme.files(), Vec::<&Path>::new(), "{path}");
        assert_eq!(problems.len(), 3, "{path}: {problems:?}");
    }
    assert!(is_local(&local("a.jpg")));
}

#[test]
fn the_library_saves_renames_and_deletes() {
    let folder = Folder::new("library");
    let mut library = Library::open(folder.0.join("themes"));
    assert!(library.themes.is_empty() && library.problems.is_empty());
    let mut theme = Theme::of(&prefs(), "Zebra");
    library.save(&theme).unwrap();
    library.save(&Theme { name: "apple".into(), ..theme.clone() }).unwrap();
    let names = |library: &Library| library.themes.iter().map(|s| s.theme.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&library), ["apple", "Zebra"]);

    // Saved again under its name, whatever the case: the same file.
    theme.look.as_mut().unwrap().density = Density::Compact;
    library.save(&Theme { name: "ZEBRA".into(), ..theme.clone() }).unwrap();
    assert_eq!(names(&library), ["apple", "ZEBRA"]);
    assert_eq!(library.find("zebra").unwrap().theme.look, theme.look);

    let zebra = library.find("zebra").unwrap().path.clone();
    assert!(library.rename(&zebra, "Apple").unwrap_err().contains("already"));
    library.rename(&zebra, "Sea: blue/green?").unwrap();
    assert_eq!(names(&library), ["apple", "Sea: blue/green?"]);
    let sea = library.find("sea: blue/green?").unwrap().path.clone();
    assert_eq!(sea.file_name().unwrap(), "sea-blue-green.toml");
    assert!(!zebra.exists());
    // Only the case: the file stays.
    library.rename(&sea, "SEA: blue/green?").unwrap();
    assert_eq!(library.find("sea: blue/green?").unwrap().path, sea);

    library.delete(&sea).unwrap();
    assert_eq!(names(&library), ["apple"]);
    assert!(library.delete(&sea).is_err());
}

#[test]
fn imported_themes_get_a_name_of_their_own() {
    let folder = Folder::new("import");
    let mut library = Library::open(folder.0.join("themes"));
    let file = folder.0.join("download.toml");
    let long = "x".repeat(MAX_NAME);
    Theme::of(&prefs(), &long).save(&file).unwrap();
    let names: Vec<String> = (0..3).map(|_| library.import(&file).unwrap().0.name).collect();
    assert_eq!(names[0], long);
    assert!(names[1].ends_with("x 2") && names[2].ends_with("x 3") && names.iter().all(|n| n.len() == MAX_NAME));
    assert_eq!(library.themes.len(), 3);

    // Files put into the folder by hand show up; broken ones are named.
    std::fs::write(folder.0.join("themes").join("broken.toml"), "hello").unwrap();
    std::fs::copy(&file, folder.0.join("themes").join("by hand.TOML")).unwrap();
    library.seen = None;
    library.refresh();
    assert_eq!((library.themes.len(), library.problems.len()), (4, 1));
    assert!(library.problems[0].contains("broken.toml"));
}

#[test]
fn names_become_file_names_windows_accepts() {
    for (name, file) in [
        ("Night tide", "night-tide.toml"),
        ("  Ça va?  ", "ça-va.toml"),
        ("../../evil", "evil.toml"),
        ("CON", "con-theme.toml"),
        ("com1", "com1-theme.toml"),
        ("comet", "comet.toml"),
        ("***", "theme.toml"),
    ] {
        assert_eq!(file_name(name), file);
    }
    assert_eq!(clean_name(" a\nb\u{7}\t "), "ab");
    assert_eq!(clean_name("\n"), "My theme");
}

#[test]
fn swatches_of_a_theme_reach_the_palette() {
    let swatches = Swatches { slate: Rgb(90, 20, 20), ..Swatches::COASTAL };
    let theme = Theme { name: "Red".into(), look: Some(Look { swatches, ..Look::default() }), skin: None, surfaces: None, environment: None };
    let mut prefs = Prefs::default();
    theme.apply(&mut prefs);
    assert_eq!(openvrx_brand::theme::Palette::of(&prefs.look).swatches, swatches);
    assert_eq!(prefs.skin.icons.color, skin::Rgba8::rgb(swatches.slate));
}

#[test]
fn an_element_that_cannot_be_read_costs_only_itself() {
    let theme = Theme::of(&prefs(), "Mine");
    let text = theme.text().unwrap();
    assert!(text.contains("[look.elements.dash_beam]"), "{text}");
    let (read, problems) = Theme::parse(&text.replace("accent = \"warm\"", "accent = \"glowing\"")).unwrap();
    let elements = &read.look.as_ref().unwrap().elements;
    assert!(elements.get(Element::DashBeam).is_stock());
    assert_eq!(elements.get(Element::ButtonPrimary).corner, Some(2.0));
    assert!(problems.len() == 1 && problems[0].starts_with("look.elements.dash_beam.accent"), "{problems:?}");
}

#[test]
fn a_theme_carries_icons_of_kinds_but_never_of_single_devices() {
    use openvrx_assets::tint::DeviceIcon;
    use openvrx_assets::IconKind;

    let icon = |file: &str| DeviceIcon { picture: Some(file.into()), ..Default::default() };
    let mut prefs = Prefs::default();
    prefs.skin.icons.kinds.insert(IconKind::Headset, icon("C:/icons/one.png"));
    prefs.skin.icons.devices.insert("LHR-00000001".into(), icon("C:/icons/two.png"));
    let theme = Theme::of(&prefs, "Mine");
    assert!(!theme.text().unwrap().contains("LHR-"), "serial numbers aren't for others");
    assert!(theme.is_used(&prefs));
    assert!(theme.files().contains(&std::path::Path::new("C:/icons/one.png")));

    // Somebody else's devices keep their icons.
    let mut other = Prefs::default();
    other.skin.icons.devices.insert("LHR-00000002".into(), icon("C:/icons/three.png"));
    theme.apply(&mut other);
    assert_eq!(other.skin.icons.kinds, prefs.skin.icons.kinds);
    assert_eq!(other.skin.icons.devices.keys().collect::<Vec<_>>(), ["LHR-00000002"]);
    assert!(theme.is_used(&other));

    // A theme without icons leaves the user's alone, ours included.
    let plain = Theme::of(&Prefs::default(), "Plain");
    plain.apply(&mut other);
    assert!(plain.is_used(&other));
    for built_in in built_in(&other.skin) {
        built_in.apply(&mut other);
        assert_eq!((other.skin.icons.kinds.len(), other.skin.icons.devices.len()), (1, 1), "{}", built_in.name);
    }
}

#[test]
fn a_theme_carries_the_icons_of_buttons_and_pages() {
    use openvrx_brand::own_icon::{IconPlace, OwnIcon};

    let icon = |file: &str| OwnIcon { picture: Some(local(file)), scale: 1.25, ..OwnIcon::default() };
    let mut prefs = Prefs::default();
    prefs.look.icons.set(IconPlace::DashPower, icon("power.png"));
    prefs.look.icons.set(IconPlace::PageAbout, OwnIcon { color: Some(Rgb(1, 2, 3)), ..OwnIcon::default() });
    let theme = Theme::of(&prefs, "Mine");
    assert_eq!(Theme::parse(&theme.text().unwrap()).unwrap(), (theme.clone(), vec![]));
    assert_eq!(theme.files(), [local("power.png")]);
    let mut other = Prefs::default();
    other.look.icons.set(IconPlace::DashRoom, icon("room.png"));
    assert!(!theme.is_used(&other));
    theme.apply(&mut other);
    assert!(theme.is_used(&other));
    assert_eq!(other.look.icons, prefs.look.icons, "its icons replace those that were there");

    // Those without icons leave the user's alone, ours included.
    for plain in built_in(&other.skin).into_iter().chain([Theme::of(&Prefs::default(), "Plain")]) {
        plain.apply(&mut other);
        assert_eq!(other.look.icons, prefs.look.icons, "{}", plain.name);
        assert!(plain.is_used(&other), "{}", plain.name);
    }

    // One value that can't be read, and a picture on another PC.
    let text = theme.text().unwrap().replace("scale = 1.25", "scale = \"large\"");
    let (read, problems) = Theme::parse(&text).unwrap();
    assert_eq!(read.look.unwrap().icons.get(IconPlace::DashPower), Some(&OwnIcon { scale: 1.0, ..icon("power.png") }));
    assert!(problems.len() == 1 && problems[0].starts_with("look.icons.dash_power.scale"), "{problems:?}");
    prefs.look.icons.set(IconPlace::DashPower, OwnIcon { picture: Some("\\\\server\\share\\a.png".into()), ..icon("") });
    let (read, problems) = Theme::parse(&Theme::of(&prefs, "Trap").text().unwrap()).unwrap();
    assert_eq!((read.files(), problems.len()), (Vec::<&Path>::new(), 1), "{problems:?}");
    assert_eq!(read.look.unwrap().icons.get(IconPlace::DashPower), Some(&OwnIcon { scale: 1.25, ..OwnIcon::default() }));
}

#[test]
#[cfg(windows)]
fn icons_on_other_computers_arent_used() {
    let text = "openvrx_theme = 1\nname = \"x\"\n[skin.icons.kinds.headset]\npicture = '\\\\server\\share\\a.png'\nscale = 1.5\n";
    let (theme, problems) = Theme::parse(text).unwrap();
    let icon = &theme.skin.unwrap().icons.kinds[&openvrx_assets::IconKind::Headset];
    assert_eq!((icon.picture.as_ref(), icon.scale), (None, Some(1.5)));
    assert_eq!(problems.len(), 1, "{problems:?}");
}
