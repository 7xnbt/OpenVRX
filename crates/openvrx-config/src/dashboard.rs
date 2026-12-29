//! What the dashboard in the headset consists of: the buttons beside its main
//! panel, what its bar shows, how the library is laid out, and which page it
//! opens on.  Where it stands and its colours are in
//! [`DashboardConfig`](crate::DashboardConfig).
//!
//! In the settings file:
//!
//! ```toml
//! [dashboard.layout]
//! rail = ["library", "room", "status", "settings"]   # from top to bottom
//! rail_side = "right"
//! camera = false
//! tiles = "large"
//! covers = "upright"
//! ```

use openvrx_brand::own_icon::IconPlace;
use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize};

/// A button of the rail beside the main panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailButton {
    /// The applications.
    Library,
    /// The play area.
    Room,
    /// Headset, controllers and trackers.
    Devices,
    /// What is there while no application runs.
    Surroundings,
    /// How well it runs.
    Status,
    /// All settings.
    Settings,
}

impl RailButton {
    /// All of them, in the stock order.
    pub const ALL: [RailButton; 6] =
        [RailButton::Library, RailButton::Room, RailButton::Devices, RailButton::Surroundings, RailButton::Status, RailButton::Settings];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            RailButton::Library => "Library",
            RailButton::Room => "Room",
            RailButton::Devices => "Devices",
            RailButton::Surroundings => "Surroundings",
            RailButton::Status => "Status",
            RailButton::Settings => "Settings",
        }
    }

    /// Where its icon can be changed.
    pub fn icon_place(self) -> IconPlace {
        match self {
            RailButton::Library => IconPlace::DashLibrary,
            RailButton::Room => IconPlace::DashRoom,
            RailButton::Devices => IconPlace::DashDevices,
            RailButton::Surroundings => IconPlace::DashSurroundings,
            RailButton::Status => IconPlace::DashStatus,
            RailButton::Settings => IconPlace::DashSettings,
        }
    }

    /// Whether it can be taken away.  The library and the settings can't:
    /// without them nobody could start anything or bring the others back.
    pub fn can_hide(self) -> bool {
        !matches!(self, RailButton::Library | RailButton::Settings)
    }
}

/// A side of the main panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailSide {
    /// Where SteamVR has it.
    #[default]
    Left,
    /// On the other side.
    Right,
}

/// How large the library's tiles are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TileSize {
    /// More of them at once.
    Small,
    /// In between.
    #[default]
    Normal,
    /// Easier to see and to hit.
    Large,
}

/// Which pictures the library's tiles have.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Covers {
    /// Steam's wide ones.
    #[default]
    Wide,
    /// Upright like the case of a game.
    Upright,
}

impl TileSize {
    /// Tiles in a row.  Upright ones are narrow, so more of them fit before
    /// they are higher than the panel.
    pub fn columns(self, covers: Covers) -> usize {
        match (self, covers) {
            (TileSize::Small, Covers::Wide) => 5,
            (TileSize::Normal, Covers::Wide) => 4,
            (TileSize::Large, Covers::Wide) => 3,
            (TileSize::Small, Covers::Upright) => 7,
            (TileSize::Normal, Covers::Upright) => 6,
            (TileSize::Large, Covers::Upright) => 5,
        }
    }
}

/// Which page the dashboard opens on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpensOn {
    /// The one that was shown last.
    #[default]
    Last,
    /// The library.
    Library,
    /// The PC's desktop.
    Desktop,
}

/// What the dashboard consists of.  The way home, the power button and the
/// quick settings are always there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DashboardLayout {
    /// The buttons of the rail that are shown, from top to bottom.  Always
    /// sensible after reading a file: see [`sanitize_rail`].
    #[serde(deserialize_with = "read_rail")]
    pub rail: Vec<RailButton>,
    /// Where the rail is.
    pub rail_side: RailSide,
    /// The bar has tabs for the monitors.
    pub monitors: bool,
    /// The bar shows the picture of the running game.
    pub game: bool,
    /// The bar has tabs for the pages of other programs.
    pub programs: bool,
    /// The bar has a button that recenters.
    pub recenter: bool,
    /// The bar has a button for the headset's camera, where there is one.
    pub camera: bool,
    /// The bar shows the state of the sound.
    pub sound: bool,
    /// Size of the library's tiles.
    pub tiles: TileSize,
    /// Pictures of the library's tiles.
    pub covers: Covers,
    /// The library begins with what was started last, large.
    pub shelf: bool,
    /// The page it opens on.
    pub opens_on: OpensOn,
}

impl Default for DashboardLayout {
    fn default() -> Self {
        Self {
            rail: RailButton::ALL.to_vec(),
            rail_side: RailSide::Left,
            monitors: true,
            game: true,
            programs: true,
            recenter: true,
            camera: true,
            sound: true,
            tiles: TileSize::Normal,
            covers: Covers::Wide,
            shelf: true,
            opens_on: OpensOn::Last,
        }
    }
}

impl DashboardLayout {
    /// Whether the rail has this button.
    pub fn has(&self, button: RailButton) -> bool {
        self.rail.contains(&button)
    }

    /// All buttons for a list to change them in: those that are shown, in
    /// their order, then the hidden ones.
    pub fn listed(&self) -> Vec<RailButton> {
        self.rail.iter().copied().chain(RailButton::ALL.into_iter().filter(|b| !self.has(*b))).collect()
    }

    /// Show or hide a button.  One that comes back gets its stock neighbour:
    /// it stands below the nearest button that is above it in the stock
    /// order.
    pub fn show(&mut self, button: RailButton, shown: bool) {
        if shown == self.has(button) {
            return;
        }
        if shown {
            let above = RailButton::ALL.iter().take_while(|b| **b != button).filter_map(|b| self.rail.iter().position(|r| r == b)).last();
            self.rail.insert(above.map_or(0, |place| place + 1), button);
        } else {
            self.rail.retain(|b| *b != button);
        }
        sanitize_rail(&mut self.rail);
    }

    /// Whether a button can go up or down.
    pub fn can_shift(&self, button: RailButton, down: bool) -> bool {
        let place = self.rail.iter().position(|b| *b == button);
        place.is_some_and(|place| if down { place + 1 < self.rail.len() } else { place > 0 })
    }

    /// Move a button that is shown one place up or down.
    pub fn shift(&mut self, button: RailButton, down: bool) {
        if !self.can_shift(button, down) {
            return;
        }
        if let Some(place) = self.rail.iter().position(|b| *b == button) {
            self.rail.swap(place, if down { place + 1 } else { place - 1 });
        }
    }
}

/// Make a list of buttons sensible: each at most once, and those that can't
/// be hidden there, the library at the top and the settings at the bottom if
/// they were missing.
pub fn sanitize_rail(rail: &mut Vec<RailButton>) {
    let mut seen = Vec::new();
    rail.retain(|button| {
        let new = !seen.contains(button);
        seen.push(*button);
        new
    });
    if !rail.contains(&RailButton::Library) {
        rail.insert(0, RailButton::Library);
    }
    if !rail.contains(&RailButton::Settings) {
        rail.push(RailButton::Settings);
    }
}

/// Read the rail's buttons.  Names nobody knows, perhaps those of a newer
/// OpenVRX, are left out and don't cost the user the rest of the settings.
fn read_rail<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RailButton>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Known(RailButton),
        Unknown(IgnoredAny),
    }
    let entries = Vec::<Entry>::deserialize(deserializer)?;
    let count = entries.len();
    let mut rail: Vec<RailButton> = entries.into_iter().filter_map(|e| if let Entry::Known(button) = e { Some(button) } else { None }).collect();
    if rail.len() < count {
        tracing::warn!(left_out = count - rail.len(), "the dashboard's rail has buttons this version doesn't know");
    }
    sanitize_rail(&mut rail);
    Ok(rail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use RailButton::{Devices, Library, Room, Settings, Status, Surroundings};

    fn read(text: &str) -> DashboardLayout {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn nonsense_orders_become_sensible() {
        assert_eq!(read(""), DashboardLayout::default());
        assert_eq!(read("rail = []").rail, [Library, Settings]);
        assert_eq!(read("rail = [\"room\", \"room\", \"settings\", \"status\", \"room\"]").rail, [Library, Room, Settings, Status]);
        assert_eq!(read("rail = [\"status\", \"teleporter\", 7, \"library\"]").rail, [Status, Library, Settings], "unknown ones are left out");
        let own = DashboardLayout { rail: vec![Settings, Library], rail_side: RailSide::Right, covers: Covers::Upright, ..Default::default() };
        assert_eq!(read(&toml::to_string(&own).unwrap()), own);
        // As the runtime sends it.
        assert_eq!(serde_json::from_str::<DashboardLayout>(&serde_json::to_string(&own).unwrap()).unwrap(), own);
    }

    #[test]
    fn buttons_come_go_and_move() {
        let mut layout = DashboardLayout::default();
        for button in [Library, Settings] {
            layout.show(button, false);
            assert!(layout.has(button) && !button.can_hide(), "{button:?} stays");
        }
        layout.show(Room, false);
        layout.show(Surroundings, false);
        assert_eq!(layout.rail, [Library, Devices, Status, Settings]);
        assert_eq!(layout.listed(), [Library, Devices, Status, Settings, Room, Surroundings]);
        layout.shift(Status, false);
        layout.shift(Library, false);
        layout.shift(Settings, true);
        layout.shift(Room, true);
        assert_eq!(layout.rail, [Library, Status, Devices, Settings], "ends stay, and hidden ones don't move");
        // Below the devices, which are above it in the stock order.
        layout.show(Surroundings, true);
        assert_eq!(layout.rail, [Library, Status, Devices, Surroundings, Settings]);
        layout.show(Room, true);
        assert_eq!(layout.rail, [Library, Room, Status, Devices, Surroundings, Settings]);
    }
}
