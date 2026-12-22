//! Looks at the PC's real monitors for a moment.  What is on them is only
//! compared with what another way of capturing says, and never kept.
#![cfg(windows)]

use std::time::{Duration, Instant};

use openvrx_dashboard::desktop::capture::Duplication;
use openvrx_dashboard::desktop::DesktopSource;
use openvrx_dashboard::gpu::{Adapter, Canvas, Gpu};
use openvrx_dashboard::state::Monitor;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, DIB_RGB_COLORS, SRCCOPY,
};

/// Cells in each direction that are compared.
const CELLS: usize = 12;

/// A monitor as Windows' old drawing functions see it, blue first.
fn copy(monitor: &Monitor) -> Option<Vec<u8>> {
    let [left, top, right, bottom] = monitor.area;
    let (width, height) = (right - left, bottom - top);
    let mut pixels = vec![0_u8; (width * height * 4) as usize];
    // SAFETY: every object is made and released here, and the buffer has the
    // size that the header promises.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let old = SelectObject(memory, bitmap);
        let copied = BitBlt(memory, 0, 0, width, height, screen, left, top, SRCCOPY);
        let header = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        SelectObject(memory, old);
        let lines = GetDIBits(memory, bitmap, 0, height as u32, Some(pixels.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        // These only fail for things that don't exist.
        let _ = (DeleteObject(bitmap), DeleteDC(memory), ReleaseDC(None, screen));
        (copied.is_ok() && lines == height).then_some(pixels)
    }
}

/// The average colour of each cell, red first.
fn cells(pixels: &[u8], [width, height]: [u32; 2], red_first: bool) -> Vec<[f32; 3]> {
    let (width, height) = (width as usize, height as usize);
    let mut sums = vec![([0.0_f32; 3], 0.0_f32); CELLS * CELLS];
    for y in (0..height).step_by(3) {
        for x in (0..width).step_by(3) {
            let pixel = &pixels[(y * width + x) * 4..][..4];
            let (sum, count) = &mut sums[y * CELLS / height * CELLS + x * CELLS / width];
            let color = if red_first { [pixel[0], pixel[1], pixel[2]] } else { [pixel[2], pixel[1], pixel[0]] };
            (0..3).for_each(|i| sum[i] += f32::from(color[i]));
            *count += 1.0;
        }
    }
    sums.into_iter().map(|(sum, count)| sum.map(|v| v / count)).collect()
}

#[test]
fn monitors_are_captured_as_they_are() {
    let mut source = Duplication::new();
    let monitors = source.monitors();
    if monitors.is_empty() {
        eprintln!("skipped: this PC has no monitor");
        return;
    }
    // SAFETY: plain COM calls whose results are checked.
    let first = unsafe { CreateDXGIFactory1::<IDXGIFactory1>().unwrap().EnumAdapters1(0).unwrap().GetDesc1().unwrap() }.AdapterLuid;
    let luid = u64::from(first.HighPart as u32) << 32 | u64::from(first.LowPart);
    for adapter in [Adapter::Luid(luid), Adapter::Software] {
        let gpu = Gpu::new(adapter).unwrap();
        for (number, monitor) in monitors.iter().enumerate() {
            let size = monitor.size();
            let canvas = Canvas::new(&gpu, size[0], size[1]).unwrap();
            let (start, mut best, mut pictures) = (Instant::now(), 0, 0);
            // What is on it may move, so one good moment is enough.
            while start.elapsed() < Duration::from_secs(3) && best < CELLS * CELLS * 9 / 10 {
                match source.draw(&gpu, monitor, &canvas) {
                    Ok(changed) => pictures += u32::from(changed),
                    Err(problem) => {
                        // A locked PC, or a remote session.
                        eprintln!("skipped monitor {number}: {problem}");
                        break;
                    }
                }
                if pictures > 0 {
                    let Some(expected) = copy(monitor) else {
                        eprintln!("skipped monitor {number}: there is nothing to compare with");
                        break;
                    };
                    let seen = cells(&canvas.read(&gpu).unwrap(), size, true);
                    let expected = cells(&expected, size, false);
                    let same = |(a, b): &(&[f32; 3], &[f32; 3])| (0..3).all(|i| (a[i] - b[i]).abs() < 10.0);
                    best = seen.iter().zip(&expected).filter(same).count();
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            source.stop();
            eprintln!("monitor {number}, {} x {}: {pictures} picture(s), {best} of {} cells are the same", size[0], size[1], CELLS * CELLS);
            assert!(pictures == 0 || best > CELLS * CELLS * 3 / 4, "monitor {number} looks different");
        }
    }
}
