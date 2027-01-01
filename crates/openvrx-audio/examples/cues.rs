//! Write the dashboard's sounds as `.wav` files, to listen to them or to
//! look at them:
//!
//! ```text
//! cargo run -p openvrx-audio --example cues -- <folder>
//! ```

use openvrx_audio::cues::Cue;

const RATE: u32 = 48_000;

/// One channel of 16-bit samples.
fn wav(samples: &[f32]) -> Vec<u8> {
    let data: Vec<u8> = samples.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16).to_le_bytes()).collect();
    let length = data.len() as u32;
    let mut file = Vec::with_capacity(44 + data.len());
    file.extend(b"RIFF");
    file.extend((36 + length).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend([1u16, 1].map(u16::to_le_bytes).concat());
    file.extend([RATE, RATE * 2].map(u32::to_le_bytes).concat());
    file.extend([2u16, 16].map(u16::to_le_bytes).concat());
    file.extend(b"data");
    file.extend(length.to_le_bytes());
    file.extend(data);
    file
}

fn main() -> std::io::Result<()> {
    let Some(folder) = std::env::args_os().nth(1).map(std::path::PathBuf::from) else {
        eprintln!("say in which folder the files are to be written");
        std::process::exit(2);
    };
    std::fs::create_dir_all(&folder)?;
    for cue in Cue::ALL {
        let file = folder.join(format!("{cue:?}.wav").to_lowercase());
        std::fs::write(&file, wav(&cue.samples(RATE)))?;
        println!("{}", file.display());
    }
    Ok(())
}
