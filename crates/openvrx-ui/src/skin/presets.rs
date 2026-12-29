//! Ready-made styles for the status window, and how a stock one follows the
//! rest of the interface.

use openvrx_brand::color::{Mode, Swatches};
use openvrx_brand::look::{Corners, Look};

use super::{Background, Border, FillKind, GearSpin, Gradient, IconSkin, IconTint, LogoSkin, Rgba8, Skin};

/// What the ready-made styles are made from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Basis {
    pub swatches: Swatches,
    pub dark: bool,
    pub corners: Corners,
}

impl Basis {
    pub fn of(look: &Look) -> Basis {
        Basis { swatches: look.swatches, dark: look.mode == Mode::Dark, corners: look.corners }
    }
}

impl Skin {
    /// The stock skin of an appearance: "Coastal" for light, "Night tide"
    /// for dark.
    pub fn stock(basis: &Basis) -> Skin {
        let name = if basis.dark { "Night tide" } else { "Coastal" };
        Skin::presets(basis).into_iter().find(|(n, _)| *n == name).map(|(_, skin)| skin).unwrap_or_default()
    }

    /// Move along what is still stock when the interface changes from `old`
    /// to `new`.  What the user changed stays; on a background of their own
    /// so do the colors that go with it.
    pub fn follow(&mut self, old: &Basis, new: &Basis) {
        let (was, now) = (Skin::stock(old), Skin::stock(new));
        // Before the colors were adapted, the light skin always had the
        // stock palette's.
        let plain = if old.dark { was.clone() } else { Skin::default() };
        fn follow<T: PartialEq>(value: &mut T, stock: [T; 2], now: T) {
            if stock.contains(value) {
                *value = now;
            }
        }
        follow(&mut self.corner_radius, [was.corner_radius; 2], now.corner_radius);
        // The user picked a text color for this background.
        if self.text.is_some() || ![&was.background, &plain.background].contains(&&self.background) {
            return;
        }
        self.background = now.background;
        follow(&mut self.border.color, [was.border.color, plain.border.color], now.border.color);
        follow(&mut self.logo.visor, [was.logo.visor, plain.logo.visor], now.logo.visor);
        follow(&mut self.logo.gear, [was.logo.gear, plain.logo.gear], now.logo.gear);
        follow(&mut self.logo.lens, [was.logo.lens, plain.logo.lens], now.logo.lens);
        follow(&mut self.icons.color, [was.icons.color, plain.icons.color], now.icons.color);
        follow(&mut self.icons.gradient, [was.icons.gradient, plain.icons.gradient], now.icons.gradient);
    }

    /// `style`, with what suits this window's place rather than its look
    /// left as it is: how large the icons and the logo are, which devices have
    /// an icon of their own, whether there is a title and whether it stays on top.
    pub fn restyled(&self, mut style: Skin) -> Skin {
        let IconSkin { size, spacing, blink, .. } = self.icons;
        let (kinds, devices) = (self.icons.kinds.clone(), self.icons.devices.clone());
        style.icons = IconSkin { size, spacing, blink, kinds, devices, ..style.icons };
        style.logo.size = self.logo.size;
        Skin { show_title: self.show_title, always_on_top: self.always_on_top, ..style }
    }

    /// Built-in styles, derived from the current palette.
    pub fn presets(basis: &Basis) -> Vec<(&'static str, Skin)> {
        let (s, c) = (&basis.swatches, Rgba8::rgb);
        let deep = s.slate.shade(0.72);
        let logo = LogoSkin::colored(s, false);
        let round = |soft: f32| basis.corners.radius(soft);
        let icons = IconSkin {
            color: c(s.slate),
            gradient: Gradient { stops: vec![c(s.slate), c(s.sky)], ..IconSkin::default().gradient },
            ..IconSkin::default()
        };
        let base = Skin { logo: logo.clone(), corner_radius: round(Skin::CORNER_RADIUS), icons: icons.clone(), ..Skin::default() };
        vec![
            (
                "Coastal",
                Skin {
                    background: Background {
                        // Only the first color shows; the second is there
                        // for those who switch to a gradient.
                        kind: FillKind::Solid,
                        gradient: Gradient { stops: vec![c(s.ice), c(s.sage)], angle: 120.0, ..Gradient::default() },
                        ..Background::default()
                    },
                    border: Border { color: c(s.slate).alpha(0.35), ..Border::default() },
                    ..base.clone()
                },
            ),
            (
                "Night tide",
                Skin {
                    background: Background {
                        kind: FillKind::Solid,
                        gradient: Gradient { stops: vec![c(deep), c(s.slate.shade(0.45)), c(deep)], angle: 160.0, ..Gradient::default() },
                        ..Background::default()
                    },
                    border: Border { color: c(s.sky).alpha(0.45), ..Border::default() },
                    logo: LogoSkin::colored(s, true),
                    icons: IconSkin { color: c(s.sky), ..icons.clone() },
                    ..base.clone()
                },
            ),
            (
                "Sandbar",
                Skin {
                    background: Background {
                        kind: FillKind::Radial,
                        gradient: Gradient { stops: vec![c(s.ice), c(s.sand)], ..Gradient::default() },
                        center: [0.2, 0.1],
                        ..Background::default()
                    },
                    corner_radius: round(18.0),
                    border: Border { color: c(s.taupe).alpha(0.6), width: 1.5, ..Border::default() },
                    ..base.clone()
                },
            ),
            (
                "Lagoon",
                Skin {
                    background: Background {
                        kind: FillKind::Linear,
                        gradient: Gradient { stops: vec![c(s.sky), c(s.sage), c(s.ice), c(s.sky)], angle: 20.0, animate: true, speed: 1.0 },
                        ..Background::default()
                    },
                    logo: LogoSkin {
                        visor: Gradient { stops: vec![c(deep), c(s.slate), c(deep)], angle: 0.0, animate: true, speed: 1.4 },
                        spin: GearSpin::Always,
                        ..logo
                    },
                    icons: IconSkin {
                        tint: IconTint::Gradient,
                        gradient: Gradient { stops: vec![c(deep), c(s.slate), c(s.sage.shade(0.45))], angle: 35.0, animate: true, speed: 1.4 },
                        ..icons
                    },
                    ..base.clone()
                },
            ),
            (
                "Glass",
                Skin {
                    background: Background {
                        kind: FillKind::Solid,
                        gradient: Gradient { stops: vec![c(s.ice).alpha(0.72)], ..Gradient::default() },
                        ..Background::default()
                    },
                    border: Border { color: Rgba8([255, 255, 255, 200]), width: 1.5, ..Border::default() },
                    corner_radius: round(15.0),
                    ..base.clone()
                },
            ),
            (
                "Square",
                Skin {
                    background: Background {
                        kind: FillKind::Solid,
                        gradient: Gradient { stops: vec![c(s.ice)], ..Gradient::default() },
                        ..Background::default()
                    },
                    corner_radius: 0.0,
                    border: Border { enabled: false, ..base.border.clone() },
                    shadow: false,
                    ..base
                },
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use openvrx_brand::color::Rgb;

    use super::*;

    const LIGHT: Basis = Basis { swatches: Swatches::COASTAL, dark: false, corners: Corners::Soft };
    const DARK: Basis = Basis { dark: true, ..LIGHT };

    fn followed(skin: &Skin, old: &Basis, new: &Basis) -> Skin {
        let mut skin = skin.clone();
        skin.follow(old, new);
        skin
    }

    #[test]
    fn presets_are_valid_and_round_trip() {
        for corners in Corners::ALL {
            for (name, skin) in Skin::presets(&Basis { corners, ..LIGHT }) {
                let mut clean = skin.clone();
                clean.sanitize();
                assert_eq!(clean, skin, "preset {name} is out of range");
                let text = toml::to_string_pretty(&skin).unwrap();
                assert_eq!(toml::from_str::<Skin>(&text).unwrap(), skin);
            }
        }
        assert_eq!(Skin::stock(&LIGHT), Skin::default(), "a new installation has the stock skin");
    }

    #[test]
    fn the_stock_skin_follows_the_interface() {
        let teal = Basis { swatches: Swatches { slate: Rgb(20, 120, 120), ..Swatches::COASTAL }, ..LIGHT };
        let round = Basis { corners: Corners::Round, ..DARK };
        let mut skin = Skin { always_on_top: true, show_title: false, ..Skin::default() };
        let mut from = LIGHT;
        for to in [DARK, LIGHT, teal, Basis { dark: true, ..teal }, round, LIGHT] {
            skin.follow(&from, &to);
            // What isn't a matter of looks stays as it was.
            assert_eq!(skin, Skin { always_on_top: true, show_title: false, ..Skin::stock(&to) }, "{to:?}");
            from = to;
        }
        // Files from when the skin didn't follow the palette have the stock
        // colors next to other swatches.
        assert_eq!(followed(&Skin::default(), &teal, &DARK), Skin::stock(&DARK));
    }

    #[test]
    fn what_the_user_changed_stays() {
        let stock = Skin::stock(&LIGHT);
        // One changed part doesn't hold back the others.
        let radius = Skin { corner_radius: 3.0, ..stock.clone() };
        assert_eq!(followed(&radius, &LIGHT, &DARK), Skin { corner_radius: 3.0, ..Skin::stock(&DARK) });
        let border = Border { color: Rgba8([1, 2, 3, 255]), width: 4.0, ..Border::default() };
        let bordered = Skin { border: border.clone(), ..stock.clone() };
        assert_eq!(followed(&bordered, &LIGHT, &DARK), Skin { border, ..Skin::stock(&DARK) });
        // A background of one's own keeps the colors that go with it.
        let sandbar = Skin::presets(&LIGHT).swap_remove(2).1;
        assert_eq!(followed(&sandbar, &LIGHT, &DARK), sandbar);
        // So does a text color: it was picked for this background.
        let text = Skin { text: Some(Rgba8([0, 0, 0, 255])), ..stock };
        assert_eq!(followed(&text, &LIGHT, &DARK), text);
        // Where dark was chosen for a light interface, switching to dark
        // changes nothing.
        let night = Skin::stock(&DARK);
        assert_eq!(followed(&night, &LIGHT, &DARK), night);
    }
}
