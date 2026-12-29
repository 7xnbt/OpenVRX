//! Pictures of the user's in place of icons and of games' covers.
//!
//! Any picture can be one: [`import`] reads it, cuts off its empty border,
//! makes it as large as an icon can ever be shown, and keeps it as a PNG in
//! OpenVRX's own folder.  So the icon stays when the original is moved or
//! deleted, and whoever shows it reads a small file of a known kind.
//! [`load`] gives it at the size and in the shape it is shown in.
//! [`import_cover`] does the same for the picture of a game, which is larger
//! and stays whole.

use std::path::{Path, PathBuf};

pub use openvrx_brand::own_icon::Shape;

use crate::{AssetError, Rgba};

/// The longest side of a kept picture in pixels.
pub const SIDE: u32 = 512;
/// The longest side of a kept cover in pixels.
pub const COVER_SIDE: u32 = 1280;
/// How much wider than high an icon can be.
const WIDEST: u32 = 3;
/// Less opaque pixels at the border count as empty.
#[cfg(any(test, feature = "own-pictures"))]
const EMPTY: u8 = 8;

/// A picture and how it is cut.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OwnPicture {
    /// The file.
    pub path: PathBuf,
    /// Its outline.
    pub shape: Shape,
}

/// Where the pictures are kept, inside OpenVRX's folder for settings.
pub fn folder(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("icons")
}

/// Where the pictures of games are kept, inside the same folder.
pub fn covers_folder(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("covers")
}

/// The picture for an icon of `height` pixels.  A very wide one gets lower
/// instead of taking the place of others.
pub fn load(picture: &OwnPicture, height: u32) -> Result<Rgba, AssetError> {
    let image = Rgba::load(&picture.path)?;
    if image.width == 0 || image.height == 0 {
        return Err(AssetError::parse(&picture.path, "the picture is empty"));
    }
    let height = height.max(1);
    Ok(match picture.shape {
        Shape::Whole => {
            let scale = (f64::from(height) / f64::from(image.height)).min(f64::from(height * WIDEST) / f64::from(image.width));
            let side = |of: u32| ((f64::from(of) * scale).round() as u32).max(1);
            image.resized(side(image.width), side(image.height))
        }
        shape => {
            let mut square = middle(&image).resized(height, height);
            cut(&mut square, shape.radius());
            square
        }
    })
}

/// The largest square in the middle.
fn middle(image: &Rgba) -> Rgba {
    let side = image.width.min(image.height);
    part(image, (image.width - side) / 2, (image.height - side) / 2, side, side)
}

/// A part of an image; it has to lie inside.
fn part(image: &Rgba, left: u32, top: u32, width: u32, height: u32) -> Rgba {
    let row = |y: u32| {
        let start = (y as usize * image.width as usize + left as usize) * 4;
        &image.pixels[start..start + width as usize * 4]
    };
    Rgba { width, height, pixels: (top..top + height).flat_map(row).copied().collect() }
}

/// Make the corners of a square round; `radius` is in parts of its side.
fn cut(image: &mut Rgba, radius: f32) {
    let (width, half) = (image.width as usize, image.width as f32 / 2.0);
    let radius = radius * image.width as f32;
    for (i, pixel) in image.pixels.chunks_exact_mut(4).enumerate() {
        // From the middle of the corner's circle, outwards.
        let out = |at: usize| ((at as f32 + 0.5 - half).abs() - (half - radius)).max(0.0);
        let distance = out(i % width).hypot(out(i / width));
        let cover = (radius - distance + 0.5).clamp(0.0, 1.0);
        pixel[3] = (f32::from(pixel[3]) * cover).round() as u8;
    }
}

/// `image` without the rows and columns at its border that show nothing;
/// `None` when it shows nothing at all.
#[cfg(any(test, feature = "own-pictures"))]
fn trimmed(image: &Rgba) -> Option<Rgba> {
    let width = image.width as usize;
    let mut seen: Option<[usize; 4]> = None;
    for (i, _) in image.pixels.chunks_exact(4).enumerate().filter(|(_, pixel)| pixel[3] >= EMPTY) {
        let (x, y) = (i % width, i / width);
        let [left, top, right, bottom] = seen.unwrap_or([x, y, x, y]);
        seen = Some([left.min(x), top.min(y), right.max(x), bottom.max(y)]);
    }
    let [left, top, right, bottom] = seen?.map(|at| at as u32);
    Some(part(image, left, top, right - left + 1, bottom - top + 1))
}

#[cfg(feature = "own-pictures")]
pub use reading::{import, import_cover};

#[cfg(feature = "own-pictures")]
mod reading {
    use std::io::Cursor;

    use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

    use super::*;

    /// Larger files aren't read.
    const MAX_FILE: u64 = 128 * 1024 * 1024;
    /// Larger pictures aren't decoded.
    const MAX_SIDE: u32 = 20_000;
    const MAX_MEMORY: u64 = 1024 * 1024 * 1024;

    /// Read the picture `source` of any kind and keep it in `folder`.  The
    /// same picture is kept once.  Of a moving one the first frame is taken.
    pub fn import(source: &Path, folder: &Path) -> Result<PathBuf, AssetError> {
        let image = trimmed(&read(source, SIDE)?).ok_or_else(|| unseen(source))?;
        keep(image, SIDE, source, folder)
    }

    /// The same for the picture of a game: larger, and nothing is cut off.
    pub fn import_cover(source: &Path, folder: &Path) -> Result<PathBuf, AssetError> {
        let image = read(source, COVER_SIDE)?;
        if image.pixels.chunks_exact(4).all(|pixel| pixel[3] < EMPTY) {
            return Err(unseen(source));
        }
        keep(image, COVER_SIDE, source, folder)
    }

    fn unseen(source: &Path) -> AssetError {
        AssetError::parse(source, "nothing can be seen in it: it is transparent all over")
    }

    /// Read a picture; a drawing gets a longest side of `drawn`.
    fn read(source: &Path, drawn: u32) -> Result<Rgba, AssetError> {
        let size = std::fs::metadata(source).map_err(|e| AssetError::io(source, e))?.len();
        if size > MAX_FILE {
            return Err(AssetError::parse(source, "the file is larger than 128 MB"));
        }
        let bytes = std::fs::read(source).map_err(|e| AssetError::io(source, e))?;
        decode(&bytes, source, drawn)
    }

    /// Write a picture into `folder`, with no side longer than `most`.
    fn keep(image: Rgba, most: u32, source: &Path, folder: &Path) -> Result<PathBuf, AssetError> {
        let longest = image.width.max(image.height);
        let image = if longest > most {
            let side = |of: u32| ((u64::from(of) * u64::from(most) / u64::from(longest)) as u32).max(1);
            image.resized(side(image.width), side(image.height))
        } else {
            image
        };
        let png = image.to_png()?;
        let kept = folder.join(name_for(source, &png));
        if std::fs::read(&kept).is_ok_and(|there| there == png) {
            return Ok(kept);
        }
        std::fs::create_dir_all(folder).map_err(|e| AssetError::io(folder, e))?;
        // Another program may read it while it is written.
        let part = kept.with_extension(format!("{}.part", std::process::id()));
        std::fs::write(&part, &png).and_then(|()| std::fs::rename(&part, &kept)).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            AssetError::io(&kept, e)
        })?;
        Ok(kept)
    }

    /// A name that says what it is, and tells pictures of the same name
    /// apart.
    fn name_for(source: &Path, png: &[u8]) -> String {
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let plain: String = stem.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).take(40).collect();
        let hash = png.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3));
        format!("{}-{hash:016x}.png", plain.trim_matches('-'))
    }

    fn decode(bytes: &[u8], source: &Path, drawn: u32) -> Result<Rgba, AssetError> {
        let extension = source.extension().unwrap_or_default().to_ascii_lowercase();
        let start = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let drawing = extension == "svg" || extension == "svgz" || start.trim_ascii_start().starts_with(b"<svg");
        if drawing {
            return draw(bytes, source, drawn);
        }
        decode_usual(bytes, source).or_else(|why| match by_windows(source) {
            Some(image) => Ok(image),
            None => Err(why),
        })
    }

    fn decode_usual(bytes: &[u8], source: &Path) -> Result<Rgba, AssetError> {
        let failed = |e: image::ImageError| AssetError::parse(source, e.to_string());
        // What the file is says more than what it is called.
        let format = image::guess_format(bytes).ok().or_else(|| ImageFormat::from_path(source).ok());
        let mut reader = ImageReader::new(Cursor::new(bytes));
        reader.set_format(format.ok_or_else(|| AssetError::parse(source, "it isn't a picture OpenVRX can read"))?);
        let mut limits = Limits::default();
        (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(MAX_SIDE), Some(MAX_SIDE), Some(MAX_MEMORY));
        reader.limits(limits);
        let mut decoder = reader.into_decoder().map_err(failed)?;
        // Phones save photos lying on their side, with a note to turn them.
        let turned = decoder.orientation().map_err(failed)?;
        let mut image = DynamicImage::from_decoder(decoder).map_err(failed)?;
        image.apply_orientation(turned);
        let image = image.into_rgba8();
        Ok(Rgba { width: image.width(), height: image.height(), pixels: image.into_raw() })
    }

    /// A drawing whose longest side has `longest` pixels.
    fn draw(bytes: &[u8], source: &Path, longest: u32) -> Result<Rgba, AssetError> {
        use resvg::{tiny_skia, usvg};
        let mut options = usvg::Options::default();
        // It may not open other files, nor a share of a stranger's.
        options.image_href_resolver.resolve_string = Box::new(|_, _| None);
        let tree = usvg::Tree::from_data(bytes, &options).map_err(|e| AssetError::parse(source, e.to_string()))?;
        let size = tree.size();
        let scale = longest as f32 / size.width().max(size.height());
        let side = |of: f32| ((of * scale).round() as u32).clamp(1, longest);
        let empty = || AssetError::parse(source, "the drawing has no size");
        let mut map = tiny_skia::Pixmap::new(side(size.width()), side(size.height())).ok_or_else(empty)?;
        resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut map.as_mut());
        let straight = |pixel: &tiny_skia::PremultipliedColorU8| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        };
        Ok(Rgba { width: map.width(), height: map.height(), pixels: map.pixels().iter().flat_map(straight).collect() })
    }

    /// What Windows makes of a file: it can read more kinds, some of them
    /// with extensions from its store, such as HEIC and AVIF.
    #[cfg(windows)]
    fn by_windows(source: &Path) -> Option<Rgba> {
        let path = source.to_owned();
        // COM belongs to a thread, and this one may use it differently.
        let read = std::thread::Builder::new().name("openvrx-wic".into()).spawn(move || wic(&path)).ok()?.join().ok()?;
        read.inspect_err(|e| tracing::debug!(path = %source.display(), error = %e, "Windows can't read this picture either")).ok()
    }

    #[cfg(not(windows))]
    fn by_windows(_: &Path) -> Option<Rgba> {
        None
    }

    #[cfg(windows)]
    fn wic(path: &Path) -> windows::core::Result<Rgba> {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::{E_OUTOFMEMORY, GENERIC_READ};
        use windows::Win32::Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
        };
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

        struct Com;
        impl Drop for Com {
            fn drop(&mut self) {
                // SAFETY: this thread initialized COM once, and what it made
                // is released before this value.
                unsafe { CoUninitialize() }
            }
        }
        // SAFETY: a thread of its own; every object is dropped before `_com`,
        // which was made first, and the buffer is as large as it is said to be.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let _com = Com;
            let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            let frame = decoder.GetFrame(0)?;
            let converter = factory.CreateFormatConverter()?;
            converter.Initialize(&frame, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let (mut width, mut height) = (0, 0);
            converter.GetSize(&mut width, &mut height)?;
            if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) * 4 > MAX_MEMORY {
                return Err(E_OUTOFMEMORY.into());
            }
            let mut pixels = vec![0; width as usize * height as usize * 4];
            converter.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
            Ok(Rgba { width, height, pixels })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn temp(name: &str) -> PathBuf {
            let folder = std::env::temp_dir().join(format!("openvrx-own-picture-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            folder
        }

        /// A picture with the left half red and the right half blue.
        fn halves(width: u32, height: u32) -> image::RgbaImage {
            image::RgbaImage::from_fn(width, height, |x, _| image::Rgba(if x < width / 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }))
        }

        #[test]
        fn every_usual_kind_of_picture_can_be_an_icon() {
            let folder = temp("kinds");
            let kinds = [
                ("a.png", ImageFormat::Png),
                ("b.jpg", ImageFormat::Jpeg),
                ("c.bmp", ImageFormat::Bmp),
                ("d.gif", ImageFormat::Gif),
                ("e.webp", ImageFormat::WebP),
                ("f.tiff", ImageFormat::Tiff),
                ("g.ico", ImageFormat::Ico),
                ("h.tga", ImageFormat::Tga),
                // With the wrong ending.
                ("really-a.jpg", ImageFormat::Png),
            ];
            for (name, format) in kinds {
                let file = folder.join(name);
                let picture = DynamicImage::ImageRgba8(halves(64, 32));
                let picture = if format == ImageFormat::Jpeg { DynamicImage::ImageRgb8(picture.into_rgb8()) } else { picture };
                picture.save_with_format(&file, format).unwrap();
                let kept = import(&file, &folder.join("icons")).unwrap_or_else(|e| panic!("{name}: {e}"));
                let image = Rgba::load(&kept).unwrap();
                assert_eq!((image.width, image.height), (64, 32), "{name}");
                let at = |x: usize| &image.pixels[(16 * 64 + x) * 4..][..4];
                assert!(at(8)[0] > 200 && at(8)[2] < 60 && at(56)[2] > 200 && at(56)[0] < 60, "{name}: {:?} {:?}", at(8), at(56));
            }
            std::fs::remove_dir_all(folder).unwrap();
        }

        #[test]
        fn a_drawing_is_as_sharp_as_an_icon_can_be_and_opens_no_files() {
            let folder = temp("svg");
            let file = folder.join("dot.svg");
            let secret = folder.join("other.png");
            halves(8, 8).save(&secret).unwrap();
            let link = secret.to_string_lossy().replace('\\', "/");
            let text = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 10 10"><circle cx="5" cy="5" r="5" fill="#00ff00"/><image x="0" y="0" width="10" height="10" xlink:href="{link}"/></svg>"##
            );
            std::fs::write(&file, text).unwrap();
            let image = Rgba::load(&import(&file, &folder).unwrap()).unwrap();
            assert_eq!((image.width, image.height), (SIDE, SIDE));
            let middle = (SIDE as usize / 2 * SIDE as usize + SIDE as usize / 2) * 4;
            assert_eq!(image.pixels[middle..middle + 4], [0, 255, 0, 255], "only the circle");
            assert_eq!(image.pixels[3], 0, "transparent beside it");
            std::fs::remove_dir_all(folder).unwrap();
        }

        #[test]
        fn a_picture_is_trimmed_made_smaller_and_kept_once() {
            let folder = temp("trim");
            let mut wide = image::RgbaImage::new(2400, 1200);
            image::imageops::overlay(&mut wide, &halves(2000, 1000), 200, 100);
            let file = folder.join("my cat (1).png");
            wide.save(&file).unwrap();
            let icons = folder.join("icons");
            let kept = import(&file, &icons).unwrap();
            assert!(kept.file_name().unwrap().to_string_lossy().starts_with("my-cat--1-"), "{kept:?}");
            let image = Rgba::load(&kept).unwrap();
            assert_eq!((image.width, image.height), (512, 256));
            assert_eq!(image.pixels[3], 255, "the empty border is gone");
            // The original can go, and the same picture is no second file.
            assert_eq!(import(&file, &icons).unwrap(), kept);
            std::fs::remove_file(&file).unwrap();
            assert_eq!(std::fs::read_dir(&icons).unwrap().count(), 1);
            assert!(Rgba::load(&kept).is_ok());
            std::fs::remove_dir_all(folder).unwrap();
        }

        #[test]
        fn a_cover_is_larger_than_an_icon_and_keeps_its_border() {
            let folder = temp("cover");
            let mut framed = image::RgbaImage::new(1000, 2000);
            image::imageops::overlay(&mut framed, &halves(600, 1600), 200, 200);
            let file = folder.join("poster.png");
            framed.save(&file).unwrap();
            let covers = folder.join("covers");
            let kept = import_cover(&file, &covers).unwrap();
            assert_eq!(kept.parent(), Some(covers.as_path()));
            let image = Rgba::load(&kept).unwrap();
            assert_eq!((image.width, image.height, image.pixels[3]), (640, 1280, 0));
            assert_eq!(import_cover(&file, &covers).unwrap(), kept, "kept once");
            // A small one isn't blown up, and a drawing is as sharp as it can be.
            let small = folder.join("small.png");
            halves(60, 40).save(&small).unwrap();
            let small = Rgba::load(&import_cover(&small, &covers).unwrap()).unwrap();
            assert_eq!((small.width, small.height), (60, 40));
            let drawing = folder.join("wide.svg");
            let text = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 10"><rect width="20" height="10" fill="#00ff00"/></svg>"##;
            std::fs::write(&drawing, text).unwrap();
            let drawing = Rgba::load(&import_cover(&drawing, &covers).unwrap()).unwrap();
            assert_eq!((drawing.width, drawing.height), (COVER_SIDE, COVER_SIDE / 2));
            let empty = folder.join("empty.png");
            image::RgbaImage::new(20, 20).save(&empty).unwrap();
            assert!(import_cover(&empty, &covers).unwrap_err().to_string().contains("transparent"));
            std::fs::remove_dir_all(folder).unwrap();
        }

        #[test]
        fn what_is_no_picture_says_so() {
            let folder = temp("bad");
            let write = |name: &str, bytes: &[u8]| {
                let file = folder.join(name);
                std::fs::write(&file, bytes).unwrap();
                file
            };
            let empty = folder.join("empty.png");
            image::RgbaImage::new(20, 20).save(&empty).unwrap();
            for file in [write("text.png", b"no picture"), write("text.svg", b"<svg"), write("nothing.jpg", b""), folder.join("missing.png"), empty] {
                let why = import(&file, &folder.join("icons")).unwrap_err().to_string();
                assert!(!why.is_empty(), "{file:?}");
            }
            assert!(!folder.join("icons").exists(), "nothing was kept");
            std::fs::remove_dir_all(folder).unwrap();
        }

        /// Windows reads a picture the same way.
        #[cfg(windows)]
        #[test]
        fn windows_reads_pictures_too() {
            let folder = temp("wic");
            let file = folder.join("a.png");
            halves(40, 20).save(&file).unwrap();
            let image = by_windows(&file).unwrap();
            assert_eq!((image.width, image.height), (40, 20));
            assert_eq!(image.pixels, halves(40, 20).into_raw());
            assert_eq!(by_windows(&folder.join("missing.png")), None);
            std::fs::remove_dir_all(folder).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(width: u32, height: u32) -> Rgba {
        Rgba { width, height, pixels: [10, 200, 30, 255].repeat((width * height) as usize) }
    }

    #[test]
    fn pictures_are_cut_into_shape() {
        let folder = std::env::temp_dir().join(format!("openvrx-own-shape-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("wide.png");
        let shown = |image: &Rgba, shape| {
            std::fs::write(&path, image.to_png().unwrap()).unwrap();
            load(&OwnPicture { path: path.clone(), shape }, 40).unwrap()
        };
        let alpha = |image: &Rgba, x: u32, y: u32| image.pixels[((y * image.width + x) * 4 + 3) as usize];
        let whole = shown(&plain(200, 100), Shape::Whole);
        assert_eq!((whole.width, whole.height, alpha(&whole, 0, 0)), (80, 40, 255));
        // A banner gets lower.
        let banner = shown(&plain(500, 10), Shape::Whole);
        assert_eq!((banner.width, banner.height), (120, 2));
        for shape in [Shape::Rounded, Shape::Circle] {
            let cut = shown(&plain(200, 100), shape);
            assert_eq!((cut.width, cut.height), (40, 40), "{shape:?}");
            assert_eq!((alpha(&cut, 0, 0), alpha(&cut, 20, 20), alpha(&cut, 20, 1)), (0, 255, 255), "{shape:?}");
        }
        let near = |shape| alpha(&shown(&plain(100, 100), shape), 4, 4);
        assert!(near(Shape::Rounded) == 255 && near(Shape::Circle) == 0);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_empty_border_is_cut_off() {
        let mut image = Rgba { width: 10, height: 6, pixels: vec![0; 240] };
        assert_eq!(trimmed(&image), None);
        for (x, y) in [(3, 2), (7, 4)] {
            image.pixels[(y * 10 + x) * 4 + 3] = 255;
        }
        let part = trimmed(&image).unwrap();
        assert_eq!((part.width, part.height), (5, 3));
        assert_eq!((part.pixels[3], part.pixels[part.pixels.len() - 1]), (255, 255));
    }
}
