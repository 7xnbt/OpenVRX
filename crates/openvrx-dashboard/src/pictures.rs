//! Reads the pictures of applications on a thread of its own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Color32, ColorImage};

/// How large a picture is needed.  Larger ones are made smaller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// For lists; nothing shows them larger.
    List,
    /// Upright covers, as wide as the largest tiles.
    Cover,
    /// The wide pictures of a game's launch, which fill the panel.
    Wide,
}

impl Size {
    /// The most pixels across.
    fn width(self) -> u32 {
        match self {
            Size::List => 640,
            Size::Cover => 360,
            Size::Wide => 1600,
        }
    }
}

/// A file that claims to be larger than this isn't a picture for a library.
const MOST_PIXELS: u32 = 16_384;

/// A picture that was read.
pub struct Loaded {
    /// The application it belongs to.
    pub key: String,
    /// The file it was read from.
    path: PathBuf,
    /// The picture and its average colour; `None` when it can't be read.
    pub picture: Option<(ColorImage, Color32)>,
}

/// The thread that reads pictures.  It ends when this is dropped.
pub struct Loader {
    wanted: Sender<(String, PathBuf, u32)>,
    loaded: Receiver<Loaded>,
    /// The file that was asked for last, by application.
    latest: RefCell<HashMap<String, PathBuf>>,
}

impl Loader {
    /// Start it.
    pub fn start() -> std::io::Result<Self> {
        let (wanted, requests) = mpsc::channel::<(String, PathBuf, u32)>();
        let (results, loaded) = mpsc::channel();
        std::thread::Builder::new().name("pictures".into()).spawn(move || {
            for (key, path, width) in requests {
                let picture = read(&path, width).inspect_err(|error| tracing::debug!(%error, path = %path.display(), "picture not read")).ok();
                if results.send(Loaded { key, path, picture }).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self { wanted, loaded, latest: RefCell::default() })
    }

    /// Read a picture.  It comes out of [`Loader::next`].
    pub fn read(&self, key: &str, path: &str, size: Size) {
        self.latest.borrow_mut().insert(key.to_owned(), path.into());
        // Fails only when the thread is gone; the picture is just missing
        // then.
        let _ = self.wanted.send((key.to_owned(), path.into(), size.width()));
    }

    /// A picture is another file now, or none: what is being read for it
    /// doesn't count any more.
    pub fn forget(&self, key: &str) {
        self.latest.borrow_mut().remove(key);
    }

    /// A picture that is ready.
    pub fn next(&self) -> Option<Loaded> {
        let latest = self.latest.borrow();
        self.loaded.try_iter().find(|loaded| latest.get(&loaded.key) == Some(&loaded.path))
    }
}

fn read(path: &Path, width: u32) -> image::ImageResult<(ColorImage, Color32)> {
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(MOST_PIXELS), Some(MOST_PIXELS));
    reader.limits(limits);
    let picture = reader.decode()?;
    let picture = if picture.width() > width || picture.height() > 2 * width { picture.thumbnail(width, 2 * width) } else { picture };
    let pixels = picture.to_rgba8();
    let size = [pixels.width() as usize, pixels.height() as usize];
    let average = average(pixels.as_raw());
    Ok((ColorImage::from_rgba_unmultiplied(size, pixels.as_raw()), average))
}

/// The average colour of what can be seen.
fn average(pixels: &[u8]) -> Color32 {
    let (mut sum, mut weight) = ([0_u64; 3], 0_u64);
    for pixel in pixels.chunks_exact(4) {
        let alpha = u64::from(pixel[3]);
        weight += alpha;
        for (sum, value) in sum.iter_mut().zip(pixel) {
            *sum += u64::from(*value) * alpha;
        }
    }
    let [r, g, b] = sum.map(|s| (s / weight.max(1)) as u8);
    Color32::from_rgb(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn pictures_are_read_made_smaller_and_missing_ones_reported() {
        let folder = std::env::temp_dir().join(format!("openvrx-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("large.png");
        image::RgbaImage::from_pixel(1280, 600, image::Rgba([200, 100, 50, 255])).save(&file).unwrap();
        let broken = folder.join("broken.png");
        std::fs::write(&broken, b"not a picture").unwrap();

        let loader = Loader::start().unwrap();
        loader.read("large", &file.to_string_lossy(), Size::List);
        loader.read("broken", &broken.to_string_lossy(), Size::List);
        loader.read("missing", &folder.join("missing.png").to_string_lossy(), Size::List);
        let deadline = Instant::now() + Duration::from_secs(10);
        let next = || loop {
            assert!(Instant::now() < deadline, "the pictures aren't read");
            match loader.next() {
                Some(loaded) => return loaded,
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        let large = next();
        let (picture, average) = large.picture.expect("it is a picture");
        assert_eq!((large.key.as_str(), picture.size), ("large", [640, 300]));
        assert!(average.r().abs_diff(200) < 3 && average.g().abs_diff(100) < 3 && average.b().abs_diff(50) < 3, "{average:?}");
        for key in ["broken", "missing"] {
            let loaded = next();
            assert!(loaded.key == key && loaded.picture.is_none());
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_picture_that_was_replaced_while_it_was_read_never_shows_up() {
        let folder = std::env::temp_dir().join(format!("openvrx-pictures-late-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = |name: &str, width: u32| {
            let path = folder.join(name);
            image::RgbaImage::from_pixel(width, 10, image::Rgba([9, 9, 9, 255])).save(&path).unwrap();
            path.to_string_lossy().into_owned()
        };
        let (old, new) = (file("old.png", 20), file("new.png", 30));
        let loader = Loader::start().unwrap();
        loader.read("changed", &old, Size::List);
        loader.read("taken back", &old, Size::List);
        loader.forget("changed");
        loader.forget("taken back");
        loader.read("changed", &new, Size::List);
        loader.read("last", &old, Size::List);
        let (deadline, mut seen) = (Instant::now() + Duration::from_secs(10), Vec::new());
        while seen.len() < 2 {
            assert!(Instant::now() < deadline, "the pictures aren't read");
            match loader.next() {
                Some(loaded) => seen.push((loaded.key, loaded.picture.unwrap().0.size[0])),
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        assert_eq!(seen, [("changed".to_owned(), 30), ("last".to_owned(), 20)]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn what_is_transparent_has_no_colour() {
        assert_eq!(average(&[10, 20, 30, 255, 250, 250, 250, 0]), Color32::from_rgb(10, 20, 30));
        assert_eq!(average(&[]), Color32::BLACK);
    }
}
