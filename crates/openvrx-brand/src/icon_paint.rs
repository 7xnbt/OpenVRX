//! Paints OpenVRX's own icons as the user wants them: a picture of theirs, or
//! the glyph in its own color and size.
//!
//! The icons are those of the look applied last with
//! [`crate::theme::apply_look`], for the whole process like the palette.
//! Pictures are small PNG files.  Each is read once, on a thread of its own,
//! and its textures are kept in the egui context, so they are gone when that
//! is.  Until a picture is there, and when it can't be read, the glyph is.
//! One that is there already at another size stands in for itself.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use egui::epaint::RectShape;
use egui::{pos2, Align2, Color32, ColorImage, Context, CornerRadius, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions, Vec2};

use crate::color::ensure_contrast;
use crate::headset::SEEN;
use crate::icons;
use crate::own_icon::{is_local, IconPlace, OwnIcon, OwnIcons, Shape};
use crate::theme::{c, font, mix, rgb};

/// Larger files aren't read.
const MAX_FILE: u64 = 4 * 1024 * 1024;
/// Pictures with a longer side aren't either.
const MAX_SIDE: u32 = 2048;
/// The sides textures have: the smallest that has a pixel for every one on
/// the screen is used, because pictures get rough when they are shown much
/// smaller than they are.
const SIDES: [u32; 7] = [24, 36, 54, 80, 120, 180, 270];
/// A picture nothing shows any more is kept this long.
const KEEP: Duration = Duration::from_secs(60);
/// One that can't be read is tried again after this time: the user may have
/// put it back.
const RETRY: Duration = Duration::from_secs(3);
/// How soon to look again for a picture that is being read.
const SOON: Duration = Duration::from_millis(30);
/// The side of a picture in parts of the glyph's size, which has some space
/// around what is drawn.
const FILLED: f32 = 0.92;
/// Opacity of a picture in its own colors on a button at rest, whose glyph
/// would be dim.
const AT_REST: f32 = 0.78;

static ICONS: RwLock<Option<OwnIcons>> = RwLock::new(None);

/// Used by `theme::apply_look`.
pub(crate) fn set(icons: &OwnIcons) {
    if let Ok(mut slot) = ICONS.write() {
        *slot = Some(icons.clone());
    }
}

/// The icon at a place in the active look.
pub fn of(place: IconPlace) -> OwnIcon {
    ICONS.read().ok().and_then(|all| all.as_ref()?.get(place).cloned()).unwrap_or_default()
}

/// OpenVRX's own icon at a place.
pub const fn glyph(place: IconPlace) -> &'static str {
    match place {
        IconPlace::DashLibrary => icons::HOUSE,
        IconPlace::DashRoom | IconPlace::PageRoom => icons::BOUNDING_BOX,
        IconPlace::DashDevices | IconPlace::PageDevices => icons::VIRTUAL_REALITY,
        IconPlace::DashSurroundings => icons::MOUNTAINS,
        IconPlace::DashStatus => icons::PULSE,
        IconPlace::DashSettings => icons::GEAR_SIX,
        IconPlace::DashPower | IconPlace::PageStartup => icons::POWER,
        IconPlace::DashMonitors | IconPlace::PageVideo => icons::MONITOR,
        IconPlace::DashPrograms | IconPlace::PageApps => icons::APP_WINDOW,
        IconPlace::DashMore => icons::PLUS,
        IconPlace::DashRecenter => icons::PERSON_ARMS_SPREAD,
        // Crossed out while the camera isn't shown.
        IconPlace::DashCamera => icons::EYE,
        IconPlace::PageGeneral => icons::SLIDERS,
        IconPlace::PageBluetooth => icons::BLUETOOTH,
        IconPlace::PageTracking => icons::CROSSHAIR,
        IconPlace::PageAudio => icons::SPEAKER_HIGH,
        IconPlace::PageCamera => icons::VIDEO_CAMERA,
        IconPlace::PageDashboard => icons::SQUARES_FOUR,
        IconPlace::PageSteamVr => icons::DOWNLOAD_SIMPLE,
        IconPlace::PagePersonalize => icons::PAINT_BRUSH,
        IconPlace::PageDrivers => icons::PUZZLE_PIECE,
        IconPlace::PageDeveloper => icons::CODE,
        IconPlace::PageAbout => icons::INFO,
    }
}

/// The button around an icon, as it is now.
#[derive(Debug, Clone, Copy)]
pub struct Button {
    /// The color the glyph has in the look.
    pub ink: Color32,
    /// What is behind it, without transparency.
    pub back: Color32,
    /// How much it stands out: 0 at rest, 1 when the pointer is on it or when
    /// it is selected.
    pub lit: f32,
}

/// Paint the icon at a place.  `size` is that of the glyph in the stock look.
/// What fades a painter, such as a part of the interface that is disabled,
/// fades a picture too.
pub fn paint(painter: &Painter, place: IconPlace, center: Pos2, glyph: &str, size: f32, button: Button) {
    paint_as(painter, &of(place), center, glyph, size, button);
}

/// The same for an icon that needn't be the active look's.
pub fn paint_as(painter: &Painter, own: &OwnIcon, center: Pos2, glyph: &str, size: f32, button: Button) {
    let size = size * own.scale;
    let ink = ink(own, button);
    if let Some(path) = &own.picture {
        let side = size * FILLED;
        let cut = own.shape != Shape::Whole;
        if let Some(texture) = picture(painter.ctx(), path, own.recolor, cut, side * painter.pixels_per_point()) {
            let tint = if own.recolor { ink } else { Color32::WHITE.gamma_multiply(AT_REST + (1.0 - AT_REST) * button.lit.clamp(0.0, 1.0)) };
            painter.add(shape(&texture, own.shape, center, side, tint));
            return;
        }
    }
    painter.text(center, Align2::CENTER_CENTER, glyph, font::icon(size), ink);
}

/// Why a picture can't be shown, as far as that is known.
pub fn problem(ctx: &Context, path: &Path) -> Option<String> {
    let shelf = shelf(ctx);
    let shelf = shelf.lock().unwrap_or_else(PoisonError::into_inner);
    // What was tried last counts: the file may have come back since another
    // size of it failed.
    let known = shelf.iter().filter(|entry| entry.key.path == path && !matches!(entry.state, State::Loading));
    match &known.max_by_key(|entry| entry.begun)?.state {
        State::Failed(why) => Some(why.clone()),
        _ => None,
    }
}

/// The color of an icon.  One the user picked is made lighter or darker until
/// it can be seen, and takes on some of the look's color while the button
/// stands out.
fn ink(own: &OwnIcon, button: Button) -> Color32 {
    // A picture in its own colors has no use for another one.
    match own.color.filter(|_| own.picture.is_none() || own.recolor) {
        None => button.ink,
        Some(picked) => {
            let now = mix(c(picked), button.ink, 0.35 * button.lit.clamp(0.0, 1.0));
            c(ensure_contrast(rgb(now), rgb(button.back), SEEN))
        }
    }
}

/// A picture in its outline, in a square with this side.
fn shape(texture: &TextureHandle, shape: Shape, center: Pos2, side: f32, tint: Color32) -> RectShape {
    let pixels = texture.size_vec2();
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let (size, uv) = match shape {
        Shape::Whole => (pixels * side / pixels.max_elem(), whole),
        Shape::Rounded | Shape::Circle => {
            let middle = Vec2::splat(pixels.min_elem()) / pixels;
            (Vec2::splat(side), Rect::from_center_size(whole.center(), middle))
        }
    };
    // Rounded up: egui makes it half the side at most, which is a circle.
    let corner = CornerRadius::same((side * shape.radius()).ceil().min(255.0) as u8);
    RectShape::filled(Rect::from_center_size(center, size), corner, tint).with_texture(texture.id(), uv)
}

// ---------------------------------------------------------------------------
// Pictures

/// What a texture is made for.
#[derive(Clone, PartialEq)]
struct Key {
    path: PathBuf,
    /// Only its outline, in white.
    silhouette: bool,
    /// Its middle square is shown, so that has to be large enough.
    cut: bool,
    side: u32,
}

enum State {
    Loading,
    Ready(TextureHandle),
    /// Why it can't be shown.
    Failed(String),
}

struct Entry {
    key: Key,
    state: State,
    loading: Option<Receiver<Result<ColorImage, String>>>,
    /// When reading it began, and when it was last asked for.
    begun: Instant,
    asked: Instant,
}

type Shelf = Arc<Mutex<Vec<Entry>>>;

fn shelf(ctx: &Context) -> Shelf {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Shelf>(Id::new("openvrx-own-icons")).clone())
}

/// The texture of a picture that is shown with `pixels` on a side, once it is
/// there.  Until then this asks for another frame.
fn picture(ctx: &Context, path: &Path, silhouette: bool, cut: bool, pixels: f32) -> Option<TextureHandle> {
    let side = SIDES.into_iter().find(|side| *side as f32 >= pixels).unwrap_or(SIDES[SIDES.len() - 1]);
    let key = Key { path: path.to_owned(), silhouette, cut, side };
    let shelf = shelf(ctx);
    let mut shelf = shelf.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    let index = match shelf.iter().position(|entry| entry.key == key) {
        Some(index) => index,
        None => {
            // Those that failed stay, or they would be logged again.
            shelf.retain(|entry| now - entry.asked < KEEP || matches!(entry.state, State::Failed(_)));
            let loading = Some(start(&key));
            shelf.push(Entry { key, state: State::Loading, loading, begun: now, asked: now });
            shelf.len() - 1
        }
    };
    let is_known = |shelf: &[Entry], why: &str| {
        shelf.iter().any(|entry| entry.key.path == path && matches!(&entry.state, State::Failed(before) if before == why))
    };
    shelf[index].asked = now;
    let result = shelf[index].loading.as_ref().and_then(|receiver| match receiver.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        // The thread couldn't start, or the decoder gave up.
        Err(TryRecvError::Disconnected) => Some(Err("the picture couldn't be read".to_owned())),
    });
    if let Some(result) = result {
        let state = match result {
            Ok(image) => State::Ready(ctx.load_texture("own-icon", image, TextureOptions::LINEAR)),
            Err(why) => {
                if !is_known(&shelf, &why) {
                    tracing::warn!(path = %path.display(), error = %why, "the picture of an icon can't be shown; its glyph stays");
                }
                State::Failed(why)
            }
        };
        (shelf[index].state, shelf[index].loading) = (state, None);
    }
    // Without this, the glyph would flash up whenever the size changes.
    let stand_in = shelf.iter().find_map(|entry| match &entry.state {
        State::Ready(texture) if entry.key.path == path && entry.key.silhouette == silhouette => Some(texture.clone()),
        _ => None,
    });
    let entry = &mut shelf[index];
    if matches!(entry.state, State::Failed(_)) && entry.loading.is_none() && now - entry.begun > RETRY {
        (entry.begun, entry.loading) = (now, Some(start(&entry.key)));
    }
    if entry.loading.is_some() {
        ctx.request_repaint_after(SOON);
    }
    match &entry.state {
        State::Ready(texture) => Some(texture.clone()),
        State::Loading => stand_in,
        State::Failed(_) => None,
    }
}

/// Read a picture on its own thread.
fn start(key: &Key) -> Receiver<Result<ColorImage, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let key = key.clone();
    let spawned = std::thread::Builder::new().name("openvrx-own-icon".into()).spawn(move || {
        // Nobody waits for it any more when the program ends meanwhile.
        let _ = tx.send(read(&key.path).map(|image| fitted(&image, &key)));
    });
    if let Err(error) = spawned {
        // The receiver is closed, which counts as failed.
        tracing::error!(%error, "couldn't start a thread to read the picture of an icon");
    }
    rx
}

/// The picture in a file.
fn read(path: &Path) -> Result<ColorImage, String> {
    // Asked before anything touches the path, see `is_local`.
    if !is_local(path) {
        return Err("it isn't on a drive of this PC".to_owned());
    }
    let about = std::fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "the file isn't there any more".to_owned(),
        _ => e.to_string(),
    })?;
    if !about.is_file() {
        return Err("it isn't a file".to_owned());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|file| file.take(MAX_FILE + 1).read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(format!("the file is larger than {} MB", MAX_FILE / 1024 / 1024));
    }
    decode(bytes)
}

fn decode(bytes: Vec<u8>) -> Result<ColorImage, String> {
    let failed = |e: png::DecodingError| e.to_string();
    let limits = png::Limits { bytes: 4 * (MAX_SIDE as usize).pow(2) };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(bytes), limits);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::ALPHA | png::Transformations::STRIP_16);
    let (width, height) = decoder.read_header_info().map_err(failed)?.size();
    if width.max(height) > MAX_SIDE {
        return Err(format!("it is larger than {MAX_SIDE} pixels"));
    }
    let mut reader = decoder.read_info().map_err(failed)?;
    let mut pixels = vec![0; reader.output_buffer_size().ok_or("it is too large")?];
    let frame = reader.next_frame(&mut pixels).map_err(failed)?;
    let size = [frame.width as usize, frame.height as usize];
    let pixels = &pixels[..frame.buffer_size()];
    match frame.color_type {
        png::ColorType::Rgba => Ok(ColorImage::from_rgba_unmultiplied(size, pixels)),
        png::ColorType::GrayscaleAlpha => {
            let pixels = pixels.chunks_exact(2).map(|p| Color32::from_rgba_unmultiplied(p[0], p[0], p[0], p[1])).collect();
            Ok(ColorImage { size, pixels })
        }
        other => Err(format!("its pixels are of a kind that isn't known here ({other:?})")),
    }
}

/// The picture as the texture for `key` has it.
fn fitted(image: &ColorImage, key: &Key) -> ColorImage {
    let [width, height] = image.size;
    let shown = if key.cut { width.min(height) } else { width.max(height) };
    let mut image = if shown > key.side as usize {
        let scale = f64::from(key.side) / shown as f64;
        let side = |of: usize| ((of as f64 * scale).round() as usize).max(1);
        shrunk(image, [side(width), side(height)])
    } else {
        image.clone()
    };
    if key.silhouette {
        image.pixels.iter_mut().for_each(|pixel| *pixel = Color32::from_white_alpha(pixel.a()));
    }
    image
}

/// A smaller picture, in which every pixel is the average of those it stands
/// for.
fn shrunk(image: &ColorImage, [to_width, to_height]: [usize; 2]) -> ColorImage {
    /// The average of a line of `count` pixels, from where pixel `to` of
    /// `of` begins to where it ends.
    fn average(line: impl Fn(usize) -> [f32; 4], count: usize, to: usize, of: usize) -> [f32; 4] {
        let step = count as f32 / of as f32;
        let (start, end) = (to as f32 * step, (to + 1) as f32 * step);
        let (mut sum, mut weight) = ([0.0; 4], 0.0);
        for at in start as usize..(end.ceil() as usize).min(count) {
            let part = (end.min(at as f32 + 1.0) - start.max(at as f32)).max(0.0);
            sum.iter_mut().zip(line(at)).for_each(|(sum, value)| *sum += value * part);
            weight += part;
        }
        sum.map(|sum| sum / weight.max(f32::EPSILON))
    }
    let [width, height] = image.size;
    let pixel = |x: usize, y: usize| image.pixels[y * width + x].to_array().map(f32::from);
    let narrow: Vec<[f32; 4]> = (0..height).flat_map(|y| (0..to_width).map(move |x| average(|at| pixel(at, y), width, x, to_width))).collect();
    let pixels = (0..to_height).flat_map(|y| {
        let narrow = &narrow;
        (0..to_width).map(move |x| {
            let [r, g, b, a] = average(|at| narrow[at * to_width + x], height, y, to_height).map(|value| value.round() as u8);
            Color32::from_rgba_premultiplied(r, g, b, a)
        })
    });
    ColorImage { size: [to_width, to_height], pixels: pixels.collect() }
}

#[cfg(test)]
mod tests {
    use egui::epaint::Shape as Painted;

    use super::*;
    use crate::color::{contrast_ratio, Rgb};

    const DARK: Color32 = Color32::from_rgb(20, 22, 24);
    const DIM: Color32 = Color32::from_rgb(150, 155, 160);

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let folder = std::env::temp_dir().join(format!("openvrx-icon-paint-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            Folder(folder)
        }

        /// A picture of one color.
        fn png(&self, name: &str, [width, height]: [u32; 2], color: [u8; 4]) -> PathBuf {
            let path = self.0.join(name);
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().unwrap().write_image_data(&color.repeat((width * height) as usize)).unwrap();
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            // Files left in the temporary folder do no harm.
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn context() -> Context {
        let ctx = Context::default();
        crate::theme::install_fonts(&ctx);
        ctx
    }

    /// What one frame paints, and how soon it wants another.
    fn frame(ctx: &Context, own: &OwnIcon, button: Button) -> (Painted, Duration) {
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            paint_as(&painter, own, pos2(100.0, 100.0), crate::icons::HOUSE, 40.0, button);
        });
        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        (output.shapes.into_iter().map(|clipped| clipped.shape).next_back().unwrap(), delay)
    }

    /// Frames until the picture is there or failed, and nothing new comes.
    fn settled(ctx: &Context, own: &OwnIcon, button: Button) -> Painted {
        let begun = Instant::now();
        loop {
            let (painted, delay) = frame(ctx, own, button);
            if delay > SOON {
                return painted;
            }
            assert!(begun.elapsed() < Duration::from_secs(20), "the picture isn't read");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    const REST: Button = Button { ink: DIM, back: DARK, lit: 0.0 };

    #[test]
    fn a_picture_takes_the_glyphs_place_as_soon_as_it_is_read() {
        let folder = Folder::new("place");
        let ctx = context();
        let own = OwnIcon { picture: Some(folder.png("wide.png", [400, 200], [200, 30, 30, 255])), ..OwnIcon::default() };
        let (first, delay) = frame(&ctx, &own, REST);
        assert!(matches!(first, Painted::Text(_)), "the glyph is there meanwhile");
        assert!(delay <= SOON, "another frame is asked for");
        let Painted::Rect(picture) = settled(&ctx, &own, REST) else { panic!("it is a picture") };
        assert!(picture.brush.is_some());
        let size = picture.rect.size();
        assert!((size.x - 40.0 * FILLED).abs() < 0.01 && (size.y - 20.0 * FILLED).abs() < 0.01, "it fits, in its proportions: {size:?}");
        let Painted::Rect(lit) = settled(&ctx, &own, Button { lit: 1.0, ..REST }) else { panic!("it is a picture") };
        assert!(lit.fill == Color32::WHITE && picture.fill.a() < 255, "it is dim at rest and not when the pointer is on it");
        // Another context has textures of its own.
        assert!(matches!(frame(&context(), &own, REST).0, Painted::Text(_)));
    }

    #[test]
    fn pictures_are_cut_and_recolored() {
        let folder = Folder::new("cut");
        let ctx = context();
        let picture = Some(folder.png("wide.png", [400, 200], [200, 30, 30, 255]));
        let own = OwnIcon { picture, shape: Shape::Circle, recolor: true, color: Some(Rgb(90, 220, 120)), scale: 0.5 };
        let Painted::Rect(shape) = settled(&ctx, &own, REST) else { panic!("it is a picture") };
        assert!((shape.rect.width() - 20.0 * FILLED).abs() < 0.01 && shape.rect.width() == shape.rect.height());
        assert!(f32::from(shape.corner_radius.nw) >= shape.rect.width() / 2.0, "round");
        assert_eq!(shape.brush.unwrap().uv, Rect::from_min_max(pos2(0.25, 0.0), pos2(0.75, 1.0)), "the middle of it");
        assert_eq!(shape.fill, Color32::from_rgb(90, 220, 120));
    }

    #[test]
    fn what_cannot_be_shown_leaves_the_glyph_and_says_why() {
        let folder = Folder::new("bad");
        let text = folder.0.join("text.png");
        std::fs::write(&text, "no picture").unwrap();
        let large = folder.0.join("large.png");
        std::fs::write(&large, vec![0; MAX_FILE as usize + 1]).unwrap();
        let ctx = context();
        for (path, why) in [
            (text, ""),
            (folder.0.join("missing.png"), "isn't there any more"),
            (folder.0.clone(), "it isn't a file"),
            (large, "larger than 4 MB"),
            (folder.png("long.png", [MAX_SIDE + 1, 1], [9, 9, 9, 255]), "2048 pixels"),
            (PathBuf::from("icon.png"), "drive of this PC"),
            // On Linux that is a folder like others.
            #[cfg(windows)]
            (PathBuf::from("//server/share/icon.png"), "drive of this PC"),
        ] {
            let own = OwnIcon { picture: Some(path.clone()), ..OwnIcon::default() };
            assert!(matches!(settled(&ctx, &own, REST), Painted::Text(_)), "{path:?}");
            let told = problem(&ctx, &path).unwrap_or_else(|| panic!("{path:?} has no reason"));
            assert!(told.contains(why), "{path:?}: {told}");
        }
    }

    #[test]
    fn a_picture_that_comes_back_is_shown() {
        let folder = Folder::new("back");
        let ctx = context();
        let own = OwnIcon { picture: Some(folder.0.join("a.png")), ..OwnIcon::default() };
        assert!(matches!(settled(&ctx, &own, REST), Painted::Text(_)));
        folder.png("a.png", [8, 8], [1, 2, 3, 255]);
        shelf(&ctx).lock().unwrap()[0].begun -= RETRY * 2;
        assert!(matches!(settled(&ctx, &own, REST), Painted::Rect(_)));
        assert_eq!(problem(&ctx, own.picture.as_deref().unwrap()), None);
    }

    #[test]
    fn a_picture_stays_while_it_is_read_at_another_size() {
        let folder = Folder::new("size");
        let ctx = context();
        let small = OwnIcon { picture: Some(folder.png("a.png", [300, 300], [1, 2, 3, 255])), scale: 0.5, ..OwnIcon::default() };
        assert!(matches!(settled(&ctx, &small, REST), Painted::Rect(_)));
        let large = OwnIcon { scale: 1.5, shape: Shape::Circle, ..small.clone() };
        let (first, delay) = frame(&ctx, &large, REST);
        assert!(matches!(first, Painted::Rect(_)), "the glyph would flash up while the size is changed");
        assert!(delay <= SOON, "the right size is read");
        // In the icon's color it is another picture.
        assert!(matches!(frame(&ctx, &OwnIcon { recolor: true, ..small }, REST).0, Painted::Text(_)));
    }

    #[test]
    fn a_size_that_failed_once_is_no_problem_after_the_file_came_back() {
        let folder = Folder::new("again");
        let ctx = context();
        let own = OwnIcon { picture: Some(folder.0.join("a.png")), scale: 0.5, ..OwnIcon::default() };
        assert!(matches!(settled(&ctx, &own, REST), Painted::Text(_)));
        let path = own.picture.as_deref().unwrap();
        assert!(problem(&ctx, path).is_some());
        folder.png("a.png", [300, 300], [1, 2, 3, 255]);
        assert!(matches!(settled(&ctx, &OwnIcon { scale: 1.5, ..own.clone() }, REST), Painted::Rect(_)));
        assert_eq!(problem(&ctx, path), None);
    }

    #[test]
    fn a_picked_color_can_be_seen_on_every_button() {
        for picked in [Rgb(0, 0, 0), Rgb(255, 255, 255), Rgb(200, 30, 30), Rgb(20, 22, 24)] {
            let own = OwnIcon { color: Some(picked), ..OwnIcon::default() };
            for back in [DARK, Color32::WHITE, Color32::from_rgb(90, 140, 170)] {
                for lit in [0.0, 0.5, 1.0] {
                    let shown = ink(&own, Button { ink: DIM, back, lit });
                    let seen = contrast_ratio(rgb(shown), rgb(back));
                    assert!(seen >= SEEN - 0.05, "{picked:?} on {back:?} at {lit}: {seen}");
                }
            }
        }
        let red = OwnIcon { color: Some(Rgb(220, 90, 80)), ..OwnIcon::default() };
        assert_eq!(ink(&red, REST), Color32::from_rgb(220, 90, 80), "one that can be seen stays");
        assert_ne!(ink(&red, Button { ink: Color32::WHITE, lit: 1.0, ..REST }), ink(&red, REST), "the pointer on it still shows");
        assert_eq!(ink(&OwnIcon::default(), REST), DIM);
    }

    #[test]
    fn a_smaller_picture_is_the_average_of_the_large_one() {
        let (black, white) = (Color32::BLACK, Color32::WHITE);
        let image = ColorImage { size: [4, 2], pixels: vec![black, white, white, white, black, white, white, white] };
        let small = shrunk(&image, [2, 1]);
        assert_eq!((small.size, small.pixels), ([2, 1], vec![Color32::from_gray(128), white]));
        // Sides that aren't multiples of each other.
        let plain = ColorImage::new([7, 5], Color32::from_rgb(10, 20, 30));
        assert!(shrunk(&plain, [3, 2]).pixels.iter().all(|pixel| *pixel == Color32::from_rgb(10, 20, 30)));
        let key = Key { path: PathBuf::new(), silhouette: true, cut: false, side: 24 };
        assert!(fitted(&plain, &key).pixels.iter().all(|pixel| *pixel == white), "an outline is white, to be colored");
    }
}
