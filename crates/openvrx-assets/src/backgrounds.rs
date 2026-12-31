//! The backgrounds: pictures of a place all around the user, shown while no
//! application draws a world.
//!
//! They are OpenVRX's own, made by the scripts in `assets/surroundings/make`,
//! and part of the program, so they are there on every PC, with or without
//! SteamVR.  Instead of them the user can choose a picture of their own.

use std::path::{Path, PathBuf};

use crate::{AssetError, Rgba};

/// One of OpenVRX's backgrounds.
#[derive(Debug, PartialEq, Eq)]
pub struct Background {
    /// Its name, such as `aurora`: what the settings keep
    /// (`openvrx_config::headset::BACKGROUNDS`).
    pub name: &'static str,
    /// A name to show, such as "Aurora".
    pub title: &'static str,
    /// The picture, twice as wide as high: a JPEG file.
    pub picture: &'static [u8],
    /// A small picture of what is ahead in it, 4:3: a JPEG file.
    pub thumbnail: &'static [u8],
}

/// The background `name` with its files.
macro_rules! background {
    ($name:literal, $title:literal) => {
        Background {
            name: $name,
            title: $title,
            picture: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/surroundings/", $name, ".jpg")),
            thumbnail: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/surroundings/", $name, "_small.jpg")),
        }
    };
}

/// Every background, the default first.
pub static BACKGROUNDS: [Background; 6] = [
    background!("aurora", "Aurora"),
    background!("mountain_night", "Mountain night"),
    background!("quiet_horizon", "Quiet horizon"),
    background!("blue_hour", "Blue hour"),
    background!("dunes", "Dunes at dusk"),
    background!("morning_mist", "Morning mist"),
];

impl Background {
    /// The background `name`, if it is one of these.
    pub fn named(name: &str) -> Option<&'static Background> {
        BACKGROUNDS.iter().find(|background| background.name == name)
    }
}

/// A picture that can be all around the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picture {
    /// A file of the user's.
    Own(PathBuf),
    /// One of [`BACKGROUNDS`].
    Included(&'static Background),
}

impl From<PathBuf> for Picture {
    fn from(path: PathBuf) -> Self {
        Picture::Own(path)
    }
}

impl Picture {
    /// The background `name`, if it is one of OpenVRX's.
    pub fn included(name: &str) -> Option<Picture> {
        Background::named(name).map(Picture::Included)
    }

    /// Read and decode it, which takes a moment: not for a thread that draws.
    pub fn load(&self) -> Result<Rgba, AssetError> {
        match self {
            Picture::Own(path) => Rgba::load(path),
            Picture::Included(background) => Rgba::decode(background.picture, Path::new(background.name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Light of a pixel, 0 to 255.
    fn at(image: &Rgba, x: u32, y: u32) -> [i32; 3] {
        let i = (y as usize * image.width as usize + x as usize) * 4;
        [0, 1, 2].map(|c| i32::from(image.pixels[i + c]))
    }

    #[test]
    fn every_background_is_a_whole_calm_panorama_without_a_seam() {
        for background in &BACKGROUNDS {
            let image = Picture::Included(background).load().unwrap();
            assert_eq!((image.width, image.height), (6144, 3072), "{}", background.name);
            // The left and the right edge meet behind the user: they differ no
            // more than two columns beside them, where blocks of the JPEG meet
            // as well.
            let differ = |a: u32, b: u32| {
                (0..image.height).map(|y| std::iter::zip(at(&image, a, y), at(&image, b, y)).map(|(a, b)| (a - b).abs()).sum::<i32>()).sum::<i32>()
            };
            let (seam, inside) = (differ(image.width - 1, 0), differ(15, 16).max(differ(image.width - 17, image.width - 16)));
            assert!(seam * 2 < inside * 3, "{}: {seam} at the seam, {inside} elsewhere", background.name);
            // Straight up and down everything is one place, but for the grain.
            for row in [0, image.height - 1] {
                let columns = (0..image.width).step_by(16).map(|x| at(&image, x, row)[1]);
                let (low, high) = (columns.clone().min().unwrap(), columns.max().unwrap());
                assert!(high - low < 16, "{}: from {low} to {high} in row {row}", background.name);
            }
            // Nor does light that differs from side to side run together in a
            // point there: around it, every direction is about as light.
            for (degrees, most) in [(2, 2), (5, 4)] {
                let row = image.height * degrees / 180;
                let sector = |sector: u32| {
                    let points = (row - 8..row + 8).flat_map(|y| (0..image.width / 24).map(move |x| (x, y)));
                    let mut light: Vec<i32> = points.map(|(x, y)| at(&image, sector * image.width / 24 + x, y)[1]).collect();
                    // The middle one: a star doesn't count.
                    light.sort_unstable();
                    light[light.len() / 2]
                };
                let (low, high) = ((0..24).map(sector).min().unwrap(), (0..24).map(sector).max().unwrap());
                assert!(high - low <= most, "{}: from {low} to {high} around the top, {degrees} degrees from it", background.name);
            }
            // Dark enough for the dashboard, and nowhere empty.
            let mean = |rows: std::ops::Range<u32>| {
                let points: Vec<i32> = rows.step_by(16).flat_map(|y| (0..image.width).step_by(16).map(move |x| (x, y))).map(|(x, y)| at(&image, x, y)[1]).collect();
                points.iter().sum::<i32>() / points.len() as i32
            };
            let (sky, ground) = (mean(0..image.height / 2), mean(image.height / 2..image.height));
            assert!((5..110).contains(&sky) && (5..80).contains(&ground), "{}: sky {sky}, ground {ground}", background.name);
            // The ground close to the user is plain, and not black: when the
            // picture has a size it lies on the floor, and whatever stood there
            // would be smeared over it.  These are blocks of 64 points, about a
            // degree wide, from 45 degrees down.
            let mut above: Vec<i32> = Vec::new();
            for y in (image.height * 3 / 4..image.height).step_by(16) {
                let block = |x: u32| (0..64).map(|i| at(&image, (x + i % 8 * 2) % image.width, y + i / 8 * 2)[1]).sum::<i32>();
                let row: Vec<i32> = (0..=image.width).step_by(16).map(block).collect();
                let beside = row.windows(2).map(|pair| (pair[0] - pair[1]).abs()).max().unwrap();
                let below = std::iter::zip(&row, &above).map(|(a, b)| (a - b).abs()).max().unwrap_or(0);
                let darkest = *row.iter().min().unwrap();
                assert!(beside.max(below) < 2 * 64 && darkest > 20 * 64, "{}: {beside} beside, {below} below, {darkest} in row {y}", background.name);
                above = row;
            }
        }
    }

    #[test]
    fn small_pictures_are_small_and_everything_fits_into_the_program() {
        for background in &BACKGROUNDS {
            let small = Rgba::decode(background.thumbnail, Path::new("small.jpg")).unwrap();
            assert_eq!((small.width, small.height), (448, 336), "{}", background.name);
            assert!(background.picture.len() <= 1_800_000, "{} has {} bytes", background.name, background.picture.len());
        }
        let all: usize = BACKGROUNDS.iter().map(|b| b.picture.len() + b.thumbnail.len()).sum();
        assert!(all < 10_000_000, "{all} bytes");
    }

    #[test]
    fn a_background_is_found_by_its_name_only() {
        assert_eq!(Picture::included("aurora"), Some(Picture::Included(&BACKGROUNDS[0])));
        assert_eq!((Picture::included(""), Picture::included("aurorasky.png")), (None, None));
        assert!(Picture::from(PathBuf::from("no such picture.jpg")).load().is_err());
    }

    /// How long a background takes until it can be given to the graphics card:
    /// `cargo test -p openvrx-assets --release -- --ignored --nocapture`.
    /// `OVX_PANORAMA` may name a picture to compare them with.
    #[test]
    #[ignore = "a measurement"]
    fn how_long_they_take() {
        let own = std::env::var_os("OVX_PANORAMA").map(|path| ("yours", Picture::Own(path.into())));
        for (name, picture) in BACKGROUNDS.iter().map(|b| (b.name, Picture::Included(b))).chain(own) {
            let begun = std::time::Instant::now();
            let image = picture.load().unwrap();
            println!("{name}: {:?} for {} x {}", begun.elapsed(), image.width, image.height);
        }
    }
}
