//! The pictures of cameras as red, green and blue.

/// `ECameraVideoStreamFormat`.
pub(super) mod format {
    pub const RAW10: i32 = 1;
    pub const NV12: i32 = 2;
    pub const RGB24: i32 = 3;
    pub const NV12_2: i32 = 4;
    pub const YUYV16: i32 = 5;
    pub const BAYER16BG: i32 = 6;
    pub const MJPEG: i32 = 7;
    pub const RGBX32: i32 = 8;

    /// Formats that can be shown, the cheapest to turn into colours first.
    pub const SHOWN: [i32; 7] = [RGBX32, RGB24, YUYV16, NV12, NV12_2, BAYER16BG, MJPEG];

    pub fn name(format: i32) -> String {
        match format {
            RAW10 => "RAW10".into(),
            NV12 => "NV12".into(),
            RGB24 => "RGB24".into(),
            NV12_2 => "NV12 (twice as high)".into(),
            YUYV16 => "YUYV16".into(),
            BAYER16BG => "Bayer BG (16 bits)".into(),
            MJPEG => "MJPEG".into(),
            RGBX32 => "RGBX32".into(),
            other => format!("format {other}"),
        }
    }
}

/// Which numbers of video stand for black and white.  Drivers don't say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Range {
    /// 16 to 235, as television has it.
    #[default]
    Studio,
    /// 0 to 255, as photos have it.
    Full,
}

impl Range {
    /// The range of a picture's numbers: full if some of its brightness is
    /// clearly outside of the studio's.  A camera that has shown that once
    /// keeps it, or its pictures would flicker.
    pub fn seen(self, format: i32, [width, height]: [u32; 2], data: &[u8]) -> Self {
        /// Every so many pixels are looked at; odd, for all columns' turn.
        const STEP: usize = 13;
        let pixels = width as usize * height as usize;
        let apart = match format {
            format::YUYV16 => 2,
            format::NV12 | format::NV12_2 => 1,
            _ => return self,
        };
        if self == Range::Full {
            return self;
        }
        let (mut looked, mut outside) = (0usize, 0usize);
        for luma in data.iter().step_by(apart).take(pixels).step_by(STEP) {
            looked += 1;
            outside += usize::from(!(6..=246).contains(luma));
        }
        if outside * 200 > looked {
            Range::Full
        } else {
            Range::Studio
        }
    }

    /// The numbers that turn video (BT.601) into colours, times 256: what
    /// black is, the brightness, and red, twice green and blue.
    fn weights(self) -> [i32; 6] {
        match self {
            Range::Studio => [16, 298, 409, 100, 208, 516],
            Range::Full => [0, 256, 359, 88, 183, 454],
        }
    }

    /// One pixel of video as RGB.
    fn rgb(self, y: u8, u: u8, v: u8) -> [u8; 3] {
        colored(self.weights(), y, u, v)
    }
}

#[inline(always)]
fn colored([black, bright, red, green_u, green_v, blue]: [i32; 6], y: u8, u: u8, v: u8) -> [u8; 3] {
    let (d, e) = (i32::from(u) - 128, i32::from(v) - 128);
    let c = bright * (i32::from(y) - black) + 128;
    [c + red * e, c - green_u * d - green_v * e, c + blue * d].map(|value| (value >> 8).clamp(0, 255) as u8)
}

/// The colours of an NV12 picture, which has one for every two by two pixels:
/// between the four nearest, or squares would show at every edge.
struct SmoothColors<'a> {
    /// Rows as long as those of the brightness, a pair of numbers after the
    /// other; empty without colours.
    chroma: &'a [u8],
    width: usize,
    /// Pairs in a row, and rows.
    size: [usize; 2],
    /// A row between two of them, times four, with the first and the last
    /// once more at the ends.
    between: [Vec<u16>; 2],
    /// The row that was asked for.
    row: [Vec<u8>; 2],
}

impl<'a> SmoothColors<'a> {
    fn new(chroma: &'a [u8], width: usize, height: usize) -> Self {
        let size = [width / 2, height / 2];
        let there = size[0] > 0 && size[1] > 0 && chroma.len() >= size[1] * width;
        Self {
            chroma: if there { chroma } else { &[] },
            width,
            size,
            between: std::array::from_fn(|_| vec![0; size[0] + 2]),
            // Room for a last pixel without a partner.
            row: std::array::from_fn(|_| vec![128; size[0] * 2 + 1]),
        }
    }

    /// The two numbers of every pixel in row `y`.  Each pair is in the middle
    /// of its four pixels: the nearest counts three times as much as the next.
    fn row(&mut self, y: usize) -> &[Vec<u8>; 2] {
        if self.chroma.is_empty() {
            return &self.row;
        }
        let [across, down] = self.size;
        let near = (y / 2).min(down - 1);
        let next = if y.is_multiple_of(2) { near.saturating_sub(1) } else { (near + 1).min(down - 1) };
        let [near, next] = [near, next].map(|row| &self.chroma[row * self.width..][..across * 2]);
        for (part, (between, row)) in self.between.iter_mut().zip(&mut self.row).enumerate() {
            for ((into, near), next) in between[1..].iter_mut().zip(near.chunks_exact(2)).zip(next.chunks_exact(2)) {
                *into = u16::from(near[part]) * 3 + u16::from(next[part]);
            }
            between[0] = between[1];
            between[across + 1] = between[across];
            for (into, near) in row.chunks_exact_mut(2).zip(between.windows(3)) {
                into[0] = ((near[1] * 3 + near[0] + 8) >> 4) as u8;
                into[1] = ((near[1] * 3 + near[2] + 8) >> 4) as u8;
            }
            row[across * 2] = row[across * 2 - 1];
        }
        &self.row
    }
}

/// Turn pixels of a format into RGBA.  Returns the size, which only a JPEG
/// picture decides for itself.
pub(super) fn to_rgba(format: i32, [width, height]: [u32; 2], data: &[u8], range: Range) -> Result<([u32; 2], Vec<u8>), String> {
    if format == format::MJPEG {
        let picture = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg).map_err(|e| format!("the JPEG picture can't be read: {e}"))?;
        let picture = picture.to_rgba8();
        return Ok(([picture.width(), picture.height()], picture.into_raw()));
    }
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err(format!("it is {width}×{height} pixels"));
    }
    let pixels = w * h;
    let needed = match format {
        format::RGB24 => pixels * 3,
        format::RGBX32 => pixels * 4,
        format::YUYV16 | format::BAYER16BG => pixels * 2,
        // Some drivers leave out the colours of the grey pictures of their
        // tracking cameras.
        format::NV12 | format::NV12_2 if data.len() < pixels + pixels / 2 => pixels,
        format::NV12 | format::NV12_2 => pixels + pixels / 2,
        other => return Err(format!("{} can't be shown", format::name(other))),
    };
    if data.len() < needed {
        return Err(format!("it has {} bytes, and {width}×{height} {} pixels need {needed}", data.len(), format::name(format)));
    }
    let mut rgba = vec![255u8; pixels * 4];
    match format {
        format::RGB24 => {
            for (out, rgb) in rgba.chunks_exact_mut(4).zip(data.chunks_exact(3)) {
                out[..3].copy_from_slice(rgb);
            }
        }
        format::RGBX32 => {
            for (out, rgbx) in rgba.chunks_exact_mut(4).zip(data.chunks_exact(4)) {
                out[..3].copy_from_slice(&rgbx[..3]);
            }
        }
        format::YUYV16 => {
            for (out, yuyv) in rgba.chunks_exact_mut(8).zip(data.chunks_exact(4)) {
                let (u, v) = (yuyv[1], yuyv[3]);
                out[..3].copy_from_slice(&range.rgb(yuyv[0], u, v));
                out[4..7].copy_from_slice(&range.rgb(yuyv[2], u, v));
            }
        }
        format::NV12 | format::NV12_2 => {
            let (luma, chroma) = data.split_at(pixels);
            let mut colors = SmoothColors::new(chroma, w, h);
            let weights = range.weights();
            for ((y, out), luma) in rgba.chunks_exact_mut(w * 4).enumerate().zip(luma.chunks_exact(w)) {
                let [us, vs] = colors.row(y);
                for (((out, luma), u), v) in out.chunks_exact_mut(4).zip(luma).zip(us).zip(vs) {
                    let [r, g, b] = colored(weights, *luma, *u, *v);
                    out.copy_from_slice(&[r, g, b, 255]);
                }
            }
        }
        format::BAYER16BG => {
            // Blue, green / green, red; ten bits in sixteen.
            let sample = |x: usize, y: usize| {
                let (x, y) = (x.min(w - 1), y.min(h - 1));
                let at = (y * w + x) * 2;
                (u16::from_le_bytes([data[at], data[at + 1]]) >> 2).min(255) as u8
            };
            for y in (0..h).step_by(2) {
                for x in (0..w).step_by(2) {
                    let blue = sample(x, y);
                    let green = ((u16::from(sample(x + 1, y)) + u16::from(sample(x, y + 1))) / 2) as u8;
                    let red = sample(x + 1, y + 1);
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        if x + dx < w && y + dy < h {
                            let at = ((y + dy) * w + x + dx) * 4;
                            rgba[at..at + 3].copy_from_slice(&[red, green, blue]);
                        }
                    }
                }
            }
        }
        _ => unreachable!("checked above"),
    }
    Ok(([width, height], rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(format: i32, size: [u32; 2], data: &[u8]) -> Result<([u32; 2], Vec<u8>), String> {
        to_rgba(format, size, data, Range::Studio)
    }

    #[test]
    fn pictures_of_every_shown_format_become_colors() {
        let two = [2, 1];
        assert_eq!(rgba(format::RGB24, two, &[1, 2, 3, 4, 5, 6]).unwrap().1, [1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(rgba(format::RGBX32, two, &[1, 2, 3, 0, 4, 5, 6, 0]).unwrap().1, [1, 2, 3, 255, 4, 5, 6, 255]);
        // Studio black and white, without colour.
        assert_eq!(rgba(format::YUYV16, two, &[16, 128, 235, 128]).unwrap().1, [0, 0, 0, 255, 255, 255, 255, 255]);
        let nv12 = rgba(format::NV12, [2, 2], &[235, 235, 16, 16, 128, 128]).unwrap().1;
        assert_eq!((&nv12[..4], &nv12[8..12]), (&[255, 255, 255, 255][..], &[0, 0, 0, 255][..]));
        // Blue 1023, greens 512, red 0.
        let bayer: Vec<u8> = [1023u16, 512, 512, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(&rgba(format::BAYER16BG, [2, 2], &bayer).unwrap().1[..4], &[0, 128, 255, 255]);
    }

    #[test]
    fn the_colors_of_nv12_have_no_steps() {
        // Red grows evenly to the right and down, in every colour's middle.
        let (width, height) = (16usize, 8usize);
        let mut data = vec![128u8; width * height];
        for y in 0..height / 2 {
            data.extend((0..width / 2).flat_map(|x| [128, 100 + 8 * x as u8 + 4 * y as u8]));
        }
        let (_, rgba) = to_rgba(format::NV12, [16, 8], &data, Range::Full).unwrap();
        let red = |x: usize, y: usize| f32::from(rgba[(y * width + x) * 4]);
        for y in 1..height - 1 {
            for x in 1..width - 1 {
                let v = 100.0 + 8.0 * ((x as f32 - 0.5) / 2.0) + 4.0 * ((y as f32 - 0.5) / 2.0);
                let wanted = 128.0 + 1.402 * (v - 128.0);
                assert!((red(x, y) - wanted).abs() < 1.6, "{} instead of {wanted} at {x}, {y}", red(x, y));
            }
        }
        // Sides without a partner.
        assert!(rgba.len() == 16 * 8 * 4 && to_rgba(format::NV12, [3, 3], &[128; 14], Range::Full).is_ok());
    }

    #[test]
    fn grey_pictures_without_colours_are_shown_grey() {
        let (size, rgba) = rgba(format::NV12, [2, 2], &[16, 235, 16, 235]).expect("a picture");
        assert_eq!(size, [2, 2]);
        assert_eq!(&rgba[..8], &[0, 0, 0, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn pictures_that_cant_be_shown_are_refused_with_a_reason() {
        assert!(rgba(format::RAW10, [2, 2], &[0; 8]).unwrap_err().contains("RAW10"));
        assert!(rgba(format::RGB24, [2, 2], &[0; 3]).unwrap_err().contains("bytes"));
        assert!(rgba(format::RGB24, [0, 2], &[0; 3]).is_err());
        assert!(rgba(format::MJPEG, [2, 2], &[1, 2, 3]).is_err());
    }

    #[test]
    fn black_and_white_are_found_for_either_range() {
        let size = [64, 64];
        let mut studio = vec![16u8; 64 * 64];
        studio[2000..].fill(235);
        assert_eq!(Range::default().seen(format::NV12, size, &studio), Range::Studio);
        // A few pixels beyond it are the camera's sharpening.
        studio[7] = 255;
        assert_eq!(Range::default().seen(format::NV12, size, &studio), Range::Studio);
        let mut full = studio.clone();
        full[1000..1400].fill(255);
        let range = Range::default().seen(format::NV12, size, &full);
        assert_eq!(range, Range::Full);
        assert_eq!(range.seen(format::NV12, size, &studio), Range::Full, "it doesn't flicker");
        assert_eq!((range.rgb(255, 128, 128), range.rgb(16, 128, 128)), ([255; 3], [16; 3]));
        // The colours of YUYV don't count.
        let yuyv: Vec<u8> = (0..64 * 64).flat_map(|_| [100u8, 255]).collect();
        assert_eq!(Range::default().seen(format::YUYV16, size, &yuyv), Range::Studio);
    }
}
