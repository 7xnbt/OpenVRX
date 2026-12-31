//! Fixed foveated rendering: the edges of each eye's picture are drawn with
//! fewer runs of the program's pixel shaders.
//!
//! The lenses blur the edges anyway, so a pixel shader that runs once for
//! a block of 2×2 or 4×4 pixels there is hardly seen, and saves GPU time.
//! That only works while the program draws, so it has to happen in the
//! program's own process, with its own device: the runtime only ever sees
//! the finished pictures.
//!
//! What is here doesn't depend on a graphics API:
//!
//! * [`Zones`]: how far from the centre of a view each rate applies, from
//!   the user's strength (0 to 1);
//! * [`EyeArea`]: where an eye's picture is in a texture the program hands
//!   over, and where straight ahead is in it;
//! * [`rate_map`]: the shading rate of each tile of a render target that
//!   has the size of such a texture;
//! * [`choose`]: whether a render target the program binds is one of them;
//! * [`Drawn`]: what came of that so far, so that nobody is told that it
//!   works in a program whose targets never are;
//! * [`Report`]: says in the log whether foveation is on, once per change.
//!
//! Which APIs can do it is up to [`crate::graphics::GraphicsDevice::foveate`]:
//! Direct3D 11 on NVIDIA's cards, through NvAPI ([`d3d11`]).  The others
//! say why not.

#[cfg(windows)]
pub mod d3d11;
#[cfg(windows)]
mod nvapi;

use std::time::{Duration, Instant};

use openvrx_core::display::Fov;

/// How long a program may hand over pictures without drawing into a target
/// of their size before the log says that nothing is foveated.
const PATIENCE: Duration = Duration::from_secs(10);

/// How coarsely a tile is shaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Rate {
    /// Once per pixel.
    Full = 0,
    /// Once per 2×2 pixels.
    Half = 1,
    /// Once per 4×4 pixels.
    Quarter = 2,
}

/// Where each rate applies, as distances from the centre of a view.  A
/// distance of 1 is the edge of the view's picture straight to the side (or
/// straight up); the corners are about 1.4 away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zones {
    /// Up to here every pixel is shaded.
    pub full: f32,
    /// Up to here 2×2 pixels at a time; further out 4×4.
    pub half: f32,
}

impl Zones {
    /// The zones for the user's strength: `None` for 0, which is off.
    ///
    /// The weakest setting only touches what is outside the circle that
    /// fits into the picture; the strongest keeps a third of it sharp.
    pub fn for_strength(strength: f32) -> Option<Self> {
        if !strength.is_finite() || strength <= 0.0 {
            return None;
        }
        let s = strength.min(1.0);
        Some(Self { full: 0.8 - 0.45 * s, half: 1.15 - 0.4 * s })
    }

    /// The rate at `distance` from the centre.
    pub fn rate_at(&self, distance: f32) -> Rate {
        if distance <= self.full {
            Rate::Full
        } else if distance <= self.half {
            Rate::Half
        } else {
            Rate::Quarter
        }
    }
}

/// Where straight ahead is in a picture drawn with `fov`: 0 to 1 from the
/// left and from the top.  Lenses look a little inwards, so it isn't the
/// middle.
pub fn centre_of(fov: &Fov) -> [f32; 2] {
    let across = |low: f32, high: f32| if high > low && low.is_finite() && high.is_finite() { (-low / (high - low)).clamp(0.0, 1.0) } else { 0.5 };
    [across(fov.left, fov.right), 1.0 - across(fov.down, fov.up)]
}

/// An eye's picture in a texture the program draws into.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EyeArea {
    /// 0 for the left eye, 1 for the right one.
    pub eye: usize,
    /// Width and height of the texture in pixels.
    pub texture: [u32; 2],
    /// The part of the texture with the picture, 0 to 1: left, top, right,
    /// bottom.
    pub rect: [f32; 4],
    /// Where straight ahead is in that part, 0 to 1 from its left and top.
    pub centre: [f32; 2],
}

impl EyeArea {
    /// From what a program says about its picture: the bounds it hands
    /// over, which may be mirrored, and the view it drew with.
    pub fn new(eye: usize, texture: [u32; 2], bounds: [f32; 4], fov: &Fov) -> Self {
        let [u0, v0, u1, v1] = bounds;
        let [mut x, mut y] = centre_of(fov);
        // A mirrored picture has straight ahead mirrored as well.
        if u0 > u1 {
            x = 1.0 - x;
        }
        if v0 > v1 {
            y = 1.0 - y;
        }
        Self { eye, texture, rect: [u0.min(u1), v0.min(v1), u0.max(u1), v0.max(v1)], centre: [x, y] }
    }

    /// Whether a rate map for `other` does for this one as well: the same,
    /// except that the picture's edges may have moved within a tile.
    /// Programs that change their resolution while they run move them by a
    /// few pixels all the time.
    pub fn same_tiles(&self, other: &Self, tile: u32) -> bool {
        let edges = |area: &Self| {
            let [width, height] = area.texture.map(|side| side as f32 / tile.max(1) as f32);
            let [u0, v0, u1, v1] = area.rect;
            [u0 * width, v0 * height, u1 * width, v1 * height].map(f32::round)
        };
        (self.eye, self.texture, self.centre) == (other.eye, other.texture, other.centre) && edges(self) == edges(other)
    }

    /// The rate for a point of the texture (0 to 1), or `None` when the
    /// point isn't in this eye's picture.
    fn rate_at(&self, point: [f32; 2], zones: &Zones) -> Option<Rate> {
        let [u0, v0, u1, v1] = self.rect;
        if !(u0..=u1).contains(&point[0]) || !(v0..=v1).contains(&point[1]) || u1 <= u0 || v1 <= v0 {
            return None;
        }
        let x = (point[0] - u0) / (u1 - u0);
        let y = (point[1] - v0) / (v1 - v0);
        // Half the picture is a distance of 1.
        let distance = ((x - self.centre[0]) * 2.0).hypot((y - self.centre[1]) * 2.0);
        Some(zones.rate_at(distance))
    }
}

/// Tiles across and down a target of `size` with tiles of `tile` pixels.
pub fn tiles(size: [u32; 2], tile: u32) -> [u32; 2] {
    let tile = tile.max(1);
    size.map(|side| side.div_ceil(tile))
}

/// The rate of each tile of a render target that has the size of the
/// textures of `eyes`, row by row.
///
/// Where the pictures of several eyes cover a tile (two textures of the
/// same size, one for each eye), the finer rate wins, so each eye keeps its
/// own centre sharp.  A tile outside every picture is shaded fully: nothing
/// is known about it.
pub fn rate_map(size: [u32; 2], tile: u32, eyes: &[EyeArea], zones: &Zones) -> Vec<Rate> {
    let tile = tile.max(1);
    let [across, down] = tiles(size, tile);
    let mut map = Vec::with_capacity(across as usize * down as usize);
    for row in 0..down {
        for column in 0..across {
            // The middle of the tile, as far as it is in the target.
            let x = ((column * tile) as f32 + ((size[0] - column * tile).min(tile)) as f32 / 2.0) / size[0] as f32;
            let y = ((row * tile) as f32 + ((size[1] - row * tile).min(tile)) as f32 / 2.0) / size[1] as f32;
            let rate = eyes.iter().filter(|eye| eye.texture == size).filter_map(|eye| eye.rate_at([x, y], zones)).min();
            map.push(rate.unwrap_or(Rate::Full));
        }
    }
    map
}

/// A render target the program has bound, as far as foveation cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bound {
    /// Width and height of what is drawn into, in pixels.
    pub size: [u32; 2],
    /// Slices that are drawn into at once.
    pub layers: u32,
}

/// Which of the sizes of the eyes' textures a render target has, if any.
///
/// Programs draw a view in several steps, often into textures of their own
/// with the size of the one they hand over, so the size is what counts.
/// Anything else (shadow maps, reflections, the window on the desktop)
/// keeps every pixel.  So do targets with several slices: a map covers one.
pub fn choose(sizes: &[[u32; 2]], bound: Option<Bound>) -> Option<usize> {
    let bound = bound?;
    if bound.layers != 1 {
        return None;
    }
    sizes.iter().position(|size| *size == bound.size)
}

/// The sizes of the textures of `eyes`, each once.
pub fn sizes(eyes: &[EyeArea]) -> Vec<[u32; 2]> {
    let mut sizes: Vec<[u32; 2]> = Vec::new();
    for eye in eyes {
        if !sizes.contains(&eye.texture) {
            sizes.push(eye.texture);
        }
    }
    sizes
}

/// What a program has drawn into since the pictures it hands over have their
/// sizes.
#[derive(Debug, Clone, Copy)]
pub struct Drawn {
    since: Instant,
    /// A target was shaded coarser at its edges.
    foveated: bool,
    /// A target had the size of an eye's texture, but several slices.
    sliced: bool,
}

impl Drawn {
    /// Nothing yet.
    pub fn new(now: Instant) -> Self {
        Self { since: now, foveated: false, sliced: false }
    }

    /// The program bound a target, which is foveated or not; `sizes` are
    /// those of the eyes' textures.
    pub fn note(&mut self, sizes: &[[u32; 2]], bound: Option<Bound>, foveated: bool) {
        self.foveated |= foveated;
        self.sliced |= bound.is_some_and(|bound| bound.layers > 1 && sizes.contains(&bound.size));
    }

    /// Whether some targets are foveated, and others aren't because the
    /// program draws both eyes into them at once.
    pub fn is_partial(&self) -> bool {
        self.foveated && self.sliced
    }

    /// What became of foveation.
    pub fn outcome(&self, now: Instant) -> Foveated {
        if self.foveated {
            Foveated::On
        } else if self.sliced {
            Foveated::Unavailable("it draws both eyes at once into one texture array, which OpenVRX can't foveate yet".into())
        } else if now.duration_since(self.since) >= PATIENCE {
            Foveated::Unavailable("it hasn't drawn into a texture of the size of the pictures it hands over".into())
        } else {
            Foveated::Waiting
        }
    }
}

/// What became of foveation for a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Foveated {
    /// The user has it switched off.
    Off,
    /// It is ready, and the program hasn't drawn into a target of an eye's
    /// size since.
    Waiting,
    /// The edges are drawn coarser.
    On,
    /// It can't be done here, for this reason.
    Unavailable(String),
}

/// Tells the log what became of foveation, once each time it changes.
#[derive(Debug, Default)]
pub struct Report {
    last: Option<Foveated>,
}

impl Report {
    /// Note the newest outcome.
    pub fn note(&mut self, outcome: Foveated) {
        if self.last.as_ref() == Some(&outcome) || outcome == Foveated::Waiting {
            return;
        }
        match &outcome {
            Foveated::Waiting => {}
            Foveated::Off if self.last.is_none() => {}
            Foveated::Off => tracing::info!("fixed foveated rendering is off"),
            Foveated::On => tracing::info!("fixed foveated rendering is on: the edges of the views are shaded coarser"),
            Foveated::Unavailable(why) => tracing::warn!("fixed foveated rendering is switched on, but this program draws every pixel: {why}"),
        }
        self.last = Some(outcome);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZONES: Zones = Zones { full: 0.5, half: 0.9 };

    fn area(eye: usize, texture: [u32; 2], rect: [f32; 4]) -> EyeArea {
        EyeArea { eye, texture, rect, centre: [0.5, 0.5] }
    }

    #[test]
    fn no_strength_is_off_and_more_strength_shades_less() {
        assert_eq!(Zones::for_strength(0.0), None);
        assert_eq!(Zones::for_strength(-1.0), None);
        assert_eq!(Zones::for_strength(f32::NAN), None);
        let (weak, strong) = (Zones::for_strength(0.01).unwrap(), Zones::for_strength(1.0).unwrap());
        assert!(weak.full > strong.full && weak.half > strong.half);
        assert_eq!(Zones::for_strength(7.0), Some(strong), "more than 1 is 1");
        for zones in [weak, strong] {
            assert!(zones.full > 0.3 && zones.full < zones.half, "{zones:?}");
        }
        // The weakest leaves the whole circle inside the picture alone.
        assert_eq!(weak.rate_at(0.79), Rate::Full);
        assert!(weak.half > 1.0);
    }

    #[test]
    fn rates_go_down_outwards() {
        assert_eq!([0.0, 0.5, 0.6, 0.9, 1.0, 2.0].map(|d| ZONES.rate_at(d)), [
            Rate::Full,
            Rate::Full,
            Rate::Half,
            Rate::Half,
            Rate::Quarter,
            Rate::Quarter
        ]);
    }

    #[test]
    fn straight_ahead_follows_the_lens() {
        assert_eq!(centre_of(&Fov::symmetric(45.0)), [0.5, 0.5]);
        // A left eye that sees further to the left than to the right.
        let centre = centre_of(&Fov { left: -1.2, right: 0.8, up: 1.0, down: -1.0 });
        assert!((centre[0] - 0.6).abs() < 1e-6 && (centre[1] - 0.5).abs() < 1e-6, "{centre:?}");
        // More up than down puts it lower in the picture.
        let centre = centre_of(&Fov { left: -1.0, right: 1.0, up: 1.5, down: -0.5 });
        assert!((centre[1] - 0.75).abs() < 1e-6, "{centre:?}");
        assert_eq!(centre_of(&Fov { left: 0.0, right: 0.0, up: f32::NAN, down: 0.0 }), [0.5, 0.5]);
    }

    #[test]
    fn mirrored_bounds_mirror_the_centre() {
        let fov = Fov { left: -1.2, right: 0.8, up: 1.0, down: -1.0 };
        let plain = EyeArea::new(0, [100, 100], [0.0, 0.0, 1.0, 1.0], &fov);
        let mirrored = EyeArea::new(0, [100, 100], [1.0, 1.0, 0.0, 0.0], &fov);
        assert_eq!(mirrored.rect, [0.0, 0.0, 1.0, 1.0]);
        assert!((plain.centre[0] + mirrored.centre[0] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn the_map_is_sharp_in_the_middle_and_coarse_in_the_corners() {
        let map = rate_map([160, 160], 16, &[area(0, [160, 160], [0.0, 0.0, 1.0, 1.0])], &ZONES);
        assert_eq!((map.len(), tiles([160, 160], 16)), (100, [10, 10]));
        assert_eq!(map[5 * 10 + 5], Rate::Full);
        assert_eq!(map[0], Rate::Quarter);
        assert_eq!(map[99], Rate::Quarter);
        // Symmetric around a centre in the middle.
        for row in 0..10 {
            for column in 0..10 {
                assert_eq!(map[row * 10 + column], map[(9 - row) * 10 + (9 - column)]);
            }
        }
    }

    #[test]
    fn tiles_at_the_edge_count_for_what_is_in_the_target() {
        // 17 pixels need two tiles of 16; the second has one column.
        assert_eq!(tiles([17, 33], 16), [2, 3]);
        assert_eq!(rate_map([17, 33], 16, &[], &ZONES).len(), 6);
        assert_eq!(tiles([0, 5], 0), [0, 5]);
    }

    #[test]
    fn both_eyes_side_by_side_each_have_their_centre() {
        let eyes = [area(0, [320, 160], [0.0, 0.0, 0.5, 1.0]), area(1, [320, 160], [0.5, 0.0, 1.0, 1.0])];
        let map = rate_map([320, 160], 16, &eyes, &ZONES);
        let at = |column: usize, row: usize| map[row * 20 + column];
        // The middle of each half is sharp, the middle of the whole isn't.
        assert_eq!((at(4, 4), at(15, 4)), (Rate::Full, Rate::Full));
        assert_eq!(at(9, 0), Rate::Quarter);
    }

    #[test]
    fn two_textures_of_one_size_keep_both_centres_sharp() {
        let mut left = area(0, [160, 160], [0.0, 0.0, 1.0, 1.0]);
        let mut right = left;
        right.eye = 1;
        left.centre = [0.3, 0.5];
        right.centre = [0.7, 0.5];
        let both = rate_map([160, 160], 16, &[left, right], &ZONES);
        let only_left = rate_map([160, 160], 16, &[left], &ZONES);
        let only_right = rate_map([160, 160], 16, &[right], &ZONES);
        for i in 0..both.len() {
            assert_eq!(both[i], only_left[i].min(only_right[i]));
        }
    }

    #[test]
    fn other_textures_and_unknown_parts_keep_every_pixel() {
        let map = rate_map([64, 64], 16, &[area(0, [128, 128], [0.0, 0.0, 1.0, 1.0])], &ZONES);
        assert!(map.iter().all(|rate| *rate == Rate::Full));
        let map = rate_map([64, 64], 16, &[area(0, [64, 64], [0.0, 0.0, 0.25, 0.25])], &ZONES);
        assert_eq!(map[15], Rate::Full, "outside of the picture");
    }

    #[test]
    fn only_targets_of_an_eyes_size_are_foveated() {
        let sizes = [[2016, 2240], [4032, 2240]];
        let bound = |size, layers| Some(Bound { size, layers });
        assert_eq!(choose(&sizes, bound([2016, 2240], 1)), Some(0));
        assert_eq!(choose(&sizes, bound([4032, 2240], 1)), Some(1));
        assert_eq!(choose(&sizes, bound([2048, 2048], 1)), None, "a shadow map");
        assert_eq!(choose(&sizes, bound([1920, 1080], 1)), None, "the window");
        assert_eq!(choose(&sizes, bound([2016, 2240], 2)), None, "both eyes in slices");
        assert_eq!(choose(&sizes, None), None, "only depth");
        assert_eq!(choose(&[], bound([2016, 2240], 1)), None);
    }

    #[test]
    fn an_edge_that_moves_within_a_tile_changes_no_map() {
        let used = area(0, [1600, 1600], [0.0, 0.0, 0.5, 0.5]);
        assert!(used.same_tiles(&used, 16));
        assert!(area(0, [1600, 1600], [0.0, 0.0, 0.504, 0.498]).same_tiles(&used, 16), "a few pixels");
        assert!(!area(0, [1600, 1600], [0.0, 0.0, 0.51, 0.5]).same_tiles(&used, 16), "a whole tile");
        assert!(!area(1, [1600, 1600], used.rect).same_tiles(&used, 16), "the other eye");
        assert!(!area(0, [1600, 1616], used.rect).same_tiles(&used, 16), "another texture");
        assert!(!EyeArea { centre: [0.4, 0.5], ..used }.same_tiles(&used, 16), "another lens");
    }

    #[test]
    fn it_is_on_only_once_something_was_foveated() {
        let sizes = [[2016, 2240]];
        let bound = |size, layers| Some(Bound { size, layers });
        let start = Instant::now();
        let mut drawn = Drawn::new(start);
        assert_eq!(drawn.outcome(start), Foveated::Waiting);
        drawn.note(&sizes, None, false);
        drawn.note(&sizes, bound([2048, 2048], 1), false);
        drawn.note(&sizes, bound([2048, 2048], 6), false);
        assert_eq!(drawn.outcome(start), Foveated::Waiting, "shadow maps say nothing");
        assert!(matches!(drawn.outcome(start + PATIENCE), Foveated::Unavailable(why) if why.contains("size")));
        // Both eyes at once.
        drawn.note(&sizes, bound([2016, 2240], 2), false);
        assert!(matches!(drawn.outcome(start), Foveated::Unavailable(why) if why.contains("both eyes at once")));
        assert!(!drawn.is_partial());
        // And something for one eye.
        drawn.note(&sizes, bound([2016, 2240], 1), true);
        assert_eq!(drawn.outcome(start + PATIENCE), Foveated::On);
        assert!(drawn.is_partial());
    }

    #[test]
    fn sizes_are_listed_once() {
        let eyes = [area(0, [10, 10], [0.0; 4]), area(1, [10, 10], [0.0; 4]), area(1, [20, 10], [0.0; 4])];
        assert_eq!(sizes(&eyes), vec![[10, 10], [20, 10]]);
    }

    #[test]
    fn the_log_hears_of_changes_only() {
        let mut report = Report::default();
        report.note(Foveated::Off);
        report.note(Foveated::Waiting);
        assert_eq!(report.last, Some(Foveated::Off), "nothing to say yet");
        report.note(Foveated::On);
        report.note(Foveated::On);
        assert_eq!(report.last, Some(Foveated::On));
    }
}
