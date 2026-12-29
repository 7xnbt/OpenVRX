//! The OpenVRX egui theme: applies a [`Look`](crate::look::Look) to egui and
//! keeps what the widgets draw with.
//!
//! Call [`install_look`] once at start-up (it loads the fonts and applies the
//! look), [`apply_look`] again whenever something about the look changes, and
//! [`install_font`] when the font does.  [`install`] and [`apply`] do the same
//! for programs that only choose the swatches, light or dark.
//!
//! The active look is the same for the whole process, also when it draws
//! several windows.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::RwLock;

use egui::epaint::Shadow;
use egui::style::{HandleShape, ScrollStyle, TextCursorStyle, WidgetVisuals};
use egui::{Color32, Context, CursorIcon, Margin, Stroke, TextStyle, Visuals};

use crate::color::{Mode, Swatches};
use crate::elements::{Element, Elements};
use crate::look::{Appearance, Look};
use crate::{icon_paint, metrics, motion, styled};

pub use crate::fonts::{install_font, install_fonts, system_fonts, FontReport};
pub use crate::headset::legible;
pub use crate::palette::{c, mix, rgb, with_alpha, Palette, Tone};

static PALETTE: RwLock<Option<Palette>> = RwLock::new(None);

/// The active palette.
pub fn palette() -> Palette {
    PALETTE.read().ok().and_then(|p| *p).unwrap_or_default()
}

/// The text size setting, as the bits of an `f32`.
static TEXT_SCALE: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

fn set_palette(p: Palette) {
    if let Ok(mut slot) = PALETTE.write() {
        *slot = Some(p);
    }
}

/// The theme preferences of a program that keeps the stock look otherwise;
/// [`Appearance`] has all of them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ThemeOptions {
    /// Base colors.
    pub swatches: Swatches,
    /// Light or dark rendition.
    pub mode: Mode,
    /// Turn off non-essential animation.
    pub reduce_motion: bool,
    /// Multiplier for every text size.
    pub text_scale: f32,
}

impl From<ThemeOptions> for Appearance {
    fn from(options: ThemeOptions) -> Self {
        let look = Look { swatches: options.swatches, mode: options.mode, ..Look::default() };
        Appearance { look, reduce_motion: options.reduce_motion, text_scale: options.text_scale }
    }
}

/// Named font families registered by [`install_font`].
pub mod family {
    /// Semibold UI text (buttons, titles).
    pub const SEMIBOLD: &str = "openvrx-semibold";
    /// Bold UI text.
    pub const BOLD: &str = "openvrx-bold";
    /// Light UI text.
    pub const LIGHT: &str = "openvrx-light";
    /// Display face for numbers and stats.
    pub const DISPLAY: &str = "openvrx-display";
    /// Icon glyphs only.
    pub const ICONS: &str = "openvrx-icons";
}

/// Font helpers.
///
/// Sizes are given for the default text size; the user's text size setting
/// scales all of them, except icons.
pub mod font {
    use egui::{FontFamily, FontId};

    fn named(size: f32, name: &str) -> FontId {
        FontId::new(size, FontFamily::Name(name.into()))
    }

    /// The text size setting; 1.0 is the default size.
    pub fn scale() -> f32 {
        f32::from_bits(super::TEXT_SCALE.load(super::Ordering::Relaxed))
    }

    /// A fixed height or width that holds text, grown along with large text.
    /// Small text doesn't shrink it.
    pub fn grown(size: f32) -> f32 {
        (size * scale().max(1.0)).round()
    }

    /// Regular UI text.
    pub fn regular(size: f32) -> FontId {
        FontId::proportional(size * scale())
    }
    /// Semibold UI text.
    pub fn semibold(size: f32) -> FontId {
        named(size * scale(), super::family::SEMIBOLD)
    }
    /// Bold UI text.
    pub fn bold(size: f32) -> FontId {
        named(size * scale(), super::family::BOLD)
    }
    /// Light UI text.
    pub fn light(size: f32) -> FontId {
        named(size * scale(), super::family::LIGHT)
    }
    /// Display numerals.
    pub fn display(size: f32) -> FontId {
        named(size * scale(), super::family::DISPLAY)
    }
    /// Monospace.
    pub fn mono(size: f32) -> FontId {
        FontId::monospace(size * scale())
    }
    /// Icon glyphs.
    pub fn icon(size: f32) -> FontId {
        named(size, super::family::ICONS)
    }
}

/// Named text styles registered by [`apply_look`].
pub mod text {
    use egui::TextStyle;

    /// Page titles.
    pub fn title() -> TextStyle {
        TextStyle::Name("title".into())
    }
    /// Large display numbers.
    pub fn hero() -> TextStyle {
        TextStyle::Name("hero".into())
    }
    /// Stat values.
    pub fn stat() -> TextStyle {
        TextStyle::Name("stat".into())
    }
    /// Small semibold captions.
    pub fn caption() -> TextStyle {
        TextStyle::Name("caption".into())
    }
    /// Semibold labels.
    pub fn label() -> TextStyle {
        TextStyle::Name("label".into())
    }
}

/// Load the default fonts and apply the theme.
pub fn install(ctx: &Context, options: &ThemeOptions) -> FontReport {
    install_look(ctx, &Appearance::from(*options))
}

/// Apply visuals, spacing and text styles for `options`.
pub fn apply(ctx: &Context, options: &ThemeOptions) {
    apply_look(ctx, &Appearance::from(*options));
}

/// Load the look's font and apply the look.
pub fn install_look(ctx: &Context, appearance: &Appearance) -> FontReport {
    let report = install_font(ctx, &appearance.look.font);
    apply_look(ctx, appearance);
    report
}

/// Apply colors, corners, spacing and text sizes.  Doesn't load the font:
/// reading one takes a moment, see [`install_font`].
pub fn apply_look(ctx: &Context, appearance: &Appearance) {
    let look = &appearance.look;
    motion::set_reduce_motion(appearance.reduce_motion);
    metrics::set(look.corners, look.density);
    let mut elements = look.elements.clone();
    elements.sanitize();
    styled::set(&elements);
    let mut icons = look.icons.clone();
    icons.sanitize();
    icon_paint::set(&icons);
    let p = palette_of(look);
    set_palette(p);
    let theme = match look.mode {
        Mode::Light => egui::Theme::Light,
        Mode::Dark => egui::Theme::Dark,
    };
    let k = if appearance.text_scale > 0.0 { appearance.text_scale.clamp(0.7, 1.6) } else { 1.0 };
    TEXT_SCALE.store(k.to_bits(), Ordering::Relaxed);
    ctx.set_theme(theme);
    ctx.style_mut_of(theme, |style| {
        style.visuals = visuals(&p);
        style.animation_time = motion::secs(0.16);

        let body = elements.get(Element::BodyText).text_size.unwrap_or(14.0);
        style.text_styles = [
            (TextStyle::Small, font::regular(12.0)),
            (TextStyle::Body, font::regular(body)),
            (TextStyle::Button, font::semibold(14.0)),
            (TextStyle::Heading, font::semibold(20.0)),
            (TextStyle::Monospace, font::mono(13.0)),
            (text::title(), font::semibold(24.0)),
            (text::hero(), font::display(40.0)),
            (text::stat(), font::display(24.0)),
            (text::caption(), font::semibold(12.0)),
            (text::label(), font::semibold(14.0)),
        ]
        .into();

        let s = &mut style.spacing;
        s.item_spacing = egui::Vec2::splat(metrics::gap(8.0));
        s.button_padding = egui::vec2(metrics::gap(14.0), metrics::gap(7.0));
        s.interact_size = egui::vec2(40.0, (look.density.height(24.0) * styled::of(Element::Field).scale()).round());
        s.slider_width = 220.0;
        s.slider_rail_height = 6.0;
        s.combo_width = 220.0;
        s.combo_height = 320.0;
        s.text_edit_width = 260.0;
        s.icon_width = 18.0;
        s.icon_width_inner = 10.0;
        s.icon_spacing = 8.0;
        s.menu_margin = Margin::same(metrics::gap(8.0) as i8);
        s.window_margin = Margin::same(metrics::gap(16.0) as i8);
        s.indent = 18.0;
        s.tooltip_width = 360.0;
        let mut scroll = ScrollStyle::floating();
        let bar = styled::of(Element::Scrollbar);
        scroll.bar_width = bar.size(8.0);
        scroll.floating_width = bar.size(3.0);
        s.scroll = scroll;

        style.interaction.tooltip_delay = 0.35;
        style.interaction.show_tooltips_only_when_still = true;
        style.interaction.selectable_labels = false;
        style.url_in_tooltip = false;
    });
}

/// The palette that [`apply_look`] would make the active one, for a drawing
/// of an interface with another look.
pub fn palette_of(look: &Look) -> Palette {
    let mut elements = look.elements.clone();
    elements.sanitize();
    with_elements(Palette::of(look), &elements)
}

/// The palette with the colors of elements that stand for a whole role.
fn with_elements(mut p: Palette, elements: &Elements) -> Palette {
    let stock = p;
    if let Some(paint) = elements.get(Element::Background).fill {
        p.bg0 = styled::color(&stock, paint);
    }
    if let Some(paint) = elements.get(Element::BodyText).text {
        p.text = styled::color(&stock, paint);
    }
    p
}

fn widget(bg: Color32, stroke: Color32, fg: Color32) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: bg,
        bg_stroke: Stroke::new(1.0, stroke),
        corner_radius: styled::of(Element::Field).corner(8),
        fg_stroke: Stroke::new(1.5, fg),
        expansion: 0.0,
    }
}

/// The egui [`Visuals`] for a palette, with the active corners and element
/// styles.
pub fn visuals(p: &Palette) -> Visuals {
    let popups = styled::with(Element::Popups, p);
    let field = styled::with(Element::Field, p);
    let selection = styled::with(Element::Selection, p);
    let mut v = if p.is_light() { Visuals::light() } else { Visuals::dark() };
    v.dark_mode = !p.is_light();
    v.override_text_color = None;
    v.panel_fill = p.bg0;
    v.window_fill = popups.fill(p.surface);
    v.window_stroke = Stroke::new(popups.border_width(1.0), popups.border(p.stroke_hi));
    v.window_corner_radius = metrics::corner(14);
    v.menu_corner_radius = popups.corner(10);
    v.window_shadow = Shadow { offset: [0, 12], blur: 32, spread: 0, color: p.shadow };
    v.popup_shadow = popups.shadow(Shadow { offset: [0, 6], blur: 20, spread: 0, color: p.shadow });
    v.extreme_bg_color = field.fill(p.well);
    v.faint_bg_color = p.surface_hi;
    v.code_bg_color = p.surface_top;
    v.hyperlink_color = styled::with(Element::Links, p).text(p.accent_text);
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.bad;
    v.selection.bg_fill = selection.fill(p.accent_soft);
    v.selection.stroke = Stroke::new(1.0, p.text_strong);
    v.text_cursor = TextCursorStyle { stroke: Stroke::new(2.0, selection.accent(p.accent)), ..Default::default() };
    v.slider_trailing_fill = true;
    v.handle_shape = HandleShape::Circle;
    v.interact_cursor = Some(CursorIcon::PointingHand);
    v.striped = false;
    v.indent_has_left_vline = false;
    v.collapsing_header_frame = false;
    v.button_frame = true;
    v.window_highlight_topmost = false;
    v.resize_corner_size = 10.0;

    let (line, text) = (field.border(p.stroke_hi), field.text(p.text));
    v.widgets.noninteractive = widget(p.surface, p.stroke, p.text);
    v.widgets.inactive = widget(p.surface_top, line, text);
    v.widgets.hovered = widget(mix(p.surface_top, p.accent, 0.1), mix(line, p.accent, 0.35), field.text(p.text_strong));
    v.widgets.active = widget(mix(p.surface_top, p.accent, 0.22), p.accent, field.text(p.text_strong));
    v.widgets.open = widget(p.surface_hi, line, field.text(p.text_strong));
    v
}
