//! Looks of the boundary to choose from, each of which sets everything about
//! how it is drawn at once.

use super::{BoundaryConfig, BoundaryStyle, FloorLine, OutsideWarning};
use crate::headset::HexColor;

/// A ready-made look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundaryPreset {
    /// What OpenVRX draws unless something else is chosen.
    Standard,
    /// An even grid with hard edges, as OpenVRX drew it before, and much like
    /// SteamVR's.
    Classic,
    /// Dots that are easy to overlook until they matter.
    Subtle,
    /// Hexagons.
    Honeycomb,
    /// As easy to see as possible, also over a bright game.
    HighVisibility,
}

impl BoundaryPreset {
    /// Every look, in the order the settings show them.
    pub const ALL: [BoundaryPreset; 5] =
        [BoundaryPreset::Standard, BoundaryPreset::Classic, BoundaryPreset::Subtle, BoundaryPreset::Honeycomb, BoundaryPreset::HighVisibility];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            BoundaryPreset::Standard => "Standard",
            BoundaryPreset::Classic => "Classic",
            BoundaryPreset::Subtle => "Subtle",
            BoundaryPreset::Honeycomb => "Honeycomb",
            BoundaryPreset::HighVisibility => "High visibility",
        }
    }

    /// This look with everything that isn't one from `config`: whether the
    /// boundary is shown, for whom, from which distances, the markers, and
    /// the sound.
    pub fn applied_to(self, config: &BoundaryConfig) -> BoundaryConfig {
        let look = self.look();
        BoundaryConfig {
            enabled: config.enabled,
            fade_distance: config.fade_distance,
            full_distance: config.full_distance,
            headset: config.headset,
            controllers: config.controllers,
            controller_fade_distance: config.controller_fade_distance,
            reach: config.reach,
            in_dashboard: config.in_dashboard,
            floor_outline: config.floor_outline,
            center_marker: config.center_marker,
            forward_marker: config.forward_marker,
            play_area: config.play_area,
            marker_color: config.marker_color,
            outside: OutsideWarning { sound: config.outside.sound, ..look.outside },
            ..look
        }
    }

    /// The look a configuration has, if it is one of these.
    pub fn of(config: &BoundaryConfig) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.applied_to(config) == *config)
    }

    fn look(self) -> BoundaryConfig {
        let stock = BoundaryConfig::default();
        match self {
            BoundaryPreset::Standard => stock,
            BoundaryPreset::Classic => {
                BoundaryConfig { fill: 0.10, top_fade: 0.0, top_line: false, softness: 0.65, floor_glow: 0.0, warning_distance: 0.0, ..stock }
            }
            BoundaryPreset::Subtle => BoundaryConfig {
                style: BoundaryStyle::Dots,
                opacity: 0.65,
                fill: 0.04,
                top_fade: 0.2,
                top_line: false,
                softness: 1.0,
                grid_size: 0.25,
                line_width: 0.008,
                floor_line_width: 0.0125,
                floor_glow: 0.15,
                ..stock
            },
            BoundaryPreset::Honeycomb => BoundaryConfig { style: BoundaryStyle::Hexagons, top_line: false, top_fade: 0.2, ..stock },
            BoundaryPreset::HighVisibility => BoundaryConfig {
                style: BoundaryStyle::Diagonal,
                color: HexColor([0xEE, 0xC8, 0x34]),
                opacity: 1.0,
                fill: 0.12,
                top_fade: 0.0,
                softness: 0.4,
                line_width: 0.02,
                floor_line: FloorLine::Solid,
                floor_line_width: 0.05,
                floor_glow: 0.6,
                outside_fill: 0.4,
                warning_distance: 0.3,
                outside: OutsideWarning { recolor: true, ..stock.outside },
                ..stock
            },
        }
    }
}
