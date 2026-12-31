//! A skin's background under many small lines of text.
//!
//! The status window has little text, and how much of a picture or of the
//! desktop shows behind it is the user's choice.  A menu is full of small
//! text, and every line of it has to be read wherever it lies, on the
//! brightest place of the background as on the darkest.  So what is too
//! see-through gets its own color below it.  A picture, and a gradient with
//! strong contrasts, gets a white or black veil under the text, as pictures
//! have one in the window, only as thick as this takes.  Most backgrounds
//! need neither, and look the same as in the window.

use egui::Color32;
use openvrx_brand::color::{contrast_ratio, Mode, Rgb};
use openvrx_brand::look::Look;
use openvrx_brand::theme::{c, mix, rgb, with_alpha};

use super::ink::DESKTOP;
use super::paint::picture_veil;
use super::{BackgroundCache, FillKind, ImageFit, Ink, Skin};

/// Least contrast of the text with any place of the background.
const EVERYWHERE: f32 = 4.5;
/// The least opacity, whatever the window's: the words of a window behind it
/// would get in between its own.
const OPACITY: f32 = 0.88;

/// What is painted below and over a skin's background, and the colors of what
/// is on it.
pub struct SmallText {
    pub ink: Ink,
    /// Below the background.
    pub under: Color32,
    /// Between the background and the text.
    pub veil: Color32,
    /// The colors between which every place of all this is.
    places: Vec<Color32>,
}

impl SmallText {
    /// For `skin` with the picture that `background` found last.
    pub fn new(skin: &Skin, background: &BackgroundCache, look: &Look) -> SmallText {
        let ink = Ink::new(skin, background, look);
        // What is missing until it is as opaque as it has to be.
        let there = skin.opacity * skin.background.least_opacity();
        let missing = if there < OPACITY { 1.0 - (1.0 - OPACITY) / (1.0 - there) } else { 0.0 };
        let under = with_alpha(ink.back, missing);
        let places = places(skin, background, look.mode == Mode::Dark, c(Rgb::from_linear(DESKTOP)).blend(under));

        let contrast = |back: Color32| contrast_ratio(rgb(ink.text), rgb(back));
        let veil = if contrast(Color32::BLACK) > contrast(Color32::WHITE) { Color32::BLACK } else { Color32::WHITE };
        // Where the text is the hardest to read under a veil this thick.
        let worst = |thick: f32| {
            let seen = places.iter().map(|place| mix(*place, veil, thick));
            seen.min_by(|a, b| contrast(*a).total_cmp(&contrast(*b))).unwrap_or(ink.back)
        };
        let thick = (0..=50u8).map(|i| f32::from(i) / 50.0).find(|thick| contrast(worst(*thick)) >= EVERYWHERE).unwrap_or(1.0);
        let back = if thick > 0.0 { worst(thick) } else { ink.back };
        SmallText {
            ink: Ink { dim: mix(ink.text, back, 0.35), back, ..ink },
            under,
            veil: with_alpha(veil, thick),
            places: places.iter().map(|place| mix(*place, veil, thick)).collect(),
        }
    }

    /// The least contrast of `color`, which may be see-through, with any place
    /// it can lie on.
    pub fn contrast(&self, color: Color32) -> f32 {
        let contrast = |place: &Color32| contrast_ratio(rgb(place.blend(color)), rgb(*place));
        self.places.iter().map(contrast).fold(f32::INFINITY, f32::min)
    }
}

/// The colors between which every place of the background is, painted over
/// `behind`.
fn places(skin: &Skin, background: &BackgroundCache, dark_mode: bool, behind: Color32) -> Vec<Color32> {
    let bg = &skin.background;
    let over = |below: Color32, color: Color32| below.blend(with_alpha(color, skin.opacity));
    let mut stops = bg.gradient.stops.iter().map(|stop| stop.color32());
    match bg.kind {
        FillKind::Linear | FillKind::Radial => stops.map(|stop| over(behind, stop)).collect(),
        FillKind::Image if background.picture_average().is_some() => {
            // Nobody knows what is on a picture.
            let beside = stops.next().filter(|_| bg.fit == ImageFit::Contain);
            let shown = [Color32::BLACK, Color32::WHITE].into_iter().chain(beside);
            shown.map(|color| over(over(behind, color), picture_veil(bg, dark_mode))).collect()
        }
        FillKind::Solid | FillKind::Image => stops.take(1).map(|stop| over(behind, stop)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use openvrx_brand::color::Swatches;
    use openvrx_brand::look::Corners;

    use super::*;
    use crate::skin::{Background, Basis, Gradient, Rgba8};
    use crate::themes::built_in;

    fn look(mode: Mode) -> Look {
        Look { mode, ..Look::default() }
    }

    /// The least contrasts of the text and of the icons of a menu with this
    /// background, and how thick the veil is.
    fn read(skin: &Skin, background: &BackgroundCache, look: &Look) -> (f32, f32, f32) {
        let small = SmallText::new(skin, background, look);
        let p = small.ink.palette(look);
        (small.contrast(p.text_strong), small.contrast(p.accent_text), f32::from(small.veil.a()) / 255.0)
    }

    #[test]
    fn menus_of_every_theme_look_like_the_window_and_can_be_read() {
        let mut skins: Vec<(String, Skin, Look)> = Vec::new();
        for theme in built_in(&Skin::default()) {
            let look = theme.look.unwrap();
            skins.push((theme.name, theme.skin.unwrap(), look));
        }
        for dark in [false, true] {
            for (name, skin) in Skin::presets(&Basis { swatches: Swatches::COASTAL, dark, corners: Corners::Soft }) {
                skins.push((name.to_owned(), skin, look(if dark { Mode::Dark } else { Mode::Light })));
            }
        }
        for (name, skin, look) in skins {
            for mode in [Mode::Light, Mode::Dark] {
                let (text, icons, veil) = read(&skin, &BackgroundCache::default(), &Look { mode, ..look.clone() });
                assert_eq!(veil, 0.0, "{name} in {mode:?} has a veil");
                assert!(text >= EVERYWHERE && icons >= 2.9, "{name} in {mode:?}: text {text:.2}, icons {icons:.2}");
            }
        }
    }

    #[test]
    fn a_gradient_from_black_to_white_can_be_read_everywhere() {
        let stops = |colors: &[[u8; 4]]| colors.iter().map(|color| Rgba8(*color)).collect::<Vec<_>>();
        for stops in [
            stops(&[[0, 0, 0, 255], [255, 255, 255, 255]]),
            stops(&[[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]),
            // Between dark and light, and hardly there.
            stops(&[[128, 128, 128, 255], [135, 135, 135, 255]]),
            stops(&[[20, 20, 20, 40], [250, 250, 250, 40]]),
        ] {
            let background = Background { kind: FillKind::Linear, gradient: Gradient { stops: stops.clone(), ..Gradient::default() }, ..Background::default() };
            for text in [None, Some(Rgba8([255; 4])), Some(Rgba8([0, 0, 0, 255])), Some(Rgba8([200, 40, 40, 255]))] {
                let skin = Skin { background: background.clone(), text, ..Skin::default() };
                for mode in [Mode::Light, Mode::Dark] {
                    let (text, _, veil) = read(&skin, &BackgroundCache::default(), &look(mode));
                    // It can still be seen, also below a color of the user's.
                    let least = if skin.text.is_none() { 0.4 } else { 0.05 };
                    assert!(text >= EVERYWHERE - 0.1 && 1.0 - veil >= least, "{stops:?}, {:?}, {mode:?}: {text:.2} with {veil:.2}", skin.text);
                }
            }
        }
    }

    #[test]
    fn a_picture_can_be_seen_behind_a_menu_that_can_be_read() {
        let dir = std::env::temp_dir().join(format!("openvrx-veil-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for gray in [10, 130, 245] {
            let path = dir.join(format!("{gray}.png"));
            let picture = openvrx_brand::raster::Image { width: 8, height: 8, rgba: [gray, gray, gray, 255].repeat(64) };
            std::fs::write(&path, openvrx_brand::ico::encode_png(&picture).unwrap()).unwrap();
            for (dim, fit) in [(0.0, ImageFit::Cover), (0.5, ImageFit::Contain)] {
                let background = Background { kind: FillKind::Image, image: Some(path.clone()), dim, fit, ..Background::default() };
                let (ctx, mut cache, begun) = (egui::Context::default(), BackgroundCache::default(), Instant::now());
                while cache.picture_average().is_none() {
                    assert!(begun.elapsed() < Duration::from_secs(20), "{:?}", cache.picture_error());
                    cache.find_picture(&ctx, &background);
                    std::thread::sleep(Duration::from_millis(5));
                }
                let skin = Skin { background, ..Skin::default() };
                for mode in [Mode::Light, Mode::Dark] {
                    // The dark and the bright places of any picture.
                    let (text, _, veil) = read(&skin, &cache, &look(mode));
                    assert!(text >= EVERYWHERE - 0.1 && 1.0 - veil >= 0.4, "{gray} at {dim} in {mode:?}: {text:.2} with {veil:.2}");
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
