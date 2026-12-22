//! Pictures used as backgrounds and for applications.
//!
//! One picture can be behind several windows at once, and a photo takes a
//! moment to decode.  So each is loaded once for all of them, on a thread of
//! its own, and dropped when nothing has shown it for a while.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use egui::{ColorImage, Id, TextureHandle, TextureOptions};

/// A picture nothing shows any more is kept this long.
const KEEP: Duration = Duration::from_secs(20);
/// A picture that couldn't be loaded is tried again after this time: it may
/// be on a drive that appears later.
const RETRY: Duration = Duration::from_secs(10);

/// A loaded picture.
#[derive(Clone)]
pub struct Picture {
    pub texture: TextureHandle,
    /// Average color in linear light.
    pub average: [f32; 3],
}

/// What became of a picture so far.
#[derive(Clone)]
pub enum State {
    Loading,
    Ready(Picture),
    /// Why it can't be shown.
    Failed(String),
}

#[derive(Clone, PartialEq)]
struct Key {
    path: PathBuf,
    /// Repeats beyond its edges.
    tile: bool,
    /// Longest side in pixels; larger pictures are scaled down.
    detail: u32,
}

struct Loaded {
    image: ColorImage,
    average: [f32; 3],
}

struct Entry {
    key: Key,
    state: State,
    loading: Option<Receiver<Result<Loaded, String>>>,
    /// When loading began, and when the picture was last asked for.
    begun: Instant,
    asked: Instant,
}

type Shelf = Arc<Mutex<Vec<Entry>>>;

/// The picture at `path`, not larger than `detail` pixels.  Starts loading it
/// when it is asked for the first time.
pub fn get(ctx: &egui::Context, path: &Path, tile: bool, detail: u32) -> State {
    let shelf: Shelf = ctx.data_mut(|d| d.get_temp_mut_or_default::<Shelf>(Id::new("openvrx-pictures")).clone());
    let mut shelf = shelf.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    let key = Key { path: path.to_owned(), tile, detail };
    let index = match shelf.iter().position(|e| e.key == key) {
        Some(index) => index,
        None => {
            shelf.retain(|e| now - e.asked < KEEP);
            let loading = Some(start(ctx, &key));
            shelf.push(Entry { key, state: State::Loading, loading, begun: now, asked: now });
            shelf.len() - 1
        }
    };
    let entry = &mut shelf[index];
    entry.asked = now;
    if let Some(receiver) = &entry.loading {
        let result = match receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            // The thread couldn't start, or the decoder gave up.
            Err(TryRecvError::Disconnected) => Some(Err("the picture couldn't be decoded".to_owned())),
        };
        if let Some(result) = result {
            entry.loading = None;
            entry.state = match result {
                Ok(loaded) => {
                    let wrap_mode = if tile { egui::TextureWrapMode::Repeat } else { egui::TextureWrapMode::ClampToEdge };
                    let options = TextureOptions { wrap_mode, ..TextureOptions::LINEAR };
                    State::Ready(Picture { texture: ctx.load_texture("picture", loaded.image, options), average: loaded.average })
                }
                Err(why) => {
                    // Once, not at every new attempt.
                    if !matches!(&entry.state, State::Failed(before) if *before == why) {
                        tracing::warn!(path = %path.display(), error = %why, "a picture can't be shown");
                    }
                    State::Failed(why)
                }
            };
        }
    } else if matches!(entry.state, State::Failed(_)) && now - entry.begun > RETRY {
        entry.begun = now;
        entry.loading = Some(start(ctx, &entry.key));
    }
    entry.state.clone()
}

/// Load a picture on its own thread.
fn start(ctx: &egui::Context, key: &Key) -> Receiver<Result<Loaded, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (ctx, path, detail) = (ctx.clone(), key.path.clone(), key.detail);
    let spawned = std::thread::Builder::new().name("openvrx-picture".into()).spawn(move || {
        // Nobody waits for it any more when the program ends meanwhile.
        let _ = tx.send(load(&path, detail));
        ctx.request_repaint();
    });
    if let Err(e) = spawned {
        // The receiver is closed, which counts as failed.
        tracing::error!(error = %e, "couldn't start a thread to load a picture");
    }
    rx
}

fn load(path: &Path, detail: u32) -> Result<Loaded, String> {
    let image = openvrx_assets::Rgba::load(path).map_err(|e| e.to_string())?.limited(detail);
    if image.width == 0 || image.height == 0 {
        return Err("the picture is empty".to_owned());
    }
    let average = average_linear(&image.pixels);
    Ok(Loaded { image: ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.pixels), average })
}

/// Average linear color of RGBA8 pixels (sampled; alpha-weighted).
fn average_linear(pixels: &[u8]) -> [f32; 3] {
    let n = pixels.len() / 4;
    let step = (n / 4096).max(1);
    let (mut acc, mut weight) = ([0.0f32; 3], 0.0f32);
    for px in pixels.chunks_exact(4).step_by(step) {
        let [r, g, b, a] = super::Rgba8([px[0], px[1], px[2], px[3]]).linear();
        for (sum, c) in acc.iter_mut().zip([r, g, b]) {
            *sum += c * a;
        }
        weight += a;
    }
    if weight <= 0.0 {
        [0.2; 3]
    } else {
        acc.map(|c| c / weight)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ask for a picture until it is loaded or failed.
    fn wait(ctx: &egui::Context, path: &Path, tile: bool) -> State {
        let begun = Instant::now();
        loop {
            match get(ctx, path, tile, 64) {
                State::Loading if begun.elapsed() < Duration::from_secs(20) => std::thread::sleep(Duration::from_millis(5)),
                state => return state,
            }
        }
    }

    #[test]
    fn a_picture_is_loaded_once_for_every_window() {
        let dir = std::env::temp_dir().join(format!("openvrx-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("red.png");
        let red = openvrx_brand::raster::Image { width: 200, height: 100, rgba: [255, 0, 0, 255].repeat(200 * 100) };
        std::fs::write(&path, openvrx_brand::ico::encode_png(&red).unwrap()).unwrap();

        let ctx = egui::Context::default();
        let State::Ready(picture) = wait(&ctx, &path, false) else { panic!("the picture is readable") };
        assert_eq!(picture.texture.size(), [64, 32], "scaled down, in its proportions");
        assert!(picture.average[0] > 0.99 && picture.average[1] < 0.01, "{:?}", picture.average);
        let State::Ready(again) = get(&ctx, &path, false, 64) else { panic!("it is there") };
        assert_eq!(again.texture.id(), picture.texture.id());
        // Repeated pictures need a texture of their own.
        let State::Ready(tiled) = wait(&ctx, &path, true) else { panic!("the picture is readable") };
        assert_ne!(tiled.texture.id(), picture.texture.id());

        std::fs::write(dir.join("text.png"), "no picture").unwrap();
        for name in ["text.png", "missing.png"] {
            assert!(matches!(wait(&ctx, &dir.join(name), false), State::Failed(why) if !why.is_empty()), "{name}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
