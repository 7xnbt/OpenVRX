//! Regenerates the brand assets in `assets/brand/` from the vector geometry.
//!
//! ```text
//! cargo run -p openvrx-brand --features png --bin openvrx-brandgen -- [output-dir]
//! ```

use std::path::PathBuf;

use openvrx_brand::color::{IconColors, Swatches};
use openvrx_brand::ico::{app_icon_images, build_ico, encode_png};
use openvrx_brand::raster::{render, render_swatch, IconStyle};
use openvrx_brand::svg::{icon_svg, logo_svg};

fn main() -> std::io::Result<()> {
    let out = std::env::args_os().nth(1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("assets/brand"));
    std::fs::create_dir_all(&out)?;
    let swatches = Swatches::default();
    let colors = IconColors::from_swatches(&swatches);
    let mut written = Vec::new();
    let mut write = |name: String, bytes: Vec<u8>| -> std::io::Result<()> {
        std::fs::write(out.join(&name), bytes)?;
        written.push(name);
        Ok(())
    };

    write("openvrx-icon.svg".into(), icon_svg(&colors).into_bytes())?;
    // The bare logo for light backgrounds (slate headset) and dark ones (ice).
    let on_light = IconColors { glyph: swatches.slate, ..colors };
    let on_dark = IconColors { glyph: swatches.ice, ..colors };
    write("openvrx-logo-on-light.svg".into(), logo_svg(&on_light).into_bytes())?;
    write("openvrx-logo-on-dark.svg".into(), logo_svg(&on_dark).into_bytes())?;
    for size in [16, 24, 32, 48, 64, 128, 256, 512, 1024] {
        let img = render(size, &IconStyle::app_icon(size, colors));
        write(format!("openvrx-icon-{size}.png"), encode_png(&img)?)?;
    }
    for (suffix, c) in [("on-light", on_light), ("on-dark", on_dark)] {
        let img = render(512, &IconStyle::logo(512, c));
        write(format!("openvrx-logo-{suffix}-512.png"), encode_png(&img)?)?;
    }
    for (name, rgb) in swatches.named() {
        write(format!("swatch-{}.png", name.to_lowercase()), encode_png(&render_swatch(64, rgb))?)?;
    }
    write("openvrx.ico".into(), build_ico(&app_icon_images(&colors)?))?;

    for name in &written {
        println!("wrote {}", out.join(name).display());
    }
    Ok(())
}
