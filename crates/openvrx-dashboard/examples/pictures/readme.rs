//! Data for the pictures of the README: a library as somebody could have it,
//! without the awkward names and the problems that the sample is there for.
//!
//! The games are made up.  Their covers are read from a folder, three for each
//! game: `lantern-wide.png`, `lantern-tall.png` and `lantern-hero.png`.

use std::path::Path;

use egui::{Color32, ColorImage, Context, TextureFilter, TextureOptions};
use openvrx_dashboard::sample;
use openvrx_dashboard::state::{hero_key, poster_key, Picture, Role, State};

use super::Failed;

/// The games: the first part of their files' names, and what they are called.
const GAMES: [(&str, &str); 8] = [
    ("lantern", "Lantern Keepers"),
    ("skyreach", "Skyreach"),
    ("deep", "Deep Current"),
    ("market", "Night Market"),
    ("roofs", "Rooftops"),
    ("painter", "Cloud Painter"),
    ("clay", "Clay"),
    ("workshop", "Workshop 7"),
];

/// The sample with these games and devices that all work.
pub fn state(ctx: &Context, covers: &Path) -> Result<State, Failed> {
    let mut state = sample::state(ctx);
    let mut entries = sample::applications();
    entries.truncate(GAMES.len());
    state.pictures.clear();
    for (entry, (file, name)) in entries.iter_mut().zip(GAMES) {
        (entry.name, entry.problem) = (name.into(), None);
        for (key, shape) in [(entry.key.clone(), "wide"), (poster_key(&entry.key), "tall"), (hero_key(&entry.key), "hero")] {
            state.pictures.insert(key, picture(ctx, &covers.join(format!("{file}-{shape}.png")))?);
        }
    }
    state.applications = Some(entries);
    state.devices.retain(|device| device.connected);
    for device in &mut state.devices {
        device.tracked = true;
        (device.model, device.battery) = match device.role {
            Role::Headset => ("Headset".into(), None),
            Role::Left => ("Controller".into(), Some(0.82)),
            Role::Right => ("Controller".into(), Some(0.76)),
            Role::Tracker => ("Tracker".into(), Some(0.6)),
            _ => ("Base station".into(), None),
        };
    }
    Ok(state)
}

fn picture(ctx: &Context, file: &Path) -> Result<Picture, Failed> {
    let image = image::open(file).map_err(|e| format!("{}: {e}", file.display()))?.to_rgba8();
    let average = image::imageops::resize(&image, 1, 1, image::imageops::FilterType::Triangle).get_pixel(0, 0).0;
    let size = [image.width() as usize, image.height() as usize];
    let options = TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear));
    let texture = ctx.load_texture(file.display().to_string(), ColorImage::from_rgba_unmultiplied(size, &image), options);
    Ok(Picture::Ready { texture, average: Color32::from_rgb(average[0], average[1], average[2]) })
}
