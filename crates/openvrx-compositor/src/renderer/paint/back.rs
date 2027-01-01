//! Images on their way back from the graphics card.
//!
//! Nothing waits for them: the card copies one into memory that the processor
//! can read, and some refreshes later it is there.

#[cfg_attr(windows, path = "back/windows.rs")]
#[cfg_attr(target_os = "linux", path = "back/linux.rs")]
mod system;

pub use system::{Back, Rows};

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::gpu::{AdapterChoice, Gpu};
    use crate::renderer::backend::{hand_over, RGBA8_SRGB};
    use crate::renderer::paint::tools::{fill, fillable, Level};

    /// Wait for it.  Only a test does that.
    fn arrived(back: &Back, gpu: &Gpu) -> Rows {
        let start = Instant::now();
        loop {
            match back.rows(gpu) {
                Some(rows) => return rows,
                None => assert!(start.elapsed() < Duration::from_secs(10), "it never comes back"),
            }
            std::thread::yield_now();
        }
    }

    #[test]
    fn an_image_comes_back_row_by_row_and_again_with_other_pixels() {
        let gpu = Gpu::new(AdapterChoice::Software, true).expect("the software renderer works everywhere");
        // A width that no card's rows end at.
        let size = [37, 5];
        let image = fillable(&gpu, RGBA8_SRGB, size).expect("a texture");
        let mut back = Back::new(&gpu, size, RGBA8_SRGB).expect("memory for it");
        for round in 0..3u8 {
            let pixels: Vec<u8> = (0..size[0] * size[1] * 4).map(|n| n as u8 ^ (round * 85)).collect();
            fill(&gpu, &image, Level { size, pixels: &pixels }).expect("it is filled");
            back.ask(&gpu, &image).expect("it is copied");
            hand_over(&gpu).expect("the card has it");
            let rows = arrived(&back, &gpu);
            let read = std::thread::scope(|scope| {
                // SAFETY: the image has these rows, and is given back only later.
                let read = || (0..size[1] as usize).flat_map(|y| unsafe { rows.row(y, size[0] as usize * 4) }.to_vec()).collect::<Vec<u8>>();
                scope.spawn(read).join().expect("another thread reads it")
            });
            assert!(read == pixels, "round {round}");
            drop(rows);
            back.done(&gpu);
        }
    }
}
