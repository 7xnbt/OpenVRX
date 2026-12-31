//! What the VR View remembers from one start to the next.

use std::ops::RangeInclusive;

use openvrx_ipc::shared::{
    MirrorRequest, MIRROR_BOTH, MIRROR_COMBINED, MIRROR_LEFT, MIRROR_RIGHT, MIRROR_STEADY, MIRROR_SYMMETRIC, MIRROR_UPRIGHT, MIRROR_WHOLE,
    MIRROR_WITHOUT_BOUNDARY, MIRROR_WITHOUT_DASHBOARD,
};
use serde::{Deserialize, Serialize};

/// Whose picture the VR View shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EyeMode {
    /// What the left eye sees.
    Left,
    /// What the right eye sees.
    Right,
    /// Both of them: as one picture, or next to each other.
    #[default]
    Both,
    /// The room and its devices, from a camera of its own.
    Spectator,
}

/// How many pictures a second it asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewRate {
    /// 30.
    Thirty,
    /// 60.
    Sixty,
    /// As many as the monitor shows.
    #[default]
    Monitor,
    /// As many as the headset shows.
    Headset,
}

/// How much the picture is steadied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteadyProfile {
    /// Takes out the trembling and cuts off little.
    #[default]
    Mild,
    /// Holds still a little longer.
    Narrow,
    /// Holds still for a large part of what the eye sees.
    Wide,
    /// As the user has set it up.
    Custom,
}

/// The numbers behind a [`SteadyProfile`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SteadyNumbers {
    /// How much of the picture is cut off around it, of 1.
    pub margin: f32,
    /// Angle in degrees by which the head can turn before the picture follows
    /// quickly.
    pub dead_zone: f32,
    /// How fast the picture follows within that angle, per second.
    pub speed_inside: f32,
    /// And beyond it.
    pub speed_outside: f32,
    /// The picture is shown this much later, in milliseconds.
    pub latency_ms: u32,
}

/// Limits of [`SteadyNumbers`].
pub const MARGIN: RangeInclusive<f32> = 0.0..=0.4;
/// See [`MARGIN`].
pub const DEAD_ZONE: RangeInclusive<f32> = 0.0..=15.0;
/// See [`MARGIN`].
pub const SPEED: RangeInclusive<f32> = 0.0..=30.0;
/// See [`MARGIN`].
pub const LATENCY_MS: RangeInclusive<u32> = 0..=100;
/// How many times as large the picture can be shown.
pub const CLOSER: RangeInclusive<f32> = 1.0..=3.0;

impl SteadyProfile {
    /// Its numbers; `None` when the user has chosen them.
    pub fn numbers(self) -> Option<SteadyNumbers> {
        let numbers = |margin, dead_zone, speed_inside, speed_outside| {
            Some(SteadyNumbers { margin, dead_zone, speed_inside, speed_outside, latency_ms: 0 })
        };
        match self {
            SteadyProfile::Mild => numbers(0.08, 0.8, 2.0, 10.0),
            SteadyProfile::Narrow => numbers(0.14, 1.5, 1.2, 7.0),
            SteadyProfile::Wide => numbers(0.22, 3.0, 0.7, 5.0),
            SteadyProfile::Custom => None,
        }
    }
}

impl Default for SteadyNumbers {
    fn default() -> Self {
        Self { margin: 0.08, dead_zone: 0.8, speed_inside: 2.0, speed_outside: 10.0, latency_ms: 0 }
    }
}

/// How the picture is steadied.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SteadyPrefs {
    /// Whether it is.
    pub on: bool,
    /// How much.
    pub profile: SteadyProfile,
    /// The horizon stays level.
    pub keep_upright: bool,
    /// The user's own numbers.
    pub custom: SteadyNumbers,
}

impl Default for SteadyPrefs {
    fn default() -> Self {
        Self { on: true, profile: SteadyProfile::Mild, keep_upright: false, custom: SteadyNumbers::default() }
    }
}

impl SteadyPrefs {
    /// The numbers in use.
    pub fn numbers(&self) -> SteadyNumbers {
        self.profile.numbers().unwrap_or(self.custom)
    }
}

/// The VR View as it was last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VrViewPrefs {
    /// What was chosen in it.
    pub eyes: EyeMode,
    /// Its window was open when OpenVRX closed, so it opens again with it.
    pub open: bool,
    /// Everything the eye sees, with empty edges beside it, instead of the part
    /// that fills the window.
    pub whole: bool,
    /// How many times as large everything is.
    pub closer: f32,
    /// Straight ahead is in the middle.
    pub symmetric: bool,
    /// With both eyes: one picture that sees as far to each side as they do
    /// together.
    pub combine: bool,
    /// With both eyes next to each other: the right one's picture is on the left.
    pub swapped: bool,
    /// The boundary isn't shown here.
    pub hide_boundary: bool,
    /// The dashboard isn't shown here.
    pub hide_dashboard: bool,
    /// Pictures per second.
    pub rate: ViewRate,
    /// The bar is only there while the mouse is at the upper edge.
    pub hide_bar: bool,
    /// The window stays above all others.
    pub on_top: bool,
    /// It filled the screen when it was closed.
    pub fullscreen: bool,
    /// Then it does so again when it is opened.
    pub fullscreen_again: bool,
    /// How the picture is steadied.
    pub steady: SteadyPrefs,
}

impl Default for VrViewPrefs {
    fn default() -> Self {
        Self {
            eyes: EyeMode::default(),
            open: false,
            whole: false,
            closer: 1.0,
            symmetric: false,
            combine: true,
            swapped: false,
            hide_boundary: false,
            hide_dashboard: false,
            rate: ViewRate::default(),
            hide_bar: false,
            on_top: false,
            fullscreen: false,
            fullscreen_again: false,
            steady: SteadyPrefs::default(),
        }
    }
}

/// A number brought into its limits; one that is none has its default.
fn within(value: f32, range: &RangeInclusive<f32>, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(*range.start(), *range.end())
    } else {
        default
    }
}

impl VrViewPrefs {
    /// Clamp values a hand-edited file may have pushed out of range.
    pub fn sanitize(&mut self) {
        self.closer = within(self.closer, &CLOSER, 1.0);
        let (custom, usual) = (&mut self.steady.custom, SteadyNumbers::default());
        custom.margin = within(custom.margin, &MARGIN, usual.margin);
        custom.dead_zone = within(custom.dead_zone, &DEAD_ZONE, usual.dead_zone);
        custom.speed_inside = within(custom.speed_inside, &SPEED, usual.speed_inside);
        custom.speed_outside = within(custom.speed_outside, &SPEED, usual.speed_outside);
        custom.latency_ms = custom.latency_ms.min(*LATENCY_MS.end());
    }

    /// Both eyes are shown next to each other, with the right one on the left.
    pub fn swaps(&self) -> bool {
        self.eyes == EyeMode::Both && !self.combine && self.swapped
    }

    /// What the compositor is asked for, for a view of `size` pixels on a monitor
    /// with this rate.
    pub fn request(&self, size: [u32; 2], monitor_hz: Option<f32>) -> MirrorRequest {
        let steady = self.steady.on;
        let flags = [
            (self.whole, MIRROR_WHOLE),
            (self.symmetric, MIRROR_SYMMETRIC),
            (self.eyes == EyeMode::Both && self.combine, MIRROR_COMBINED),
            (steady, MIRROR_STEADY),
            (steady && self.steady.keep_upright, MIRROR_UPRIGHT),
            (self.hide_boundary, MIRROR_WITHOUT_BOUNDARY),
            (self.hide_dashboard, MIRROR_WITHOUT_DASHBOARD),
        ];
        let numbers = self.steady.numbers();
        MirrorRequest {
            view: match self.eyes {
                EyeMode::Left => MIRROR_LEFT,
                EyeMode::Right => MIRROR_RIGHT,
                _ => MIRROR_BOTH,
            },
            width: size[0],
            height: size[1],
            fps: match self.rate {
                ViewRate::Thirty => 30,
                ViewRate::Sixty => 60,
                ViewRate::Monitor => monitor_hz.map_or(60, |hz| hz.round().clamp(24.0, 240.0) as u32),
                // More than any headset has.
                ViewRate::Headset => 240,
            },
            flags: flags.into_iter().filter(|(on, _)| *on).fold(0, |flags, (_, flag)| flags | flag),
            zoom: self.closer,
            margin: numbers.margin,
            dead_zone: numbers.dead_zone,
            speed_inside: numbers.speed_inside,
            speed_outside: numbers.speed_outside,
            latency_ms: numbers.latency_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_reaches_the_compositor() {
        let usual = VrViewPrefs::default();
        let ask = |change: &dyn Fn(&mut VrViewPrefs)| {
            let mut prefs = usual.clone();
            change(&mut prefs);
            prefs.request([800, 600], Some(143.9))
        };
        let plain = ask(&|_| {});
        assert_eq!((plain.view, plain.width, plain.height, plain.fps, plain.flags, plain.zoom), (MIRROR_BOTH, 800, 600, 144, MIRROR_STEADY | MIRROR_COMBINED, 1.0));
        let flag = |change: &dyn Fn(&mut VrViewPrefs)| ask(change).flags ^ plain.flags;
        assert_eq!(flag(&|p| p.whole = true), MIRROR_WHOLE);
        assert_eq!(flag(&|p| p.symmetric = true), MIRROR_SYMMETRIC);
        assert_eq!([flag(&|p| p.combine = false), flag(&|p| p.eyes = EyeMode::Left)], [MIRROR_COMBINED; 2], "only both eyes can be one picture");
        assert!(!VrViewPrefs { swapped: true, ..usual.clone() }.swaps() && VrViewPrefs { swapped: true, combine: false, ..usual.clone() }.swaps());
        assert_eq!(flag(&|p| p.hide_boundary = true), MIRROR_WITHOUT_BOUNDARY);
        assert_eq!(flag(&|p| p.hide_dashboard = true), MIRROR_WITHOUT_DASHBOARD);
        assert_eq!(flag(&|p| p.steady.keep_upright = true), MIRROR_UPRIGHT);
        assert_eq!(flag(&|p| (p.steady.on, p.steady.keep_upright) = (false, true)), MIRROR_STEADY);
        assert_eq!((ask(&|p| p.closer = 2.0).zoom, ask(&|p| p.eyes = EyeMode::Right).view), (2.0, MIRROR_RIGHT));
        assert_eq!([ViewRate::Thirty, ViewRate::Sixty, ViewRate::Headset].map(|rate| ask(&|p| p.rate = rate).fps), [30, 60, 240]);
        assert_eq!(usual.request([8, 8], None).fps, 60, "nobody knows the monitor's");
        let numbers = SteadyNumbers { margin: 0.3, dead_zone: 4.0, speed_inside: 0.5, speed_outside: 6.0, latency_ms: 40 };
        let own = ask(&|p| (p.steady.profile, p.steady.custom) = (SteadyProfile::Custom, numbers));
        assert_eq!((own.margin, own.dead_zone, own.speed_inside, own.speed_outside, own.latency_ms), (0.3, 4.0, 0.5, 6.0, 40));
        let margins = [SteadyProfile::Mild, SteadyProfile::Narrow, SteadyProfile::Wide].map(|profile| ask(&|p| p.steady.profile = profile).margin);
        assert!(margins[0] < margins[1] && margins[1] < margins[2]);
    }

    #[test]
    fn files_from_before_these_choices_still_load() {
        let old: VrViewPrefs = toml::from_str("eyes = \"left\"\nopen = true\n").unwrap();
        assert_eq!(old, VrViewPrefs { eyes: EyeMode::Left, open: true, ..VrViewPrefs::default() });
        let mut changed = VrViewPrefs { closer: 1.5, combine: false, hide_bar: true, rate: ViewRate::Headset, fullscreen: true, ..old };
        changed.steady = SteadyPrefs { profile: SteadyProfile::Wide, custom: SteadyNumbers { latency_ms: 30, ..Default::default() }, ..changed.steady };
        assert_eq!(toml::from_str::<VrViewPrefs>(&toml::to_string(&changed).unwrap()).unwrap(), changed);
    }

    #[test]
    fn numbers_out_of_range_are_brought_back() {
        let mut prefs: VrViewPrefs = toml::from_str("closer = 90.0\n[steady.custom]\nmargin = -1.0\ndead_zone = nan\nlatency_ms = 9000\n").unwrap();
        prefs.sanitize();
        let custom = prefs.steady.custom;
        assert_eq!((prefs.closer, custom.margin, custom.dead_zone, custom.latency_ms), (3.0, 0.0, 0.8, 100));
    }
}
