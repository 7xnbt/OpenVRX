//! Styles of single elements: the finest layer of a look.
//!
//! A [`Look`](crate::look::Look) decides colors, corners, spacing and the font
//! of everything at once.  [`Elements`] changes one kind of element on top of
//! that: the main buttons, the cards, the dashboard's bar, the pointer's beam.
//! Every [`Style`] value is optional; what is left out comes from the look,
//! so a theme stays whole however little of it is changed by hand.
//!
//! [`Element`] lists every element that can be styled, with the [`Prop`]s its
//! drawing code really follows.  Nothing here depends on a UI toolkit; the
//! egui side is in `crate::styled`.
//!
//! In TOML, under the look:
//!
//! ```toml
//! [elements.button_primary]
//! fill = "sand"            # one of the theme's colors, follows light and dark
//! text = "#102030"         # or a fixed one; "#10203080" has an alpha
//! corner = 4.0             # points
//! size = 1.2               # times the size it has in the look
//!
//! [elements.card_subtitle]
//! hidden = true
//! ```

mod catalogue;
mod paint;
mod style;
#[cfg(test)]
mod tests;

pub use catalogue::{Area, Element, Elements, Info};
pub use paint::{Paint, Role, Source};
pub use style::{Place, Prop, Style, Weight, ALL_PROPS};
