//! Colors of elements: a theme's role or a fixed color, with an opacity.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::color::Rgb;

/// One of the colors a theme works out, by what it is for.  A [`Paint`] that
/// names one changes along with the theme and with light and dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// Window background.
    Background,
    /// Sidebars and title areas.
    Sidebar,
    /// Cards.
    Card,
    /// Raised things and hovered rows.
    Raised,
    /// Buttons, inputs and tracks.
    Control,
    /// Recessed wells.
    Well,
    /// Hairlines.
    Line,
    /// Borders of things that can be used.
    StrongLine,
    /// Body text.
    Text,
    /// Titles and values.
    StrongText,
    /// Secondary text.
    DimText,
    /// Tertiary text.
    FaintText,
    /// The accent.
    Accent,
    /// The accent where it is text.
    AccentText,
    /// Text on the accent.
    OnAccent,
    /// The soft accent of what is selected.
    SoftAccent,
    /// The warm second accent.
    Warm,
    /// Healthy.
    Ok,
    /// Needs attention.
    Warn,
    /// Failed.
    Bad,
    /// Informational.
    Info,
    /// The swatch "Sand".
    Sand,
    /// The swatch "Taupe".
    Taupe,
    /// The swatch "Sage".
    Sage,
    /// The swatch "Ice".
    Ice,
    /// The swatch "Sky".
    Sky,
    /// The swatch "Slate".
    Slate,
}

impl Role {
    /// Every role, in the order to offer them.
    pub const ALL: [Role; 27] = [
        Role::Background,
        Role::Sidebar,
        Role::Card,
        Role::Raised,
        Role::Control,
        Role::Well,
        Role::Line,
        Role::StrongLine,
        Role::Text,
        Role::StrongText,
        Role::DimText,
        Role::FaintText,
        Role::Accent,
        Role::AccentText,
        Role::OnAccent,
        Role::SoftAccent,
        Role::Warm,
        Role::Ok,
        Role::Warn,
        Role::Bad,
        Role::Info,
        Role::Sand,
        Role::Taupe,
        Role::Sage,
        Role::Ice,
        Role::Sky,
        Role::Slate,
    ];

    /// The word in files.
    pub fn key(self) -> &'static str {
        match self {
            Role::Background => "background",
            Role::Sidebar => "sidebar",
            Role::Card => "card",
            Role::Raised => "raised",
            Role::Control => "control",
            Role::Well => "well",
            Role::Line => "line",
            Role::StrongLine => "strong_line",
            Role::Text => "text",
            Role::StrongText => "strong_text",
            Role::DimText => "dim_text",
            Role::FaintText => "faint_text",
            Role::Accent => "accent",
            Role::AccentText => "accent_text",
            Role::OnAccent => "on_accent",
            Role::SoftAccent => "soft_accent",
            Role::Warm => "warm",
            Role::Ok => "ok",
            Role::Warn => "warn",
            Role::Bad => "bad",
            Role::Info => "info",
            Role::Sand => "sand",
            Role::Taupe => "taupe",
            Role::Sage => "sage",
            Role::Ice => "ice",
            Role::Sky => "sky",
            Role::Slate => "slate",
        }
    }

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            Role::Background => "Window background",
            Role::Sidebar => "Sidebar",
            Role::Card => "Card",
            Role::Raised => "Raised",
            Role::Control => "Control",
            Role::Well => "Well",
            Role::Line => "Line",
            Role::StrongLine => "Strong line",
            Role::Text => "Text",
            Role::StrongText => "Strong text",
            Role::DimText => "Dim text",
            Role::FaintText => "Faint text",
            Role::Accent => "Accent",
            Role::AccentText => "Accent text",
            Role::OnAccent => "Text on accent",
            Role::SoftAccent => "Soft accent",
            Role::Warm => "Warm accent",
            Role::Ok => "Fine",
            Role::Warn => "Attention",
            Role::Bad => "Failed",
            Role::Info => "Information",
            Role::Sand => "Sand",
            Role::Taupe => "Taupe",
            Role::Sage => "Sage",
            Role::Ice => "Ice",
            Role::Sky => "Sky",
            Role::Slate => "Slate",
        }
    }

    /// The role with this word in files.
    pub fn from_key(key: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|role| role.key() == key)
    }
}

/// Where the color of a [`Paint`] comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// This one, whatever the theme.
    Fixed(Rgb),
    /// One of the theme's.
    Role(Role),
}

/// A color of an element: a fixed one or one of the theme's, with an
/// opacity.  Written `"#RRGGBB"`, `"#RRGGBBAA"`, `"accent"` or `"accent 40%"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Paint {
    /// The color.
    pub source: Source,
    /// Opacity, 255 is opaque.
    pub alpha: u8,
}

impl Paint {
    /// A fixed, opaque color.
    pub const fn fixed(rgb: Rgb) -> Paint {
        Paint { source: Source::Fixed(rgb), alpha: 255 }
    }

    /// One of the theme's colors, opaque.
    pub const fn role(role: Role) -> Paint {
        Paint { source: Source::Role(role), alpha: 255 }
    }

    /// The same at an opacity from 0 to 1.
    pub fn with_opacity(self, opacity: f32) -> Paint {
        Paint { alpha: (opacity.clamp(0.0, 1.0) * 255.0).round() as u8, ..self }
    }

    /// Read one as it is written in files.
    pub fn parse(text: &str) -> Option<Paint> {
        let text = text.trim();
        if let Some(digits) = text.strip_prefix('#') {
            if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            return match digits.len() {
                6 => Rgb::parse_hex(digits).map(Paint::fixed),
                8 => {
                    let rgb = Rgb::parse_hex(&digits[..6])?;
                    let alpha = u8::from_str_radix(&digits[6..], 16).ok()?;
                    Some(Paint { source: Source::Fixed(rgb), alpha })
                }
                _ => None,
            };
        }
        let mut words = text.split_whitespace();
        let role = Role::from_key(&words.next()?.to_lowercase())?;
        let alpha = match words.next() {
            None => 255,
            Some(percent) => {
                let number: f32 = percent.strip_suffix('%')?.trim().parse().ok()?;
                if !(0.0..=100.0).contains(&number) {
                    return None;
                }
                (number * 2.55).round() as u8
            }
        };
        words.next().is_none().then_some(Paint { source: Source::Role(role), alpha })
    }
}

impl fmt::Display for Paint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.source, self.alpha) {
            (Source::Fixed(rgb), 255) => write!(f, "{}", rgb.to_hex_string()),
            (Source::Fixed(rgb), alpha) => write!(f, "{}{alpha:02X}", rgb.to_hex_string()),
            (Source::Role(role), 255) => write!(f, "{}", role.key()),
            (Source::Role(role), alpha) => write!(f, "{} {}%", role.key(), (f32::from(alpha) / 2.55).round()),
        }
    }
}

impl Serialize for Paint {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Paint {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Paint::parse(&text).ok_or_else(|| {
            serde::de::Error::custom(format!("`{text}` is not a color like \"#C1DAD6\", \"#C1DAD680\", \"accent\" or \"accent 40%\""))
        })
    }
}
