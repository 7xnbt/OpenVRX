//! PNG and ICO encoding of the rendered icons.

use crate::color::IconColors;
use crate::raster::{render, IconStyle, Image};

/// Sizes packed into `openvrx.ico`: every size Windows asks for across DPI
/// scales (16-px small icons at 100–250 %, 32/48-px large icons, 256-px tiles).
pub const ICO_SIZES: [u32; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];

/// One image as stored inside an ICO file (or an `RT_ICON` resource).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconImage {
    /// Width and height in pixels.
    pub size: u32,
    /// PNG stream (256 px) or 32-bit DIB with AND mask (smaller sizes).
    pub data: Vec<u8>,
}

/// Encode an image as PNG.
pub fn encode_png(img: &Image) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, img.width, img.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::High);
        let mut writer = enc.write_header().map_err(std::io::Error::other)?;
        writer.write_image_data(&img.rgba).map_err(std::io::Error::other)?;
    }
    Ok(out)
}

/// Encode an image as the 32-bit DIB (+ AND mask) used by classic icons.
pub fn encode_dib(img: &Image) -> Vec<u8> {
    let (w, h) = (img.width, img.height);
    let mask_stride = w.div_ceil(32) * 4;
    let xor_size = w * h * 4;
    let mask_size = mask_stride * h;
    let mut out = Vec::with_capacity((40 + xor_size + mask_size) as usize);
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&((h * 2) as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(xor_size + mask_size).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]); // resolution, palette counts
    for y in (0..h).rev() {
        for x in 0..w {
            let [r, g, b, a] = img.pixel(x, y);
            out.extend_from_slice(&[b, g, r, a]);
        }
    }
    for y in (0..h).rev() {
        let mut row = vec![0u8; mask_stride as usize];
        for x in 0..w {
            if img.pixel(x, y)[3] == 0 {
                row[(x / 8) as usize] |= 0x80 >> (x % 8);
            }
        }
        out.extend_from_slice(&row);
    }
    out
}

/// Render the app icon at every [`ICO_SIZES`] entry.
pub fn app_icon_images(colors: &IconColors) -> std::io::Result<Vec<IconImage>> {
    ICO_SIZES
        .iter()
        .map(|&size| {
            let img = render(size, &IconStyle::app_icon(size, *colors));
            let data = if size >= 256 { encode_png(&img)? } else { encode_dib(&img) };
            Ok(IconImage { size, data })
        })
        .collect()
}

/// Pack images into an `.ico` file.
pub fn build_ico(images: &[IconImage]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for img in images {
        let dim = if img.size >= 256 { 0 } else { img.size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(img.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += img.data.len() as u32;
    }
    for img in images {
        out.extend_from_slice(&img.data);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ico_directory_points_at_every_image() {
        let images = app_icon_images(&IconColors::default()).unwrap();
        let ico = build_ico(&images);
        assert_eq!(u16::from_le_bytes([ico[4], ico[5]]) as usize, ICO_SIZES.len());
        for (i, img) in images.iter().enumerate() {
            let e = 6 + i * 16;
            let len = u32::from_le_bytes(ico[e + 8..e + 12].try_into().unwrap()) as usize;
            let off = u32::from_le_bytes(ico[e + 12..e + 16].try_into().unwrap()) as usize;
            assert_eq!(&ico[off..off + len], img.data.as_slice());
        }
        // The 256-px entry is a PNG stream.
        assert_eq!(&images.last().unwrap().data[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn dib_has_double_height_header_and_mask() {
        let img = render(16, &IconStyle::app_icon(16, IconColors::default()));
        let dib = encode_dib(&img);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 32);
        assert_eq!(dib.len(), 40 + 16 * 16 * 4 + 4 * 16);
    }
}
