//! Which components of a device a path in a binding means.

use openvrx_core::components::{ComponentInfo, ComponentKind};

/// What a component says at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Reading {
    /// The number; 0 and 1 for no and yes.
    pub value: f32,
    /// The driver has supplied a value.
    pub active: bool,
    /// When it changed last, in nanoseconds of the clock that everything
    /// else uses too; 0 when unknown.
    pub changed_ns: u64,
}

/// A component that says nothing.
pub const EMPTY_READING: Reading = Reading { value: 0.0, active: false, changed_ns: 0 };

/// The components of one part of a controller, as places in the device's
/// list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Part {
    /// How far it is pulled.
    pub value: Option<usize>,
    /// How firmly it is pressed.
    pub force: Option<usize>,
    /// Whether it is pressed.
    pub click: Option<usize>,
    /// Whether it is touched.
    pub touch: Option<usize>,
    /// Where the stick or the finger is.
    pub position: Option<(usize, usize)>,
}

/// What a part says at the moment.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    pub value: Option<f32>,
    pub force: Option<f32>,
    pub click: Option<bool>,
    pub touch: Option<bool>,
    pub position: Option<[f32; 2]>,
    /// When any of it changed last.
    pub changed_ns: u64,
}

impl Part {
    /// The part `name`, such as `/input/trigger`.
    pub fn find(components: &[ComponentInfo], name: &str) -> Option<Self> {
        let find = |what: &str| {
            let is_it = |c: &ComponentInfo| c.path.strip_prefix(name).and_then(|rest| rest.strip_prefix('/')) == Some(what);
            components.iter().position(is_it)
        };
        let part = Self {
            value: find("value"),
            force: find("force"),
            click: find("click"),
            touch: find("touch"),
            position: find("x").zip(find("y")),
        };
        if part != Self::default() {
            return Some(part);
        }
        // Some drivers have a component of the part's own name.
        let whole = components.iter().position(|component| component.path == name)?;
        match components[whole].kind {
            ComponentKind::Boolean => Some(Self { click: Some(whole), ..Self::default() }),
            ComponentKind::ScalarOneSided | ComponentKind::ScalarTwoSided => Some(Self { value: Some(whole), ..Self::default() }),
            _ => None,
        }
    }

    /// Read it.
    pub fn sample(&self, readings: &[Reading]) -> Sample {
        let mut changed_ns = 0;
        let mut read = |component: Option<usize>| {
            let reading = readings.get(component?).copied().unwrap_or(EMPTY_READING);
            changed_ns = changed_ns.max(reading.changed_ns);
            Some(if reading.value.is_finite() { reading.value } else { 0.0 })
        };
        let (value, force) = (read(self.value), read(self.force));
        let (click, touch) = (read(self.click).map(|v| v > 0.5), read(self.touch).map(|v| v > 0.5));
        let position = self.position.and_then(|(x, y)| Some([read(Some(x))?, read(Some(y))?]));
        Sample { value, force, click, touch, position, changed_ns }
    }
}

/// Other names of the same thing.
fn synonyms(name: &str) -> &'static [&'static str] {
    match name {
        "joystick" => &["thumbstick"],
        "thumbstick" => &["joystick"],
        "trackpad" => &["touchpad"],
        "touchpad" => &["trackpad"],
        "grip" => &["squeeze"],
        "squeeze" => &["grip"],
        "application_menu" => &["menu"],
        "menu" => &["application_menu"],
        _ => &[],
    }
}

/// What does the job of a part on another kind of controller, the best first.
fn substitutes(name: &str) -> &'static [&'static str] {
    match name {
        "joystick" | "thumbstick" => &["trackpad", "touchpad"],
        "trackpad" | "touchpad" => &["joystick", "thumbstick"],
        "a" | "x" | "primary" => &["a", "x", "primary"],
        "b" | "y" | "secondary" => &["b", "y", "secondary", "application_menu", "menu"],
        "application_menu" | "menu" => &["b", "y", "secondary"],
        _ => &[],
    }
}

/// The name of the device's part that a binding means with `/input/<name>`.
/// `foreign` is true for a binding that was made for another kind of
/// controller; `named` are all parts it uses in this hand, so that none of
/// them has to do two jobs.
pub fn resolve<'a>(components: &[ComponentInfo], name: &'a str, foreign: bool, named: &[&str]) -> Option<(std::borrow::Cow<'a, str>, Part)> {
    if let Some(part) = Part::find(components, name) {
        return Some((name.into(), part));
    }
    let bare = name.strip_prefix("/input/")?;
    let find = |other: &&'static str| {
        let path = format!("/input/{other}");
        Part::find(components, &path).map(|part| (path.into(), part))
    };
    if let Some(found) = synonyms(bare).iter().find_map(find) {
        return Some(found);
    }
    let is_free = |other: &&&'static str| {
        let mut taken = named.iter().filter_map(|name| name.strip_prefix("/input/"));
        !taken.any(|name| name == **other || synonyms(name).contains(*other))
    };
    foreign.then(|| substitutes(bare).iter().filter(is_free).find_map(find)).flatten()
}

#[cfg(test)]
pub(crate) fn components(paths: &[&str]) -> Vec<ComponentInfo> {
    let kind = |path: &str| match path.rsplit('/').next() {
        Some("click" | "touch") => ComponentKind::Boolean,
        Some("x" | "y") => ComponentKind::ScalarTwoSided,
        Some("haptic") => ComponentKind::Haptic,
        _ if path.starts_with("/pose/") => ComponentKind::Pose,
        _ if path.contains("skeleton") => ComponentKind::Skeleton,
        _ => ComponentKind::ScalarOneSided,
    };
    paths.iter().map(|path| ComponentInfo { path: (*path).to_owned(), kind: kind(path) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_found_by_name() {
        let touch = components(&["/input/x/click", "/input/joystick/x", "/input/joystick/y", "/input/grip/value", "/input/finger/index"]);
        assert_eq!(Part::find(&touch, "/input/x"), Some(Part { click: Some(0), ..Part::default() }));
        assert_eq!(Part::find(&touch, "/input/finger/index"), Some(Part { value: Some(4), ..Part::default() }));
        assert_eq!(Part::find(&touch, "/input/j"), None);
        let name = |name: &'static str, foreign: bool, named: &[&str]| resolve(&touch, name, foreign, named).map(|(name, _)| name.into_owned());
        assert_eq!(name("/input/thumbstick", false, &[]).as_deref(), Some("/input/joystick"), "another name for the same");
        assert_eq!(name("/input/a", false, &[]), None);
        assert_eq!(name("/input/a", true, &[]).as_deref(), Some("/input/x"));
        assert_eq!(name("/input/trackpad", true, &["/input/a"]).as_deref(), Some("/input/joystick"));
        assert_eq!(name("/input/trackpad", true, &["/input/thumbstick"]), None, "the stick has a job already");
    }
}
