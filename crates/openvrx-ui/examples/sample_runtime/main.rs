//! A runtime with made-up answers, to see the app's pages filled (or, with
//! `--empty`, empty) without any hardware:
//!
//! ```text
//! set OPENVRX_INSTANCE=sample
//! cargo run -p openvrx-ui --example sample_runtime
//! cargo run -p openvrx-ui --bin openvrx-app
//! ```
//!
//! With `--room` there is a play area, so that the app doesn't open the room
//! setup.
//!
//! It refuses to start without `OPENVRX_INSTANCE`, or it would stand in for
//! the real runtime.

mod service;

use std::path::Path;
use std::sync::Arc;

use openvrx_brand::{ico, raster};
use openvrx_ipc::server::{serve_at, ServerHub, Service};
use openvrx_room_setup::RoomSetup;

use crate::service::SampleRuntime;

/// A picture for an application: two colors and a disc.
fn picture(number: u32) -> raster::Image {
    let (width, height) = if number % 5 == 4 { (300, 450) } else { (460, 215) };
    let colors = [[232, 208, 169], [193, 218, 214], [172, 209, 233], [109, 146, 155]];
    let (from, to): ([i32; 3], [i32; 3]) = (colors[number as usize % 4], colors[(number as usize + 2) % 4]);
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let t = (x * 100 / width as i32 + y * 100 / height as i32) / 2;
            let disc = (x - width as i32 / 2).pow(2) + (y - height as i32 / 2).pow(2) < 70 * 70;
            for (a, b) in from.into_iter().zip(to) {
                let shade = a + (b - a) * t / 100;
                rgba.push(if disc { shade * 2 / 3 } else { shade } as u8);
            }
            rgba.push(255);
        }
    }
    raster::Image { width, height, rgba }
}

fn pictures(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    (0..15).try_for_each(|number| std::fs::write(folder.join(format!("{number}.png")), ico::encode_png(&picture(number))?))
}

/// Stand in for the compositor's mirror: a pattern that tells the eyes apart.
#[cfg(windows)]
fn mirror() -> std::io::Result<()> {
    use openvrx_core::time::shared_now_ns;
    use openvrx_ipc::shared::{mirror_block_name, MirrorBlock, SharedBlock, MIRROR_BOTH, MIRROR_RIGHT};

    let block = SharedBlock::<MirrorBlock>::create(&mirror_block_name())?;
    block.publish();
    let draw = move || loop {
        let now = shared_now_ns();
        if let Some(request) = block.wanted(now) {
            let both = request.view == MIRROR_BOTH;
            let eyes = if both { 2 } else { 1 };
            // As large as fits, with eyes of 9 to 10.
            let eye = (request.width / eyes).min(request.height * 9 / 10).clamp(16, 1512);
            let (width, height) = (eye * eyes, eye * 10 / 9);
            let moving = (now / 8_000_000) as u32 % eye;
            let shown = MirrorBlock::publish(&block, width, height, now, |pixels| {
                for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
                    let (x, y) = (i as u32 % width, i as u32 / width);
                    let right = if both { x >= eye } else { request.view == MIRROR_RIGHT };
                    let x = x % eye;
                    let checker = (x * 8 / eye + y * 8 / height) % 2 == 0;
                    let shade = if x.abs_diff(moving) < 3 {
                        250
                    } else if checker {
                        150
                    } else {
                        110
                    };
                    pixel.copy_from_slice(&[if right { shade } else { 60 }, shade, if right { 60 } else { shade }, 255]);
                }
            });
            if !shown {
                eprintln!("the picture wasn't taken");
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(16));
    };
    std::thread::Builder::new().name("sample-mirror".into()).spawn(draw).map(|_| ())
}

#[cfg(not(windows))]
fn mirror() -> std::io::Result<()> {
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), String> {
    if openvrx_ipc::protocol::instance_suffix().is_empty() {
        return Err("set OPENVRX_INSTANCE first: this must not stand in for the real runtime".into());
    }
    let filled = !std::env::args().any(|a| a == "--empty");
    let folder = openvrx_core::logging::runtime_dir().join("sample-pictures");
    pictures(&folder).map_err(|e| e.to_string())?;
    if filled {
        mirror().map_err(|e| e.to_string())?;
    }
    let hub = ServerHub::default();
    let service = Arc::new(SampleRuntime::new(filled, Some(folder), hub.clone()));
    if std::env::args().any(|a| a == "--room") {
        let room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
        service.set_room_setup_toml(&toml::to_string(&room).map_err(|e| e.to_string())?).await?;
    }
    let ended = service.ended.subscribe();
    let endpoint = openvrx_ipc::protocol::endpoint();
    println!("answering at {endpoint}");
    serve_at(endpoint, service.clone(), hub, ended).await?;
    println!("was asked to start {:?}", service.launched());
    Ok(())
}
