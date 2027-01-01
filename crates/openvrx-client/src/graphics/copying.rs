//! What has to be true before a program's texture is copied, whatever the
//! graphics API: none of them checks it in a way that a game survives.

use std::sync::Mutex;

use openvrx_core::display::PixelRect;
use openvrx_ipc::formats;

use crate::connection::lock;
use crate::ClientError;

/// How many textures [`Kept`] keeps.  Two eyes of different sizes and a few
/// overlays fit in.
const MOST_KEPT: usize = 4;

/// One side of a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Texture {
    pub width: u32,
    pub height: u32,
    /// Array slices.
    pub slices: u32,
    /// Samples per pixel.
    pub samples: u32,
    /// `DXGI_FORMAT`, typed or typeless.
    pub format: u32,
}

/// The pixels to copy, as their edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Area {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

fn refuse<T>(message: String) -> Result<T, ClientError> {
    Err(ClientError::Graphics(message))
}

/// Check that `region` of slice `from_slice` of `from` can go to the upper
/// left corner of slice `to_slice` of `to`.
pub(super) fn check(from: &Texture, from_slice: u32, region: PixelRect, to: &Texture, to_slice: u32) -> Result<Area, ClientError> {
    let edges = |start: i32, size: u32, limit: u32| {
        let start = u32::try_from(start).ok()?;
        let end = start.checked_add(size)?;
        (size > 0 && end <= limit).then_some((start, end))
    };
    let (Some((left, right)), Some((top, bottom))) = (edges(region.x, region.width, from.width), edges(region.y, region.height, from.height)) else {
        return refuse(format!("{region:?} is not a part of the program's texture of {}x{} pixels", from.width, from.height));
    };
    if from_slice >= from.slices {
        return refuse(format!("the program's texture has {} slices and no number {from_slice}", from.slices));
    }
    if region.width > to.width || region.height > to.height || to_slice >= to.slices {
        return refuse(format!(
            "{}x{} pixels for slice {to_slice} don't fit into an image of {}x{} pixels and {} slices",
            region.width, region.height, to.width, to.height, to.slices
        ));
    }
    let family = |format| formats::for_copies_of(format, false);
    let Some(format) = family(from.format).filter(|f| family(to.format).is_some_and(|t| t.texture == f.texture)) else {
        return refuse(format!("a texture of format {} can't be copied into one of format {}", from.format, to.format));
    };
    if format.depth {
        // Direct3D copies depth only as a whole, and none of the APIs can
        // average it.
        let size = (from.width, from.height);
        if from.samples > 1 || size != (region.width, region.height) || size != (to.width, to.height) {
            return refuse("a depth texture can only be copied whole, into one of its size, and not when it is multisampled".into());
        }
    }
    Ok(Area { left, top, right, bottom })
}

/// True for depth formats, typed or typeless.
pub(super) fn is_depth(format: u32) -> bool {
    formats::for_copies_of(format, false).is_some_and(|f| f.depth)
}

/// The format to average samples in: a typeless texture needs to be told.
#[cfg(windows)]
pub(super) fn typed(format: u32) -> u32 {
    match format {
        27 => formats::RGBA8_SRGB,
        90 => formats::BGRA8_SRGB,
        9 => formats::RGBA16F,
        23 => formats::RGB10A2,
        other => other,
    }
}

/// Textures that multisampled ones are resolved into, kept for the next
/// frame.
pub(super) struct Kept<T>(Mutex<Vec<T>>);

impl<T: Clone> Kept<T> {
    pub(super) fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// One that `fits`, or what `make` makes.
    pub(super) fn get(&self, fits: impl Fn(&T) -> bool, make: impl FnOnce() -> Result<T, ClientError>) -> Result<T, ClientError> {
        let mut kept = lock(&self.0);
        if let Some(texture) = kept.iter().find(|t| fits(t)) {
            return Ok(texture.clone());
        }
        let texture = make()?;
        if kept.len() >= MOST_KEPT {
            // Whoever has the GPU work with it holds on to it.
            kept.remove(0);
        }
        kept.push(texture.clone());
        Ok(texture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: Texture = Texture { width: 100, height: 50, slices: 2, samples: 1, format: 28 };
    const TO: Texture = Texture { width: 60, height: 50, slices: 2, samples: 1, format: 27 };

    fn rect(x: i32, y: i32, width: u32, height: u32) -> PixelRect {
        PixelRect { x, y, width, height }
    }

    #[test]
    fn a_part_is_found_where_it_is() {
        let area = check(&FROM, 1, rect(40, 10, 60, 40), &TO, 1).unwrap();
        assert_eq!(area, Area { left: 40, top: 10, right: 100, bottom: 50 });
    }

    #[test]
    fn what_lies_outside_is_refused() {
        for (region, from_slice, to_slice) in [
            (rect(41, 10, 60, 40), 0, 0),
            (rect(-1, 0, 10, 10), 0, 0),
            (rect(0, i32::MIN, 10, 10), 0, 0),
            (rect(0, 0, 0, 10), 0, 0),
            (rect(i32::MAX, 0, u32::MAX, 10), 0, 0),
            (rect(0, 0, 61, 10), 0, 0),
            (rect(0, 0, 10, 10), 2, 0),
            (rect(0, 0, 10, 10), 0, 2),
        ] {
            assert!(check(&FROM, from_slice, region, &TO, to_slice).is_err(), "{region:?} of {from_slice} to {to_slice}");
        }
    }

    #[test]
    fn only_like_goes_to_like() {
        let region = rect(0, 0, 50, 50);
        let to = |format| check(&FROM, 0, region, &Texture { format, ..TO }, 0);
        assert!(to(29).is_ok() && to(28).is_ok());
        assert!(to(87).is_err(), "red and blue would change places");
        assert!(to(10).is_err());
        assert!(check(&Texture { format: 2, ..FROM }, 0, region, &TO, 0).is_err());
    }

    #[test]
    fn depth_goes_as_a_whole_or_not_at_all() {
        let from = Texture { width: 60, format: formats::D32F, ..FROM };
        let to = Texture { format: 39, ..TO };
        assert!(check(&from, 0, rect(0, 0, 60, 50), &to, 1).is_ok());
        assert!(check(&from, 0, rect(0, 0, 59, 50), &to, 1).is_err());
        assert!(check(&Texture { samples: 4, ..from }, 0, rect(0, 0, 60, 50), &to, 1).is_err());
    }

    #[test]
    fn a_few_textures_are_kept_and_the_oldest_goes_first() {
        let (kept, made) = (Kept::new(), std::cell::Cell::new(0));
        let get = |size: u32| {
            let make = || {
                made.set(made.get() + 1);
                Ok(size)
            };
            kept.get(|texture| *texture == size, make).unwrap()
        };
        for _ in 0..3 {
            for size in 1..=MOST_KEPT as u32 {
                assert_eq!(get(size), size);
            }
        }
        assert_eq!(made.get(), MOST_KEPT, "each was made once");
        get(100);
        get(2);
        assert_eq!(made.get(), MOST_KEPT + 1);
        get(1);
        assert_eq!(made.get(), MOST_KEPT + 2, "the first one had to go");
        let failed = kept.get(|_| false, || refuse("no memory".into()));
        assert!(failed.is_err());
        get(1);
        assert_eq!(made.get(), MOST_KEPT + 2, "a failure takes nothing away");
    }
}
