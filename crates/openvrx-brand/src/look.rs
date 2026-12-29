//! How an OpenVRX interface looks, as plain data.
//!
//! [`Look`] holds what a theme decides: light or dark, colors, corners,
//! spacing and the font.  [`Appearance`] adds what belongs to the person in
//! front of the screen: text size and reduced motion.  Neither needs a UI
//! toolkit, so every program that draws OpenVRX's interface can store them,
//! read them and hand them on; `theme::install_look` applies them to egui.
//!
//! The desktop app keeps both at the top level of its settings file, so
//! reading an [`Appearance`] from that file gives the look it has right now.
//! In TOML:
//!
//! ```toml
//! mode = "dark"
//! accent = "#D5615C"       # left out: from the swatches
//! corners = "round"        # sharp, soft, round
//! density = "compact"      # compact, normal, roomy
//! font = "default"         # or { family = "Verdana" }, { file = "C:\\My.ttf" }
//! reduce_motion = false
//! text_scale = 1.0
//!
//! [swatches]
//! slate = "#6D929B"
//!
//! [status_colors]
//! ok = "#4FA585"
//!
//! [role_colors]            # left out: from the swatches
//! left = "#8AA7BA"
//!
//! [elements.card]          # see `crate::elements`
//! corner = 4.0
//!
//! [icons.dash_power]       # see `crate::own_icon`
//! color = "#D5615C"
//! ```

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::color::{status, Mode, Rgb, Swatches};
use crate::elements::Elements;
use crate::own_icon::OwnIcons;

/// What a theme decides about an interface.  The default is the stock look.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// Light or dark.
    pub mode: Mode,
    /// Color of buttons, switches and selections; `None` takes it from the
    /// swatches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<Rgb>,
    /// How round corners are.
    pub corners: Corners,
    /// How much room there is between and in things.
    pub density: Density,
    /// The interface's font.
    pub font: FontChoice,
    /// The colors everything else is built from.
    pub swatches: Swatches,
    /// Colors of what is fine, needs attention or failed.
    pub status_colors: StatusColors,
    /// Colors that tell devices apart.
    pub role_colors: RoleColors,
    /// Single elements that differ from the rest of the look.
    #[serde(skip_serializing_if = "Elements::is_empty")]
    pub elements: Elements,
    /// Icons of buttons and pages that the user changed.
    #[serde(skip_serializing_if = "OwnIcons::is_empty")]
    pub icons: OwnIcons,
    /// Neutral near-black surfaces in place of the ones made from the
    /// swatches, while it is dark: for the dashboard in the headset, which
    /// lies over whatever a game draws.  Never part of a theme.
    #[serde(skip)]
    pub night: bool,
    /// Surfaces that show the swatches' hue clearly, where the app keeps them
    /// close to neutral: also for the dashboard, which people look at for
    /// moments and not for hours.  Never part of a theme.
    #[serde(skip)]
    pub hued: bool,
}

/// Which colors of the user's look the dashboard in the headset has.  What
/// each of them makes of a look is in `Look::in_headset`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DashboardColors {
    /// Those of the look, light or dark like it.  The stock colors are nearly
    /// black in the headset, which blinds nobody who comes out of a dark game.
    #[default]
    Theme,
    /// Nearly black, whatever the look.
    Black,
    /// Those of the look, dark.
    Dark,
    /// Those of the look, light.
    Light,
}

impl DashboardColors {
    /// Every choice, in the order to show them.
    pub const ALL: [DashboardColors; 4] = [DashboardColors::Theme, DashboardColors::Black, DashboardColors::Dark, DashboardColors::Light];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            DashboardColors::Theme => "Theme",
            DashboardColors::Black => "Black",
            DashboardColors::Dark => "Dark",
            DashboardColors::Light => "Light",
        }
    }

    /// What it means for a look with these swatches, for people.
    pub fn detail(self, swatches: &Swatches) -> &'static str {
        match self {
            // The words of the other themes would be wrong here: changing
            // between these changes little in the headset.
            DashboardColors::Theme if *swatches == Swatches::default() => "Nearly black; other themes have their own",
            DashboardColors::Theme => "Those of the theme you use",
            DashboardColors::Black => "Nearly black, with the theme's accent",
            DashboardColors::Dark => "The theme's, always dark",
            DashboardColors::Light => "The theme's, always light",
        }
    }
}

/// A [`Look`] with the settings that are the person's, not the theme's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// What the theme decides.  Its keys stand beside the others.
    #[serde(flatten)]
    pub look: Look,
    /// Turn off non-essential animation.
    pub reduce_motion: bool,
    /// Multiplier for every text size; 1.0 is the default size.
    pub text_scale: f32,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance { look: Look::default(), reduce_motion: false, text_scale: 1.0 }
    }
}

// ---------------------------------------------------------------------------
// Colors

/// Colors of a state.  Where they are shown they are darkened or lightened
/// until they stand out from the background.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusColors {
    /// Healthy.
    pub ok: Rgb,
    /// Needs attention.
    pub warn: Rgb,
    /// Failed.
    pub bad: Rgb,
    /// Informational.
    pub info: Rgb,
}

impl StatusColors {
    /// Green, amber, coral and blue, tuned to sit with the stock swatches.
    pub const STANDARD: StatusColors = StatusColors { ok: status::OK, warn: status::WARN, bad: status::BAD, info: status::INFO };

    /// Turquoise, yellow, dark red and violet: they differ in lightness as
    /// well as in hue, so people who can't tell red from green, or blue from
    /// yellow, can tell them apart.  The tests check that with a simulation.
    pub const COLOR_BLIND_SAFE: StatusColors =
        StatusColors { ok: Rgb::hex(0x62C8C8), warn: Rgb::hex(0xEEC834), bad: Rgb::hex(0xA0332A), info: Rgb::hex(0x5B4D99) };
}

impl Default for StatusColors {
    fn default() -> Self {
        StatusColors::STANDARD
    }
}

/// Colors that tell devices apart; `None` takes one from the swatches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleColors {
    /// The headset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headset: Option<Rgb>,
    /// The left hand's controller.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<Rgb>,
    /// The right hand's controller.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<Rgb>,
    /// Trackers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracker: Option<Rgb>,
    /// Base stations.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station: Option<Rgb>,
}

// ---------------------------------------------------------------------------
// Shape

/// How round corners are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Corners {
    /// Square everywhere.
    Sharp,
    /// The stock look.
    #[default]
    Soft,
    /// Much rounder; buttons become pills.
    Round,
}

impl Corners {
    /// Every choice, in the order to show them.
    pub const ALL: [Corners; 3] = [Corners::Sharp, Corners::Soft, Corners::Round];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            Corners::Sharp => "Sharp",
            Corners::Soft => "Soft",
            Corners::Round => "Round",
        }
    }

    /// Radius of a corner that the stock look draws with `soft` points.
    pub fn radius(self, soft: f32) -> f32 {
        match self {
            Corners::Sharp => 0.0,
            Corners::Soft => soft,
            Corners::Round => (soft * 1.7).round(),
        }
    }

    /// Radius for something `height` high whose ends are half circles in the
    /// stock look, such as a pill or a progress bar.
    pub fn pill(self, height: f32) -> f32 {
        match self {
            Corners::Sharp => 0.0,
            Corners::Soft | Corners::Round => height * 0.5,
        }
    }
}

/// How much room there is between and in things.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    /// More on the screen at once.
    Compact,
    /// The stock look.
    #[default]
    Normal,
    /// Larger things to aim at.
    Roomy,
}

impl Density {
    /// Every choice, in the order to show them.
    pub const ALL: [Density; 3] = [Density::Compact, Density::Normal, Density::Roomy];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            Density::Compact => "Compact",
            Density::Normal => "Normal",
            Density::Roomy => "Roomy",
        }
    }

    /// A distance between things that is `normal` points in the stock look.
    pub fn gap(self, normal: f32) -> f32 {
        match self {
            Density::Compact => (normal * 0.65).round(),
            Density::Normal => normal,
            Density::Roomy => (normal * 1.35).round(),
        }
    }

    /// Height of a button, a row or the like that is `normal` points high in
    /// the stock look.  It changes less than the gaps, because the text in it
    /// keeps its size.
    pub fn height(self, normal: f32) -> f32 {
        match self {
            Density::Compact => (normal * 0.88).round(),
            Density::Normal => normal,
            Density::Roomy => (normal * 1.15).round(),
        }
    }
}

// ---------------------------------------------------------------------------
// Font

/// The font of the interface.  Code, logs and the icons keep theirs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontChoice {
    /// The system's interface font.
    #[default]
    Default,
    /// A font family that is installed in Windows, by name.
    Family(String),
    /// A `.ttf`, `.otf` or `.ttc` file.
    File(PathBuf),
}

impl FontChoice {
    /// Name for people: the family, or the file's name.
    pub fn name(&self) -> String {
        match self {
            FontChoice::Default => "Default".to_owned(),
            FontChoice::Family(name) => name.clone(),
            FontChoice::File(path) => path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::own_icon::{IconPlace, OwnIcon, Shape};

    #[test]
    fn a_look_can_be_handed_over_as_text() {
        let look = Look {
            mode: Mode::Dark,
            accent: Some(Rgb(200, 30, 60)),
            corners: Corners::Sharp,
            density: Density::Roomy,
            font: FontChoice::Family("Verdana".into()),
            swatches: Swatches { slate: Rgb(1, 2, 3), ..Swatches::COASTAL },
            status_colors: StatusColors::COLOR_BLIND_SAFE,
            role_colors: RoleColors { left: Some(Rgb(9, 8, 7)), ..RoleColors::default() },
            elements: {
                let mut elements = Elements::default();
                elements.edit(crate::elements::Element::Card, |s| s.corner = Some(4.0));
                elements
            },
            icons: {
                let mut icons = OwnIcons::default();
                let picture = Some(PathBuf::from(r"D:\pictures\cat.png"));
                icons.set(IconPlace::DashPower, OwnIcon { picture, shape: Shape::Circle, recolor: true, color: Some(Rgb(4, 5, 6)), scale: 1.25 });
                icons.set(IconPlace::PageAbout, OwnIcon { scale: 0.75, ..OwnIcon::default() });
                icons
            },
            night: false,
            hued: false,
        };
        let appearance = Appearance { look: look.clone(), reduce_motion: true, text_scale: 1.2 };
        let text = toml::to_string_pretty(&appearance).expect("a look can be written");
        assert_eq!(toml::from_str::<Appearance>(&text).expect("and read"), appearance, "{text}");
        assert_eq!(toml::from_str::<Look>(&text).expect("also without the rest"), look, "{text}");

        for font in [FontChoice::Default, FontChoice::File(PathBuf::from(r"D:\fonts\My font.ttf"))] {
            let look = Look { font, ..Look::default() };
            let text = toml::to_string_pretty(&look).expect("a look can be written");
            assert_eq!(toml::from_str::<Look>(&text).expect("and read"), look, "{text}");
        }
    }

    #[test]
    fn what_a_file_leaves_out_is_the_stock_look() {
        assert_eq!(toml::from_str::<Appearance>("").expect("an empty file is a look"), Appearance::default());
        // As the desktop app's settings have it, between keys of its own.
        let text = "mode = \"dark\"\ntext_scale = 1.1\nzoom = 1.25\nskin = { opacity = 0.5 }\n[swatches]\nsky = \"#102030\"\n";
        let read = toml::from_str::<Appearance>(text).expect("other keys don't matter");
        assert_eq!((read.look.mode, read.look.swatches.sky, read.text_scale), (Mode::Dark, Rgb(0x10, 0x20, 0x30), 1.1));
        assert_eq!(read.look.swatches.sand, Swatches::COASTAL.sand);
        assert_eq!(read.look.status_colors, StatusColors::STANDARD);
    }

    #[test]
    fn the_stock_look_keeps_every_size() {
        for points in [2.0, 8.0, 14.0, 37.0] {
            assert_eq!(Corners::default().radius(points), points);
            assert_eq!(Density::default().gap(points), points);
            assert_eq!(Density::default().height(points), points);
        }
        assert_eq!(Corners::Sharp.radius(14.0) + Corners::Sharp.pill(22.0), 0.0);
        assert!(Corners::Round.radius(8.0) > 8.0);
        assert!(Density::Compact.height(34.0) < 34.0 && Density::Roomy.height(34.0) > 34.0);
    }
}
