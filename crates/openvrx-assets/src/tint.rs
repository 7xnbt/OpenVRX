//! Device icons in other colors than their drivers drew them in.
//!
//! [`IconSkin`] is how the user wants them, from Settings → Personalize; the
//! app keeps it in its `ui.toml`, under `skin.icons`.  [`IconColors`] are the
//! colors that gives on one background, and [`IconArt`] an icon that can be
//! painted in them.  The app's status window and its Devices page use them,
//! and the dashboard in the headset does.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::time::Duration;

use egui::{Color32, ColorImage};
use openvrx_brand::color::{contrast_ratio, ensure_contrast, Rgb, Swatches};
use openvrx_brand::gradient::{Gradient, Rgba8};
use openvrx_brand::theme::{c, mix, rgb, Palette};
use serde::{Deserialize, Serialize};

use crate::own_picture::{OwnPicture, Shape};
use crate::{IconKind, IconRequest, IconState, Rgba};

/// How often a second moving colors are drawn again.
const MOVING_FPS: f64 = 30.0;
/// The least contrast between an icon and what it is on, where the user's
/// colors weren't chosen for that background: what WCAG asks of graphics.
const SEEN: f32 = 3.0;
/// What SteamVR's drivers draw a device in that is off: nearly black.
const OFF_AS_DRAWN: Rgb = Rgb(18, 18, 20);

/// How device icons are colored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IconTint {
    /// As the driver draws them.
    Original,
    /// Recolored to the palette (state colors kept: alerts, errors, off).
    #[default]
    Theme,
    /// Recolored to one custom color (state colors kept).
    Custom,
    /// Recolored to a custom gradient, which can move (state colors kept).
    Gradient,
    /// Recolored to the palette's color for the device's role, such as the
    /// left controller (state colors kept).
    Role,
}

/// The device icons' look.  The colors count wherever devices are listed with
/// their icons; size and spacing are the status window's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IconSkin {
    /// Icon height in points.
    pub size: f32,
    /// Space between icons in points.
    pub spacing: f32,
    /// Coloring.
    pub tint: IconTint,
    /// Custom tint color.
    pub color: Rgba8,
    /// Custom gradient, across each icon.
    pub gradient: Gradient,
    /// Blink while a device searches for tracking.
    pub blink: bool,
    /// How the icons of connected devices move.
    pub animation: IconAnimation,
    /// Rounds a second, 1 is normal.
    pub animation_speed: f32,
    /// How far they move, 0 to 1.
    pub animation_strength: f32,
    /// One after another across the row, instead of all at once.
    pub animation_wave: bool,
    /// What the icons of one kind of device have for themselves.  The keys
    /// are those of [`IconKind::custom`].
    pub kinds: BTreeMap<IconKind, DeviceIcon>,
    /// The same for single devices, by their serial number.  It counts more
    /// than their kind's, and is never part of a theme.
    pub devices: BTreeMap<String, DeviceIcon>,
}

/// What one icon has for itself.  What isn't set is as for all the others.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceIcon {
    /// A picture in place of the driver's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<PathBuf>,
    /// How the picture is cut.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<Shape>,
    /// The picture is recolored like the drivers' icons, instead of keeping
    /// its own colors.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recolor: Option<bool>,
    /// The icon's color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<Rgba8>,
    /// Its size in the status window, as a part of the others'.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
    /// How it moves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animation: Option<IconAnimation>,
}

impl DeviceIcon {
    /// What [`Self::scale`] can be.
    pub const SCALE: RangeInclusive<f32> = 0.5..=2.0;

    /// Whether it is as all the others.
    pub fn is_empty(&self) -> bool {
        *self == DeviceIcon::default()
    }

    /// This one, with what it leaves open from `below`.
    fn over(self, below: &DeviceIcon) -> DeviceIcon {
        DeviceIcon {
            // The cut and the coloring belong to the picture they were
            // chosen for.
            shape: self.shape.or(below.shape.filter(|_| self.picture.is_none())),
            recolor: self.recolor.or(below.recolor.filter(|_| self.picture.is_none())),
            picture: self.picture.or_else(|| below.picture.clone()),
            color: self.color.or(below.color),
            scale: self.scale.or(below.scale),
            animation: self.animation.or(below.animation),
        }
    }

    /// Its size, 1 is as large as the others.
    pub fn scale(&self) -> f32 {
        let scale = self.scale.filter(|scale| scale.is_finite()).unwrap_or(1.0);
        scale.clamp(*Self::SCALE.start(), *Self::SCALE.end())
    }

    /// What makes the painted icon another one than that of a device with the
    /// same picture or driver.
    pub fn paint_key(&self) -> (Option<Rgba8>, bool) {
        (self.color, self.recolor == Some(true))
    }

    /// What is asked of the library: the picture, if there is one, before
    /// the driver's icon.
    pub fn request(&self, request: IconRequest) -> IconRequest {
        let shape = self.shape.unwrap_or_default();
        IconRequest { own: self.picture.clone().map(|path| OwnPicture { path, shape }), ..request }
    }
}

/// How the device icons move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IconAnimation {
    /// They don't.
    #[default]
    Still,
    /// They fade a little and come back.
    Breathe,
    /// They grow a little and shrink back.
    Pulse,
    /// They hop up and down.
    Bob,
    /// They rock from side to side.
    Sway,
}

impl IconAnimation {
    pub const ALL: [IconAnimation; 5] =
        [IconAnimation::Still, IconAnimation::Breathe, IconAnimation::Pulse, IconAnimation::Bob, IconAnimation::Sway];

    /// Name for people.
    pub const fn label(self) -> &'static str {
        match self {
            IconAnimation::Still => "Still",
            IconAnimation::Breathe => "Breathe",
            IconAnimation::Pulse => "Pulse",
            IconAnimation::Bob => "Bob",
            IconAnimation::Sway => "Sway",
        }
    }
}

/// Where an icon is in its movement at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconMotion {
    /// Opacity, 1 is whole.
    pub alpha: f32,
    /// Size, 1 is normal.
    pub scale: f32,
    /// Upward shift, in parts of the icon's size.
    pub lift: f32,
    /// Turn in radians, clockwise.
    pub angle: f32,
}

impl IconMotion {
    /// At rest.
    pub const STILL: IconMotion = IconMotion {
        alpha: 1.0,
        scale: 1.0,
        lift: 0.0,
        angle: 0.0,
    };
}

impl IconSkin {
    /// What [`Self::animation_speed`] can be.
    pub const ANIMATION_SPEED: RangeInclusive<f32> = 0.25..=3.0;

    /// What the icon of a device has for itself: the device's own settings
    /// before those of its kind.
    pub fn own(&self, kind: IconKind, serial: &str) -> DeviceIcon {
        let one = self.devices.get(serial).cloned().unwrap_or_default();
        match self.kinds.get(&kind.custom()) {
            Some(kind) => one.over(kind),
            None => one,
        }
    }

    /// Bring what single icons have into range, and forget those that have
    /// nothing for themselves.
    pub fn tidy(&mut self) {
        for icon in self.kinds.values_mut().chain(self.devices.values_mut()) {
            icon.scale = icon.scale.map(|_| icon.scale()).filter(|scale| *scale != 1.0);
        }
        self.kinds.retain(|_, icon| !icon.is_empty());
        self.devices.retain(|serial, icon| !serial.is_empty() && !icon.is_empty());
    }

    /// Whether an icon that moves like this really does.
    pub fn moves(&self, animation: IconAnimation) -> bool {
        animation != IconAnimation::Still && self.strength() > 0.0
    }

    /// [`Self::animation_strength`] within its limits.
    fn strength(&self) -> f32 {
        if self.animation_strength.is_finite() {
            self.animation_strength.clamp(0.0, 1.0)
        } else {
            0.5
        }
    }

    /// The movement of the icon in place `slot` of the row (0 for the first)
    /// at the time `now` in seconds.
    pub fn motion(&self, now: f64, slot: f32) -> IconMotion {
        self.motion_of(self.animation, now, slot)
    }

    /// The same for an icon that moves in its own way.
    pub fn motion_of(&self, animation: IconAnimation, now: f64, slot: f32) -> IconMotion {
        let strength = self.strength();
        let speed = if self.animation_speed.is_finite() {
            self.animation_speed
                .clamp(*Self::ANIMATION_SPEED.start(), *Self::ANIMATION_SPEED.end())
        } else {
            1.0
        };
        // One round every two seconds at the normal speed; in a wave, each
        // icon a little after the one before.
        let delay = if self.animation_wave {
            f64::from(slot) * 0.12
        } else {
            0.0
        };
        let phase =
            ((now * f64::from(speed) * 0.5 - delay).rem_euclid(1.0)) as f32 * std::f32::consts::TAU;
        // 0 at rest, 1 at the far end, and smooth at both.
        let swing = 0.5 - 0.5 * phase.cos();
        let mut motion = IconMotion::STILL;
        match animation {
            IconAnimation::Still => {}
            IconAnimation::Breathe => motion.alpha = 1.0 - 0.6 * strength * swing,
            IconAnimation::Pulse => motion.scale = 1.0 + 0.16 * strength * swing,
            IconAnimation::Bob => motion.lift = 0.14 * strength * swing,
            IconAnimation::Sway => motion.angle = 0.3 * strength * phase.sin(),
        }
        motion
    }
}

impl Default for IconSkin {
    fn default() -> Self {
        let s = Swatches::COASTAL;
        IconSkin {
            // SteamVR's size; the spacing makes a row of six as wide as its.
            size: 32.0,
            spacing: 13.0,
            tint: IconTint::Theme,
            color: Rgba8::rgb(s.slate),
            gradient: Gradient {
                stops: vec![Rgba8::rgb(s.slate), Rgba8::rgb(s.sky)],
                angle: 35.0,
                ..Gradient::default()
            },
            blink: true,
            animation: IconAnimation::Still,
            animation_speed: 1.0,
            animation_strength: 0.5,
            animation_wave: true,
            kinds: BTreeMap::new(),
            devices: BTreeMap::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Colors

/// What icons are painted on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ground {
    /// Its color, or the average of its colors.
    pub back: Color32,
    /// Whether it counts as dark.
    pub on_dark: bool,
}

impl Ground {
    /// A ground of one color.
    pub fn of(back: Color32) -> Self {
        Ground {
            back,
            on_dark: rgb(back).luminance() <= 0.3,
        }
    }

    /// `color`, changed as far as it has to be to read well here.
    pub fn readable(&self, color: Color32) -> Color32 {
        c(ensure_contrast(rgb(color), rgb(self.back), 4.0))
    }

    /// `color` as it looks here, lighter on a dark ground and darker on a
    /// light one as far as an icon needs it to be seen.  All colors end up on
    /// the same side of the ground's, so those between two of them are seen
    /// as well.
    fn seen(&self, color: Rgba8) -> Rgba8 {
        let opaque = color.alpha(1.0).color32();
        let color = rgb(mix(self.back, opaque, f32::from(color.0[3]) / 255.0));
        let back = rgb(self.back);
        let stands_out = |color: &Rgb| {
            (color.luminance() > back.luminance()) == self.on_dark
                && contrast_ratio(*color, back) >= SEEN
        };
        let step = |i: u8| {
            let amount = f32::from(i) / 50.0;
            if self.on_dark {
                color.tint(amount)
            } else {
                color.shade(amount)
            }
        };
        Rgba8::rgb(
            (0..50)
                .map(step)
                .find(stands_out)
                .unwrap_or_else(|| step(50)),
        )
    }
}

/// The colors of device icons on one ground at one moment.
pub struct IconColors<'a> {
    skin: Cow<'a, IconSkin>,
    ground: Ground,
    /// The theme's color for them.
    theme: Color32,
    /// The color of those that are off.
    off: Color32,
    /// Whether one that is off has that color even where icons stay as their
    /// drivers drew them.
    off_always: bool,
    /// The colors of warnings and of errors.
    warn: Color32,
    bad: Color32,
    /// The colors of single icons are changed for this ground.
    adapted: bool,
    /// Whether the gradient flows.
    flows: bool,
    /// Colors along the gradient, when the icons have one.
    ramp: Vec<Color32>,
}

/// What an icon is recolored to: one color, or colors from one end of the
/// gradient's direction to the other.
#[derive(Debug)]
pub struct Tint<'a> {
    colors: Cow<'a, [Color32]>,
    gradient: &'a Gradient,
    flows: bool,
}

impl<'a> IconColors<'a> {
    /// What the user chose, and these colors come from.
    pub fn skin(&self) -> &IconSkin {
        &self.skin
    }

    /// The colors as the user chose them, for the ground they were chosen
    /// for: the status window's.  `now` is in seconds, for colors that move;
    /// without it they stand still.
    pub fn new(
        palette: &Palette,
        skin: &'a IconSkin,
        ground: Ground,
        now: Option<f64>,
    ) -> Self {
        Self::with(palette, Cow::Borrowed(skin), ground, now)
    }

    /// The same colors for another ground, such as a card: they are changed
    /// as far as it takes to see the icons there, those of warnings and
    /// errors too.  Icons as their drivers drew them stay so, except that of
    /// a device that is off: drivers draw it nearly black, and on a dark card
    /// its place would look empty.
    pub fn adapted(
        palette: &Palette,
        skin: &IconSkin,
        ground: Ground,
        now: Option<f64>,
    ) -> Self {
        let mut skin = skin.clone();
        skin.color = ground.seen(skin.color);
        for stop in &mut skin.gradient.stops {
            *stop = ground.seen(*stop);
        }
        let mut colors = Self::with(palette, Cow::Owned(skin), ground, now);
        for color in [
            &mut colors.theme,
            &mut colors.off,
            &mut colors.warn,
            &mut colors.bad,
        ] {
            *color = ground.seen(Rgba8::rgb(rgb(*color))).color32();
        }
        colors.adapted = true;
        colors.off_always = contrast_ratio(OFF_AS_DRAWN, rgb(ground.back)) < SEEN;
        colors
    }

    fn with(
        palette: &Palette,
        skin: Cow<'a, IconSkin>,
        ground: Ground,
        now: Option<f64>,
    ) -> Self {
        let gradient = &skin.gradient;
        let ramp = match skin.tint {
            IconTint::Gradient => {
                gradient.ramp((now.unwrap_or(0.0) * MOVING_FPS).floor() / MOVING_FPS)
            }
            _ => Vec::new(),
        };
        let flows = skin.tint == IconTint::Gradient
            && now.is_some()
            && gradient.animate
            && gradient.stops.len() > 1;
        // Follows the ground, not the app's light or dark mode, so icons
        // stay visible on any status window.
        let theme = c(if ground.on_dark {
            palette.swatches.sky
        } else {
            palette.swatches.slate
        });
        let off = Color32::from_gray(if ground.on_dark { 120 } else { 150 });
        IconColors {
            skin,
            ground,
            theme,
            off,
            off_always: false,
            adapted: false,
            warn: palette.warn,
            bad: palette.bad,
            flows,
            ramp,
        }
    }

    /// How long these colors last, when they move.
    pub fn repaint_after(&self) -> Option<Duration> {
        self.flows.then(|| Duration::from_secs_f64(1.0 / MOVING_FPS))
    }

    /// What to recolor an icon in `state` to; `None` leaves it as its driver
    /// drew it.  `role` is the color of the device's role.  Warnings, errors
    /// and "off" keep their own colors.
    pub fn tint(&self, state: IconState, role: Color32) -> Option<Tint<'_>> {
        self.tint_with(state, role, None)
    }

    /// The same for an icon with a color of its own.
    fn tint_with(&self, state: IconState, role: Color32, own: Option<Rgba8>) -> Option<Tint<'_>> {
        let one = |color: Color32| Cow::Owned(vec![color]);
        let own = own.map(|color| if self.adapted { self.ground.seen(color) } else { color });
        let base = match self.skin.tint {
            _ if own.is_some() => one(own.map_or(role, Rgba8::color32)),
            IconTint::Original if state == IconState::Off && self.off_always => one(self.off),
            IconTint::Original => return None,
            IconTint::Gradient => Cow::Borrowed(self.ramp.as_slice()),
            IconTint::Custom => one(self.skin.color.color32()),
            IconTint::Role => one(self.ground.readable(role)),
            IconTint::Theme => one(self.theme),
        };
        let colors = match state {
            IconState::Ready | IconState::Searching => base,
            IconState::ReadyAlert
            | IconState::SearchingAlert
            | IconState::ReadyLow
            | IconState::StandbyAlert => one(self.warn),
            IconState::NotReady => one(self.bad),
            IconState::Standby => Cow::Owned(
                base.iter()
                    .map(|color| mix(*color, self.off, 0.55))
                    .collect(),
            ),
            IconState::Off => one(self.off),
        };
        Some(Tint {
            colors,
            gradient: &self.skin.gradient,
            flows: self.flows,
        })
    }

    /// How an icon in `state` is painted that has these settings for itself.
    /// `picture` says that it is the user's picture, and not the driver's
    /// icon in its place.
    pub fn coat(&self, state: IconState, role: Color32, own: &DeviceIcon, picture: bool) -> Coat<'_> {
        if picture && !own.recolor.unwrap_or(false) {
            let dot = match state {
                IconState::ReadyAlert | IconState::SearchingAlert | IconState::ReadyLow | IconState::StandbyAlert => Some(self.warn),
                IconState::NotReady => Some(self.bad),
                IconState::Off | IconState::Standby | IconState::Searching | IconState::Ready => None,
            };
            let faded = matches!(state, IconState::Off | IconState::Standby | IconState::StandbyAlert);
            return Coat::Picture { gray: state == IconState::Off, faded, dot, back: self.ground.back };
        }
        self.tint_with(state, role, own.color).map_or(Coat::Drawn, Coat::Tint)
    }

    /// The color of a glyph that stands in for a device's icon: the icon's,
    /// or the middle of its gradient; the role's where icons keep the colors
    /// of their drivers.
    pub fn glyph(&self, state: IconState, role: Color32, own: &DeviceIcon) -> Color32 {
        if self.skin.tint == IconTint::Original && own.color.is_none() {
            return role;
        }
        let tint = self.tint_with(state, role, own.color);
        tint.and_then(|tint| tint.colors.get(tint.colors.len() / 2).copied())
            .unwrap_or(role)
    }
}

/// How an icon is painted.
#[derive(Debug)]
pub enum Coat<'a> {
    /// As its driver drew it.
    Drawn,
    /// In other colors.
    Tint(Tint<'a>),
    /// A picture of the user's in its own colors.  It has no color that could
    /// change with the device's state, so it shows the state in other ways.
    Picture {
        /// Without its colors: the device is off.
        gray: bool,
        /// Half transparent: the device isn't used.
        faded: bool,
        /// A dot in a corner: a warning or an error.
        dot: Option<Color32>,
        /// What is around the dot, so that it stands out.
        back: Color32,
    },
}

impl Coat<'_> {
    /// Tells coats apart: an icon in the same one needs no painting.
    pub fn key(&self) -> u64 {
        match self {
            Coat::Drawn => 0,
            Coat::Tint(tint) => tint.key(),
            Coat::Picture { gray, faded, dot, back } => {
                let mut hasher = DefaultHasher::new();
                (gray, faded, dot, dot.map(|_| back)).hash(&mut hasher);
                hasher.finish()
            }
        }
    }

    /// Whether it is another one soon: a gradient that moves.
    pub fn is_moving(&self) -> bool {
        matches!(self, Coat::Tint(tint) if tint.is_moving())
    }
}

impl Tint<'_> {
    /// Tells tints apart: an icon in the same one needs no painting.
    pub fn key(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.colors.hash(&mut hasher);
        if self.colors.len() > 1 {
            self.gradient.angle.to_bits().hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Whether it is another one soon: a gradient that moves.
    pub fn is_moving(&self) -> bool {
        self.flows && self.colors.len() > 1
    }
}

// ---------------------------------------------------------------------------
// Icons

/// A pixel of an icon apart from its color.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shade {
    /// How light it is: 0 is black, 1 the icon's main color, 2 white.
    level: f32,
    alpha: u8,
}

impl Shade {
    /// `color` is taken apart already ([`Color32::to_srgba_unmultiplied`]):
    /// that takes longer than all the rest, and a picture has few colors.
    fn colored(self, [r, g, b, a]: [u8; 4]) -> Color32 {
        let channel = |v: u8| {
            let v = v as f32;
            let shaded = if self.level <= 1.0 {
                v * self.level
            } else {
                v + (255.0 - v) * (self.level - 1.0)
            };
            // As `round` does for what isn't negative, without a call.
            (shaded + 0.5) as u8
        };
        Color32::from_rgba_unmultiplied(
            channel(r),
            channel(g),
            channel(b),
            (self.alpha as u32 * a as u32 / 255) as u8,
        )
    }
}

/// Take the color out of an icon: its dominant shade becomes the main color,
/// so darker details stay darker and lighter ones (LEDs, badges) stay light
/// in any other color, and the drawing keeps its shape.
fn shades(pixels: &[u8]) -> Vec<Shade> {
    let lum =
        |p: &[u8]| (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0;
    let mut solid: Vec<f32> = pixels
        .chunks_exact(4)
        .filter(|p| p[3] > 160)
        .map(lum)
        .collect();
    let dominant = if solid.is_empty() {
        1.0
    } else {
        let mid = solid.len() / 2;
        solid.select_nth_unstable_by(mid, f32::total_cmp);
        solid[mid].max(0.05)
    };
    let level = |p: &[u8]| {
        let f = lum(p) / dominant;
        if f <= 1.0 {
            f
        } else {
            1.0 + ((f - 1.0) / (1.0 / dominant - 1.0).max(1e-3)).min(1.0)
        }
    };
    pixels
        .chunks_exact(4)
        .map(|p| Shade {
            level: level(p),
            alpha: p[3],
        })
        .collect()
}

/// Color an icon of `size` pixels.
fn recolor(shades: &[Shade], size: [usize; 2], tint: &Tint<'_>) -> ColorImage {
    let colors: Vec<[u8; 4]> = tint.colors.iter().map(Color32::to_srgba_unmultiplied).collect();
    let pixels = match colors.as_slice() {
        [] => vec![Color32::TRANSPARENT; shades.len()],
        [color] => shades.iter().map(|s| s.colored(*color)).collect(),
        ramp => {
            let position = tint.gradient.along();
            let last = (ramp.len() - 1) as f32;
            let middle = |i: usize, of: usize| (i as f32 + 0.5) / of as f32;
            let width = size[0].max(1);
            let mut pixels = vec![Color32::TRANSPARENT; shades.len()];
            let rows = pixels.chunks_mut(width).zip(shades.chunks(width));
            for (y, (pixels, shades)) in rows.enumerate() {
                let v = middle(y, size[1]);
                for (x, (pixel, shade)) in pixels.iter_mut().zip(shades).enumerate() {
                    if shade.alpha != 0 {
                        let along = position([middle(x, width), v]).clamp(0.0, 1.0);
                        *pixel = shade.colored(ramp[(along * last + 0.5) as usize]);
                    }
                }
            }
            pixels
        }
    };
    ColorImage { size, pixels }
}

/// Put a dot into the lower right corner of an icon, with a ring of the
/// color behind the icon around it.
fn mark(image: &mut ColorImage, color: Color32, back: Color32) {
    let [width, height] = image.size;
    let radius = (width.min(height) as f32 * 0.17).max(2.0);
    let ring = radius * 1.4;
    let (x0, y0) = (width as f32 - ring, height as f32 - ring);
    for (i, pixel) in image.pixels.iter_mut().enumerate() {
        let (x, y) = ((i % width) as f32 + 0.5, (i / width) as f32 + 0.5);
        let distance = (x - x0).hypot(y - y0);
        for (radius, color) in [(ring, back), (radius, color)] {
            let cover = (radius - distance + 0.5).clamp(0.0, 1.0);
            if cover > 0.0 {
                // Both are premultiplied.
                let under = pixel.gamma_multiply(1.0 - cover);
                *pixel = under + color.gamma_multiply(cover);
            }
        }
    }
}

/// An icon that can be painted in other colors.
pub struct IconArt {
    drawn: ColorImage,
    shades: Vec<Shade>,
}

impl IconArt {
    /// From the driver's picture.
    pub fn new(picture: &Rgba) -> Self {
        let size = [picture.width as usize, picture.height as usize];
        IconArt {
            drawn: ColorImage::from_rgba_unmultiplied(size, &picture.pixels),
            shades: shades(&picture.pixels),
        }
    }

    /// Width and height in pixels.
    pub fn size(&self) -> [usize; 2] {
        self.drawn.size
    }

    /// With this coat.
    pub fn coated(&self, coat: &Coat<'_>) -> ColorImage {
        match coat {
            Coat::Drawn => self.drawn.clone(),
            Coat::Tint(tint) => self.painted(Some(tint)),
            Coat::Picture { gray, faded, dot, back } => {
                let mut image = self.drawn.clone();
                if *gray || *faded {
                    for pixel in &mut image.pixels {
                        let [r, g, b, a] = pixel.to_srgba_unmultiplied();
                        let level = |r: u8, g: u8, b: u8| ((u32::from(r) * 54 + u32::from(g) * 183 + u32::from(b) * 19) / 256) as u8;
                        let [r, g, b] = if *gray { [level(r, g, b); 3] } else { [r, g, b] };
                        *pixel = Color32::from_rgba_unmultiplied(r, g, b, if *faded { a / 2 } else { a });
                    }
                }
                if let Some(color) = dot {
                    mark(&mut image, *color, *back);
                }
                image
            }
        }
    }

    /// In the colors of `tint`; without one, as the driver drew it.
    pub fn painted(&self, tint: Option<&Tint<'_>>) -> ColorImage {
        match tint {
            Some(tint) => recolor(&self.shades, self.drawn.size, tint),
            None => self.drawn.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use openvrx_brand::color::Mode;

    use super::*;

    /// A white ground.
    fn white() -> Ground {
        Ground {
            back: Color32::WHITE,
            on_dark: false,
        }
    }

    /// Three body pixels of SteamVR's green, one white LED, one clear.
    const GREEN: [u8; 20] = [
        133, 183, 23, 255, 133, 183, 23, 255, 133, 183, 23, 255, 255, 255, 255, 255, 0, 0, 0, 0,
    ];

    #[test]
    fn icons_move_only_when_asked_and_come_back() {
        let still = IconSkin::default();
        assert_eq!(still.motion(0.7, 2.0), IconMotion::STILL);
        let bob = IconSkin {
            animation: IconAnimation::Bob,
            animation_strength: 1.0,
            animation_wave: false,
            ..IconSkin::default()
        };
        // A round takes two seconds at the normal speed.
        assert!(bob.motion(0.0, 0.0).lift.abs() < 1e-6);
        assert!((bob.motion(1.0, 0.0).lift - 0.14).abs() < 1e-5);
        assert!(bob.motion(2.0, 0.0).lift.abs() < 1e-5);
        assert_eq!(
            bob.motion(1.0, 0.0),
            bob.motion(1.0, 5.0),
            "without a wave all move together"
        );
        let wave = IconSkin {
            animation_wave: true,
            ..bob.clone()
        };
        assert_ne!(wave.motion(1.0, 0.0), wave.motion(1.0, 1.0));
        let weak = IconSkin {
            animation_strength: 0.0,
            ..bob.clone()
        };
        assert!(bob.moves(bob.animation) && !still.moves(still.animation) && !weak.moves(weak.animation));
        assert_eq!(weak.motion(1.0, 0.0), IconMotion::STILL);
        let wild = IconSkin {
            animation: IconAnimation::Pulse,
            animation_speed: f32::NAN,
            animation_strength: 9.0,
            ..IconSkin::default()
        };
        assert!((1.0..=1.16 + 1e-6).contains(&wild.motion(0.5, 0.0).scale));
    }

    #[test]
    fn recoloring_keeps_the_drawing() {
        let slate = Color32::from_rgb(109, 146, 155);
        let tint = Tint {
            colors: Cow::Owned(vec![slate]),
            gradient: &Gradient::default(),
            flows: false,
        };
        let art = IconArt::new(&Rgba {
            width: 5,
            height: 1,
            pixels: GREEN.to_vec(),
        });
        let image = art.painted(Some(&tint));
        assert_eq!(
            image.pixels[0], slate,
            "the dominant color becomes the tint"
        );
        assert!(
            image.pixels[3].r() > 230 && image.pixels[3].g() > 230,
            "the LED stays light: {:?}",
            image.pixels[3]
        );
        assert_eq!(image.pixels[4], Color32::TRANSPARENT);
        assert_eq!(
            art.painted(None).pixels[0],
            Color32::from_rgb(133, 183, 23),
            "as drawn"
        );
    }

    #[test]
    fn gradients_run_across_each_icon_and_leave_warnings_alone() {
        let palette = Palette::new(Swatches::COASTAL, Mode::Light);
        let (red, blue) = (Rgba8([255, 0, 0, 255]), Rgba8([0, 0, 255, 255]));
        let gradient = Gradient {
            stops: vec![red, blue],
            angle: 0.0,
            animate: false,
            speed: 1.0,
        };
        let mut skin = IconSkin {
            tint: IconTint::Gradient,
            gradient,
            ..IconSkin::default()
        };
        let white = shades(&[255u8; 4 * 64]);
        let row = |skin: &IconSkin, state, now| {
            let colors = IconColors::new(&palette, skin, self::white(), Some(now));
            recolor(&white, [64, 1], &colors.tint(state, palette.hmd).unwrap()).pixels
        };
        let still = row(&skin, IconState::Ready, 0.0);
        assert!(
            still[0].r() > 250 && still[63].b() > 250,
            "{:?} … {:?}",
            still[0],
            still[63]
        );
        assert!(
            still
                .windows(2)
                .all(|w| w[1].b() >= w[0].b() && w[1].r() <= w[0].r()),
            "red fades to blue from left to right"
        );
        assert_eq!(
            row(&skin, IconState::Ready, 1.0),
            still,
            "colors that don't move"
        );
        assert_eq!(row(&skin, IconState::ReadyLow, 0.0), vec![palette.warn; 64]);
        assert!(IconColors::new(&palette, &skin, self::white(), Some(0.0))
            .repaint_after()
            .is_none());

        skin.gradient.animate = true;
        assert_ne!(
            row(&skin, IconState::Ready, 1.0),
            row(&skin, IconState::Ready, 2.0),
            "moving colors"
        );
        let colors = IconColors::new(&palette, &skin, self::white(), Some(0.0));
        assert!(colors.repaint_after().is_some());
        assert!(colors
            .tint(IconState::Ready, palette.hmd)
            .unwrap()
            .is_moving());
        assert!(
            !colors
                .tint(IconState::ReadyLow, palette.hmd)
                .unwrap()
                .is_moving(),
            "a warning stands still"
        );
        let still = IconColors::new(&palette, &skin, self::white(), None);
        assert!(still.repaint_after().is_none(), "no time, no movement");
        assert!(!still
            .tint(IconState::Ready, palette.hmd)
            .unwrap()
            .is_moving());
    }

    #[test]
    fn original_colors_leave_the_drivers_art_as_drawn() {
        let palette = Palette::new(Swatches::COASTAL, Mode::Light);
        let skin = IconSkin {
            tint: IconTint::Original,
            ..IconSkin::default()
        };
        for colors in [
            IconColors::new(&palette, &skin, white(), None),
            IconColors::adapted(&palette, &skin, white(), None),
        ] {
            assert!(colors.tint(IconState::Ready, palette.hmd).is_none());
            assert_eq!(colors.glyph(IconState::Ready, palette.hmd, &DeviceIcon::default()), palette.hmd);
        }
        let theme = IconSkin {
            tint: IconTint::Theme,
            ..IconSkin::default()
        };
        let colors = IconColors::new(&palette, &theme, white(), None);
        assert_eq!(
            colors
                .tint(IconState::Ready, palette.hmd)
                .unwrap()
                .colors
                .as_ref(),
            [c(palette.swatches.slate)]
        );
        assert_eq!(
            colors.glyph(IconState::Ready, palette.hmd, &DeviceIcon::default()),
            c(palette.swatches.slate)
        );
    }

    #[test]
    fn a_device_that_is_off_is_seen_on_dark_cards_as_well() {
        let palette = Palette::new(Swatches::COASTAL, Mode::Dark);
        let skin = IconSkin {
            tint: IconTint::Original,
            ..IconSkin::default()
        };
        let art = IconArt::new(&Rgba {
            width: 1,
            height: 1,
            pixels: vec![18, 18, 20, 255],
        });
        let as_drawn = Color32::from_rgb(18, 18, 20);
        let off = |colors: &IconColors| {
            art.painted(colors.tint(IconState::Off, palette.hmd).as_ref())
                .pixels[0]
        };
        // The dashboard's rows, and Night tide's cards.
        for back in [
            Color32::from_rgb(23, 29, 37),
            Color32::from_rgb(54, 66, 67),
        ] {
            let colors = IconColors::adapted(&palette, &skin, Ground::of(back), None);
            let contrast = contrast_ratio(rgb(off(&colors)), rgb(back));
            assert!(contrast >= SEEN - 0.1, "on {back:?}: {contrast:.2}");
            for state in IconState::ALL {
                let drawn = colors.tint(state, palette.hmd).is_none();
                assert_eq!(drawn, state != IconState::Off, "{state:?}");
            }
            let status_window = IconColors::new(&palette, &skin, Ground::of(back), None);
            assert_eq!(off(&status_window), as_drawn, "the user's own choice");
        }
        let light = IconColors::adapted(&palette, &skin, white(), None);
        assert_eq!(off(&light), as_drawn);
    }

    #[test]
    fn icons_can_show_the_color_of_the_devices_role() {
        let palette = Palette::new(Swatches::COASTAL, Mode::Light);
        let skin = IconSkin {
            tint: IconTint::Role,
            ..IconSkin::default()
        };
        let colors = IconColors::new(&palette, &skin, white(), None);
        let color = |state, role: Rgb| colors.tint(state, c(role)).unwrap().colors[0];
        let (blue, pale) = (Rgb(20, 60, 160), Rgb(250, 240, 200));
        assert_eq!(color(IconState::Ready, blue), c(blue));
        assert_ne!(
            color(IconState::Ready, pale),
            c(pale),
            "a color that can't be seen on the background is changed"
        );
        assert_eq!(color(IconState::ReadyLow, blue), palette.warn);
    }

    #[test]
    fn colors_chosen_for_another_background_are_seen_on_this_one() {
        // Black to white and see-through: some of it is lost on any ground.
        let stops = vec![
            Rgba8([0, 0, 0, 255]),
            Rgba8([255; 4]),
            Rgba8([255, 0, 128, 40]),
            Rgba8([128, 128, 128, 255]),
        ];
        let gradient = Gradient {
            stops: stops.clone(),
            animate: true,
            ..Gradient::default()
        };
        for mode in [Mode::Light, Mode::Dark] {
            let palette = Palette::new(Swatches::COASTAL, mode);
            for gray in [0, 24, 60, 110, 148, 149, 200, 255] {
                let ground = Ground::of(Color32::from_gray(gray));
                let check = |skin: &IconSkin| {
                    let colors = IconColors::adapted(&palette, skin, ground, Some(3.0));
                    let tint = |state| colors.tint(state, palette.hmd).unwrap().colors.into_owned();
                    for color in IconState::ALL.into_iter().flat_map(tint) {
                        assert_eq!(color.a(), 255);
                        let contrast = contrast_ratio(rgb(color), rgb(ground.back));
                        assert!(
                            contrast >= SEEN - 0.1,
                            "{color:?} on {gray} with {:?}: {contrast:.2}",
                            skin.tint
                        );
                    }
                };
                check(&IconSkin {
                    tint: IconTint::Gradient,
                    gradient: gradient.clone(),
                    ..IconSkin::default()
                });
                check(&IconSkin {
                    tint: IconTint::Theme,
                    ..IconSkin::default()
                });
                for color in &stops {
                    check(&IconSkin {
                        tint: IconTint::Custom,
                        color: *color,
                        ..IconSkin::default()
                    });
                }
            }
        }
        // What can be seen stays exactly as it was chosen.
        let palette = Palette::new(Swatches::COASTAL, Mode::Light);
        let pink = Rgba8([200, 0, 100, 255]);
        let skin = IconSkin {
            tint: IconTint::Custom,
            color: pink,
            ..IconSkin::default()
        };
        let colors = IconColors::adapted(&palette, &skin, white(), None);
        assert_eq!(
            colors
                .tint(IconState::Ready, palette.hmd)
                .unwrap()
                .colors
                .as_ref(),
            [pink.color32()]
        );
    }

    #[test]
    fn tints_are_told_apart() {
        let palette = Palette::new(Swatches::COASTAL, Mode::Light);
        let skin = IconSkin {
            tint: IconTint::Gradient,
            ..IconSkin::default()
        };
        let turned = IconSkin {
            gradient: Gradient {
                angle: 200.0,
                ..skin.gradient.clone()
            },
            ..skin.clone()
        };
        let key = |skin: &IconSkin, state| {
            IconColors::new(&palette, skin, white(), None)
                .tint(state, palette.hmd)
                .unwrap()
                .key()
        };
        assert_eq!(
            key(&skin, IconState::Ready),
            key(&skin, IconState::Searching)
        );
        assert_ne!(key(&skin, IconState::Ready), key(&skin, IconState::Off));
        assert_ne!(key(&skin, IconState::Ready), key(&turned, IconState::Ready));
        assert_eq!(
            key(&skin, IconState::Off),
            key(&turned, IconState::Off),
            "one color has no direction"
        );
    }

    #[test]
    fn a_devices_own_icon_counts_more_than_its_kinds() {
        let mut skin = IconSkin::default();
        let kind = DeviceIcon {
            picture: Some("C:/a.png".into()),
            shape: Some(Shape::Circle),
            recolor: Some(true),
            scale: Some(9.0),
            ..Default::default()
        };
        skin.kinds.insert(IconKind::BaseStation, kind.clone());
        skin.devices.insert("LHB-00000001".into(), DeviceIcon { picture: Some("C:/b.png".into()), ..Default::default() });
        skin.devices.insert("LHB-00000002".into(), DeviceIcon { color: Some(Rgba8([1, 2, 3, 255])), ..Default::default() });
        let own = |serial| skin.own(IconKind::BaseStation2, serial);
        assert_eq!(own("LHB-00000003"), kind, "both generations of base stations are one kind");
        let other = own("LHB-00000001");
        assert_eq!((other.picture, other.shape, other.recolor), (Some("C:/b.png".into()), None, None), "the cut belongs to the other picture");
        let colored = own("LHB-00000002");
        assert_eq!((colored.picture.clone(), colored.color), (kind.picture.clone(), Some(Rgba8([1, 2, 3, 255]))));
        assert_eq!(colored.scale(), 2.0);

        skin.kinds.insert(IconKind::Tracker, DeviceIcon { scale: Some(f32::NAN), ..Default::default() });
        skin.tidy();
        assert_eq!(skin.kinds.keys().collect::<Vec<_>>(), [&IconKind::BaseStation]);
        assert_eq!(skin.kinds[&IconKind::BaseStation].scale, Some(2.0));
    }

    #[test]
    fn single_icons_survive_being_written_and_read() {
        let mut skin = IconSkin::default();
        let icon = DeviceIcon { picture: Some("C:/own icons/ä.png".into()), animation: Some(IconAnimation::Bob), ..Default::default() };
        skin.kinds.insert(IconKind::LeftController, icon.clone());
        skin.devices.insert("LHR-00000001".into(), DeviceIcon { shape: Some(Shape::Rounded), ..icon });
        let text = toml::to_string_pretty(&skin).unwrap();
        assert_eq!(toml::from_str::<IconSkin>(&text).unwrap(), skin, "{text}");
        assert!(!toml::to_string_pretty(&IconSkin::default()).unwrap().contains("picture"));
    }

    #[test]
    fn a_picture_keeps_its_colors_and_shows_the_state_in_other_ways() {
        let palette = Palette::default();
        let skin = IconSkin { tint: IconTint::Theme, ..IconSkin::default() };
        let colors = IconColors::new(&palette, &skin, Ground::of(Color32::WHITE), None);
        let own = DeviceIcon { picture: Some("C:/a.png".into()), ..Default::default() };
        let art = IconArt::new(&Rgba { width: 20, height: 20, pixels: [200, 40, 90, 255].repeat(400) });
        let shown = |state| art.coated(&colors.coat(state, palette.hmd, &own, true));
        let (corner, middle) = (15 * 20 + 15, 5 * 20 + 5);
        let on = shown(IconState::Ready);
        assert!(on.pixels.iter().all(|pixel| *pixel == Color32::from_rgb(200, 40, 90)));
        let off = shown(IconState::Off).pixels[middle].to_srgba_unmultiplied();
        assert!(off[0].abs_diff(off[1]) <= 2 && off[1].abs_diff(off[2]) <= 2 && off[3] < 140, "{off:?}");
        for (state, dot) in [(IconState::ReadyLow, palette.warn), (IconState::NotReady, palette.bad)] {
            let image = shown(state);
            assert_eq!((image.pixels[middle], image.pixels[corner]), (on.pixels[middle], dot), "{state:?}");
        }
        // Where the picture is gone, the driver's icon is colored as usual.
        assert!(matches!(colors.coat(IconState::Ready, palette.hmd, &own, false), Coat::Tint(_)));
        let recolored = DeviceIcon { recolor: Some(true), color: Some(Rgba8([9, 8, 7, 255])), ..own };
        let coat = colors.coat(IconState::Ready, palette.hmd, &recolored, true);
        assert_eq!(art.coated(&coat).pixels[middle], Color32::from_rgb(9, 8, 7));
        let original = IconSkin { tint: IconTint::Original, ..skin.clone() };
        let colors = IconColors::new(&palette, &original, Ground::of(Color32::WHITE), None);
        assert!(matches!(colors.coat(IconState::Ready, palette.hmd, &DeviceIcon::default(), false), Coat::Drawn));
    }
}
