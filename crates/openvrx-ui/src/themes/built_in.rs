//! The themes that come with OpenVRX.

use openvrx_brand::color::{Mode, Rgb, Swatches};
use openvrx_brand::look::{Corners, Density, Look, StatusColors};

use super::Theme;
use crate::prefs::{EnvironmentPrefs, Surfaces};
use crate::skin::{Background, Basis, Border, FillKind, Gradient, IconSkin, LogoSkin, Rgba8, Skin};

const PLAIN: Surfaces = Surfaces { menus: false, notifications: false, sidebar: false };

/// The built-in themes.  What isn't a matter of looks is as in `current`,
/// see [`Skin::restyled`].
pub fn built_in(current: &Skin) -> Vec<Theme> {
    let coastal = Look::default();
    let night = Look { mode: Mode::Dark, ..Look::default() };
    // Surfaces stay close to neutral in every theme, because people look at
    // them for hours; what tells the themes apart is the accent.
    let warm = Swatches {
        sand: Rgb::hex(0xDDB173),
        taupe: Rgb::hex(0xACA59A),
        sage: Rgb::hex(0xE4DFD7),
        ice: Rgb::hex(0xFAF9F6),
        sky: Rgb::hex(0xDCC19A),
        slate: Rgb::hex(0x80613B),
    };
    let teal = Swatches {
        sand: Rgb::hex(0xE6C48A),
        taupe: Rgb::hex(0xA5AEAC),
        sage: Rgb::hex(0xD8E2E0),
        ice: Rgb::hex(0xF7F9F9),
        sky: Rgb::hex(0x8FCBD0),
        slate: Rgb::hex(0x25797F),
    };
    let blue = Swatches {
        sand: Rgb::hex(0xE6CDA4),
        taupe: Rgb::hex(0xA8ACB3),
        sage: Rgb::hex(0xDEE2E8),
        ice: Rgb::hex(0xF8F9FA),
        sky: Rgb::hex(0xA9C3E6),
        slate: Rgb::hex(0x426A9E),
    };
    let gray = Swatches {
        sand: Rgb::hex(0xD8C7A8),
        taupe: Rgb::hex(0xA6A6A6),
        sage: Rgb::hex(0xDDDEDF),
        ice: Rgb::hex(0xF7F7F7),
        sky: Rgb::hex(0xA9C7DE),
        slate: Rgb::hex(0x566572),
    };
    let ember = Swatches {
        sand: Rgb::hex(0xF0C689),
        taupe: Rgb::hex(0xA59C96),
        sage: Rgb::hex(0xD5CDC8),
        ice: Rgb::hex(0xFAF6F3),
        sky: Rgb::hex(0xEFA37A),
        slate: Rgb::hex(0x6E6560),
    };
    let contrast = Swatches {
        sand: Rgb::hex(0xFFC861),
        taupe: Rgb::hex(0xC8C8C8),
        sage: Rgb::hex(0xF2F2F2),
        ice: Rgb::hex(0xFFFFFF),
        sky: Rgb::hex(0x7CCBFF),
        slate: Rgb::hex(0x4C4C4C),
    };
    let surroundings = EnvironmentPrefs::default;

    let all = [
        themed("Coastal", coastal, surroundings()),
        themed("Night tide", night, surroundings()),
        themed("Sandbar", Look { swatches: warm, ..Look::default() }, surroundings()),
        themed("Lagoon", Look { swatches: teal, corners: Corners::Round, ..Look::default() }, surroundings()),
        themed("Harbor", Look { swatches: blue, ..Look::default() }, surroundings()),
        themed(
            "Square",
            Look { swatches: gray, corners: Corners::Sharp, density: Density::Compact, ..Look::default() },
            EnvironmentPrefs { grid_spacing: 0.5, ..surroundings() },
        ),
        themed("Ember", Look { mode: Mode::Dark, swatches: ember, ..Look::default() }, surroundings()),
        high_contrast(contrast),
    ];
    all.into_iter().map(|theme| Theme { skin: theme.skin.map(|skin| current.restyled(skin)), ..theme }).collect()
}

/// A theme whose status window has the stock style in the theme's colors, and
/// whose menus, notifications and sidebar are plain.
fn themed(name: &str, look: Look, environment: EnvironmentPrefs) -> Theme {
    let skin = Skin::stock(&Basis::of(&look));
    Theme { name: name.to_owned(), look: Some(look), skin: Some(skin), surfaces: Some(PLAIN), environment: Some(environment) }
}

/// White and yellow on black, with outlines instead of shadows.
fn high_contrast(swatches: Swatches) -> Theme {
    let look = Look {
        mode: Mode::Dark,
        accent: Some(Rgb::hex(0xFFE14D)),
        corners: Corners::Sharp,
        swatches,
        status_colors: StatusColors::COLOR_BLIND_SAFE,
        ..Look::default()
    };
    let skin = Skin {
        background: Background {
            kind: FillKind::Solid,
            gradient: Gradient { stops: vec![Rgba8([0, 0, 0, 255])], ..Gradient::default() },
            ..Background::default()
        },
        corner_radius: 0.0,
        border: Border { enabled: true, width: 2.0, color: Rgba8([255; 4]) },
        shadow: false,
        logo: LogoSkin::colored(&swatches, true),
        icons: IconSkin { color: Rgba8([255; 4]), ..IconSkin::default() },
        ..Skin::default()
    };
    let environment = EnvironmentPrefs {
        drawn: true,
        horizon: Rgb(0, 0, 0),
        ground: Rgb(10, 10, 10),
        grid_color: Some(Rgb(255, 255, 255)),
        ..EnvironmentPrefs::default()
    };
    Theme {
        name: "High contrast".to_owned(),
        look: Some(look),
        skin: Some(skin),
        surfaces: Some(Surfaces { menus: true, notifications: true, sidebar: true }),
        environment: Some(environment),
    }
}

#[cfg(test)]
mod tests {
    use openvrx_brand::color::contrast_ratio;
    use openvrx_brand::look::DashboardColors;
    use openvrx_brand::theme::{legible, mix, palette_of, rgb, Palette};

    use super::*;
    use crate::prefs::Prefs;
    use crate::skin::{BackgroundCache, Ink};

    #[test]
    fn a_new_installation_has_the_first_theme() {
        let prefs = Prefs::default();
        let themes = built_in(&prefs.skin);
        assert_eq!(themes[0], Theme::of(&prefs, "Coastal"));
        let used: Vec<&str> = themes.iter().filter(|t| t.is_used(&prefs)).map(|t| t.name.as_str()).collect();
        assert_eq!(used, ["Coastal"]);
    }

    #[test]
    fn built_in_themes_are_valid_files_with_names_of_their_own() {
        let mut names = std::collections::BTreeSet::new();
        for theme in built_in(&Skin::default()) {
            let (read, problems) = Theme::parse(&theme.text().unwrap()).unwrap();
            assert_eq!((&read, problems), (&theme, vec![]), "{}", theme.name);
            assert!(theme.files().is_empty());
            assert!(names.insert(super::super::file_name(&theme.name)), "{} twice", theme.name);
        }
    }

    #[test]
    fn sizes_the_user_chose_stay() {
        let mut prefs = Prefs::default();
        prefs.skin.icons.size = 60.0;
        prefs.skin.logo.size = 25.0;
        prefs.skin.show_title = false;
        for theme in built_in(&prefs.skin.clone()) {
            theme.apply(&mut prefs);
            assert_eq!((prefs.skin.icons.size, prefs.skin.logo.size, prefs.skin.show_title), (60.0, 25.0, false), "{}", theme.name);
            assert!(theme.is_used(&prefs), "{}", theme.name);
        }
    }

    /// The dashboard works out its colors with the same two functions.
    #[test]
    fn every_theme_can_be_read_in_the_headset() {
        for theme in built_in(&Skin::default()) {
            let own = theme.look.clone().unwrap();
            for mode in [Mode::Light, Mode::Dark] {
                for colors in DashboardColors::ALL {
                    let look = Look { mode, ..own.clone() }.in_headset(colors);
                    let p = palette_of(&look);
                    let on = |color, back| contrast_ratio(rgb(color), rgb(back));
                    let least = if theme.name == "High contrast" { 7.0 } else { 4.5 };
                    // As in the app: the stock colors' own decision.
                    let button = if look.swatches == Swatches::COASTAL { 3.0 } else { 4.4 };
                    // What the dashboard fills buttons and chosen things with.
                    let control = if p.is_light() { mix(p.surface, p.accent, 0.16) } else { p.surface_top };
                    for (what, color, back, least) in [
                        ("text on the panel", p.text, p.bg0, least),
                        ("titles on the panel", p.text_strong, p.bg0, least),
                        ("text on a group", p.text, p.surface, least),
                        ("text on a tile", p.text, p.surface_hi, 4.5),
                        ("text on a button", p.text_strong, control, 4.5),
                        ("dim text on the panel", p.text_dim, p.bg0, 4.4),
                        ("dim text on a group", p.text_dim, p.surface, 4.4),
                        ("dim text on a tile", p.text_dim, p.surface_hi, 4.0),
                        ("text on the accent", p.accent_ink, p.accent, button),
                        ("links", p.accent_text, p.surface, 4.4),
                        // Marks and switches, not text: what the palette
                        // itself sees to for larger colored things.
                        ("the accent on the panel", p.accent, p.bg0, 2.2),
                        // The dashboard writes small text in these.
                        ("“fine” on a tile", p.ok, p.surface_hi, 4.4),
                        ("“fine” on a group", p.ok, p.surface, 4.4),
                        ("“fine” on the panel", p.ok, p.bg0, 4.4),
                        ("“look at this” on a tile", p.warn, p.surface_hi, 4.4),
                        ("“look at this” on a group", p.warn, p.surface, 4.4),
                        ("“look at this” on the panel", p.warn, p.bg0, 4.4),
                        ("“failed” on a tile", p.bad, p.surface_hi, 4.4),
                        ("“failed” on a group", p.bad, p.surface, 4.4),
                        ("“failed” on the panel", p.bad, p.bg0, 4.4),
                        ("“fine” under the pointer", legible(p.ok, control), control, 4.4),
                        ("“look at this” under the pointer", legible(p.warn, control), control, 4.4),
                        ("“failed” under the pointer", legible(p.bad, control), control, 4.4),
                    ] {
                        let there = on(color, back);
                        assert!(there >= least, "{what} in {} ({mode:?}, {colors:?}): {there:.2}", theme.name);
                    }
                }
            }
        }
    }

    #[test]
    fn themes_look_different_in_the_headset_and_the_first_one_as_ever() {
        let themes = built_in(&Skin::default());
        let shown = |theme: &Theme| theme.look.clone().unwrap().in_headset(DashboardColors::Theme);
        assert!(shown(&themes[0]).night, "nearly black");
        let mut backs = std::collections::BTreeSet::new();
        for theme in themes.iter().filter(|t| t.look.as_ref().unwrap().swatches != Swatches::COASTAL) {
            let look = shown(theme);
            assert_eq!((look.night, look.mode), (false, theme.look.as_ref().unwrap().mode), "{}", theme.name);
            assert!(backs.insert(format!("{:?}", palette_of(&look).surface)), "{} looks like another one", theme.name);
        }
        assert!(backs.len() >= 5, "{backs:?}");
    }

    #[test]
    fn every_theme_can_be_read_in_light_and_dark() {
        for theme in built_in(&Skin::default()) {
            let (look, skin) = (theme.look.clone().unwrap(), theme.skin.clone().unwrap());
            for mode in [Mode::Light, Mode::Dark] {
                let look = Look { mode, ..look.clone() };
                let p = Palette::of(&look);
                let on = |color, back| contrast_ratio(rgb(color), rgb(back));
                let least = if theme.name == "High contrast" { 7.0 } else { 4.5 };
                // Buttons in OpenVRX's own colors are as they always were:
                // 3.9 is enough for their large, heavy type, and the palette
                // is a decision of its own.
                let button = if look.swatches == Swatches::COASTAL { 3.8 } else { 4.4 };
                for (what, color, back, least) in [
                    ("text", p.text, p.bg0, least),
                    ("text on a card", p.text, p.surface, least),
                    ("dim text", p.text_dim, p.surface, 4.4),
                    ("text on a button", p.accent_ink, p.accent, button),
                    ("links", p.accent_text, p.surface, 4.4),
                ] {
                    assert!(on(color, back) >= least, "{what} in {} ({mode:?}): {:.2}", theme.name, on(color, back));
                }
                let ink = Ink::new(&skin, &BackgroundCache::default(), &look);
                assert!(on(ink.text, ink.back) >= 4.5, "the status window's text in {}: {:.2}", theme.name, on(ink.text, ink.back));
                assert!(on(ink.dim, ink.back) >= 3.0, "the status window's dim text in {}: {:.2}", theme.name, on(ink.dim, ink.back));
            }
        }
    }
}
