//! What can be changed about an element, and one element's changes.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use super::{Element, Paint};

/// How heavy text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weight {
    /// Thin strokes.
    Light,
    /// Body text.
    Regular,
    /// Titles and buttons.
    Semibold,
    /// Heavy.
    Bold,
}

impl Weight {
    /// Every weight, lightest first.
    pub const ALL: [Weight; 4] = [Weight::Light, Weight::Regular, Weight::Semibold, Weight::Bold];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            Weight::Light => "Light",
            Weight::Regular => "Regular",
            Weight::Semibold => "Semibold",
            Weight::Bold => "Bold",
        }
    }
}

/// Where something stands along a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    /// Left, or at the top.
    Start,
    /// In the middle.
    Middle,
    /// Right, or at the bottom.
    End,
}

impl Place {
    /// Every place, in reading order.
    pub const ALL: [Place; 3] = [Place::Start, Place::Middle, Place::End];
}

// ---------------------------------------------------------------------------
// Styles

/// What can be changed about an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Prop {
    /// Hide it.
    Hidden,
    /// Its background.
    Fill,
    /// Its text.
    Text,
    /// The part that shows its state: what is selected or on, a bar, a dot.
    Accent,
    /// Its border's color.
    Border,
    /// Its border's width in points.
    BorderWidth,
    /// Radius of its corners in points.
    Corner,
    /// Size of its shadow in points; 0 is none.
    Shadow,
    /// How heavy its text is.
    Font,
    /// Size of its text in points at the normal text size.
    TextSize,
    /// Its size, times the one it has in the look.
    Size,
    /// The room inside it, times the one it has in the look.
    Padding,
    /// The room between its parts, times the one it has in the look.
    Spacing,
    /// How much of what is behind it shows through: 1 is none.
    Opacity,
    /// Where it stands.
    Place,
    /// Speed of its animation, 1 is normal; 0 turns it off.
    Motion,
}

impl Prop {
    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            Prop::Hidden => "Show",
            Prop::Fill => "Background",
            Prop::Text => "Text color",
            Prop::Accent => "Mark color",
            Prop::Border => "Border color",
            Prop::BorderWidth => "Border width",
            Prop::Corner => "Corners",
            Prop::Shadow => "Shadow",
            Prop::Font => "Font weight",
            Prop::TextSize => "Text size",
            Prop::Size => "Size",
            Prop::Padding => "Room inside",
            Prop::Spacing => "Room between",
            Prop::Opacity => "Opacity",
            Prop::Place => "Position",
            Prop::Motion => "Animation",
        }
    }

    /// The values a number may have; `None` for what isn't a number.
    pub fn range(self) -> Option<RangeInclusive<f32>> {
        match self {
            Prop::BorderWidth => Some(0.0..=8.0),
            Prop::Corner => Some(0.0..=40.0),
            Prop::Shadow => Some(0.0..=48.0),
            Prop::TextSize => Some(8.0..=40.0),
            Prop::Size => Some(0.5..=2.5),
            Prop::Padding | Prop::Spacing => Some(0.0..=3.0),
            Prop::Opacity => Some(0.1..=1.0),
            Prop::Motion => Some(0.0..=4.0),
            _ => None,
        }
    }

    /// Whether it is one of the colors.
    pub fn is_color(self) -> bool {
        matches!(self, Prop::Fill | Prop::Text | Prop::Accent | Prop::Border)
    }
}

/// How one element differs from the look.  `None` everywhere is the look.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    /// Hidden.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// Background.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<Paint>,
    /// Text color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Paint>,
    /// Color of the part that shows its state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<Paint>,
    /// Border color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<Paint>,
    /// Border width in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_width: Option<f32>,
    /// Corner radius in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corner: Option<f32>,
    /// Shadow size in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow: Option<f32>,
    /// Text weight.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<Weight>,
    /// Text size in points at the normal text size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_size: Option<f32>,
    /// Size, times the look's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    /// Room inside, times the look's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub padding: Option<f32>,
    /// Room between parts, times the look's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spacing: Option<f32>,
    /// Opacity, 0.1 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    /// Position.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// Animation speed; 0 is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion: Option<f32>,
}

impl Style {
    /// Whether nothing differs from the look.
    pub fn is_stock(&self) -> bool {
        *self == Style::default()
    }

    /// Whether `prop` differs from the look.
    pub fn has(&self, prop: Prop) -> bool {
        match prop {
            Prop::Hidden => self.hidden.is_some(),
            Prop::Fill => self.fill.is_some(),
            Prop::Text => self.text.is_some(),
            Prop::Accent => self.accent.is_some(),
            Prop::Border => self.border.is_some(),
            Prop::Font => self.font.is_some(),
            Prop::Place => self.place.is_some(),
            number => self.number(number).is_some(),
        }
    }

    /// Let `prop` come from the look again.
    pub fn clear(&mut self, prop: Prop) {
        match prop {
            Prop::Hidden => self.hidden = None,
            Prop::Fill => self.fill = None,
            Prop::Text => self.text = None,
            Prop::Accent => self.accent = None,
            Prop::Border => self.border = None,
            Prop::Font => self.font = None,
            Prop::Place => self.place = None,
            number => {
                if let Some(slot) = self.number_mut(number) {
                    *slot = None;
                }
            }
        }
    }

    /// A color property.
    pub fn paint(&self, prop: Prop) -> Option<Paint> {
        match prop {
            Prop::Fill => self.fill,
            Prop::Text => self.text,
            Prop::Accent => self.accent,
            Prop::Border => self.border,
            _ => None,
        }
    }

    /// Where a color property is kept; `None` for others.
    pub fn paint_mut(&mut self, prop: Prop) -> Option<&mut Option<Paint>> {
        match prop {
            Prop::Fill => Some(&mut self.fill),
            Prop::Text => Some(&mut self.text),
            Prop::Accent => Some(&mut self.accent),
            Prop::Border => Some(&mut self.border),
            _ => None,
        }
    }

    /// A number property.
    pub fn number(&self, prop: Prop) -> Option<f32> {
        match prop {
            Prop::BorderWidth => self.border_width,
            Prop::Corner => self.corner,
            Prop::Shadow => self.shadow,
            Prop::TextSize => self.text_size,
            Prop::Size => self.size,
            Prop::Padding => self.padding,
            Prop::Spacing => self.spacing,
            Prop::Opacity => self.opacity,
            Prop::Motion => self.motion,
            _ => None,
        }
    }

    /// Where a number property is kept; `None` for others.
    pub fn number_mut(&mut self, prop: Prop) -> Option<&mut Option<f32>> {
        match prop {
            Prop::BorderWidth => Some(&mut self.border_width),
            Prop::Corner => Some(&mut self.corner),
            Prop::Shadow => Some(&mut self.shadow),
            Prop::TextSize => Some(&mut self.text_size),
            Prop::Size => Some(&mut self.size),
            Prop::Padding => Some(&mut self.padding),
            Prop::Spacing => Some(&mut self.spacing),
            Prop::Opacity => Some(&mut self.opacity),
            Prop::Motion => Some(&mut self.motion),
            _ => None,
        }
    }

    /// Bring numbers a hand-edited file may have put anywhere into their
    /// range.  Ones that aren't numbers at all come from the look again.
    pub fn sanitize(&mut self) {
        for prop in NUMBERS {
            let range = prop.range().unwrap_or(0.0..=1.0);
            if let Some(slot) = self.number_mut(prop) {
                *slot = slot.filter(|v| v.is_finite()).map(|v| v.clamp(*range.start(), *range.end()));
            }
        }
    }

    /// Only what `element` follows; the rest would be kept for nothing.
    pub fn only_for(mut self, element: Element) -> Style {
        for prop in ALL_PROPS {
            if !element.info().props.contains(&prop) {
                self.clear(prop);
            }
        }
        self
    }
}

/// The properties that are numbers.
pub(super) const NUMBERS: [Prop; 9] =
    [Prop::BorderWidth, Prop::Corner, Prop::Shadow, Prop::TextSize, Prop::Size, Prop::Padding, Prop::Spacing, Prop::Opacity, Prop::Motion];

/// Every property.
pub const ALL_PROPS: [Prop; 16] = [
    Prop::Hidden,
    Prop::Fill,
    Prop::Text,
    Prop::Accent,
    Prop::Border,
    Prop::BorderWidth,
    Prop::Corner,
    Prop::Shadow,
    Prop::Font,
    Prop::TextSize,
    Prop::Size,
    Prop::Padding,
    Prop::Spacing,
    Prop::Opacity,
    Prop::Place,
    Prop::Motion,
];
