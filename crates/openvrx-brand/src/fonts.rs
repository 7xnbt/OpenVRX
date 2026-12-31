//! The interface's fonts: the system's own faces, or the font the user chose.
//!
//! Fonts are read from the computer at run time and never redistributed;
//! where one is missing, egui's built-in face is used.  Icons always come
//! from the Phosphor font, whatever is chosen.
//!
//! egui panics on a font it can't parse, so a chosen one is checked before it
//! gets there.

use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;
use std::sync::Arc;

use ab_glyph::{Font as _, FontRef};
use egui::{Context, FontData, FontDefinitions, FontFamily};

use crate::look::FontChoice;
use crate::theme::family;

/// Which fonts [`install_font`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FontReport {
    /// Fonts loaded from the system.
    pub loaded: Vec<&'static str>,
    /// Fonts that were not found (egui's built-in faces are used instead).
    pub missing: Vec<&'static str>,
    /// Why the chosen font, or one of its weights, isn't used.  For people.
    pub problem: Option<String>,
}

/// The font families installed on this computer that can write Latin text,
/// sorted by name.  Takes a moment: call it from a thread of its own.
pub fn system_fonts() -> Result<Vec<String>, String> {
    #[cfg(windows)]
    return crate::dwrite::families();
    #[cfg(target_os = "linux")]
    return crate::fontconfig::families();
    #[cfg(target_os = "macos")]
    crate::no_font_list::families()
}

/// Load the default fonts: Segoe UI, Bahnschrift and Cascadia Mono on
/// Windows, the desktop's own on Linux, egui's on macOS, and the Phosphor icons.
pub fn install_fonts(ctx: &Context) -> FontReport {
    install_font(ctx, &FontChoice::Default)
}

/// Load the interface's fonts, with `choice` for its text.  Code and logs
/// keep their font, and letters the chosen one lacks come from the default.
///
/// When the chosen font can't be used, the default one is shown and
/// [`FontReport::problem`] says why.  The fonts change with the next frame.
pub fn install_font(ctx: &Context, choice: &FontChoice) -> FontReport {
    let (fonts, report) = definitions(choice);
    ctx.set_fonts(fonts);
    report
}

#[cfg(windows)]
fn fonts_dir() -> Option<PathBuf> {
    let windir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    Some(windir.join("Fonts"))
}

fn definitions(choice: &FontChoice) -> (FontDefinitions, FontReport) {
    let mut defs = FontDefinitions::default();
    let mut report = FontReport::default();
    #[cfg(windows)]
    let dir = fonts_dir();
    #[cfg(target_os = "linux")]
    let system = crate::fontconfig::Defaults::find();
    let mut load = |key: &'static str, files: &[&str], defs: &mut FontDefinitions| -> Option<String> {
        #[cfg(target_os = "linux")]
        if let Some(face) = system_face(&system, key, files) {
            defs.font_data.insert(key.to_owned(), Arc::new(face));
            report.loaded.push(key);
            return Some(key.to_owned());
        }
        #[cfg(windows)]
        for file in files {
            if let Some(bytes) = dir.as_ref().and_then(|dir| std::fs::read(dir.join(file)).ok()) {
                defs.font_data.insert(key.to_owned(), Arc::new(FontData::from_owned(bytes)));
                report.loaded.push(key);
                return Some(key.to_owned());
            }
        }
        #[cfg(target_os = "macos")]
        let _ = (files, &defs);
        report.missing.push(key);
        None
    };

    let regular = load("ui-regular", &["segoeui.ttf"], &mut defs);
    // Without any font installed, the text is egui's own.  It has to stand
    // before the icons, whose font has empty small letters.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let regular = regular.or_else(|| defs.families.get(&FontFamily::Proportional)?.first().cloned());
    let mono = load("ui-mono", &["CascadiaMono.ttf", "consola.ttf"], &mut defs);
    let chosen = chosen_faces(choice);
    // The first font of each family; the others stand behind it.
    let [regular_first, semibold, bold, light, display] = match &chosen {
        Ok(Some(chosen)) => {
            for (i, face) in chosen.faces.iter().enumerate() {
                defs.font_data.insert(format!("chosen-{i}"), Arc::new(face.clone()));
            }
            let [regular, semibold, bold, light] = chosen.weights.map(|i| Some(format!("chosen-{i}")));
            [regular, semibold.clone(), bold, light, semibold]
        }
        Ok(None) | Err(_) => {
            let semibold = load("ui-semibold", &["seguisb.ttf", "segoeuib.ttf"], &mut defs).or(regular.clone());
            let bold = load("ui-bold", &["segoeuib.ttf", "seguisb.ttf"], &mut defs).or(semibold.clone());
            let light = load("ui-light", &["segoeuisl.ttf", "segoeuil.ttf"], &mut defs).or(regular.clone());
            let display = load("ui-display", &["bahnschrift.ttf"], &mut defs).or(semibold.clone());
            [regular.clone(), semibold, bold, light, display]
        }
    };
    report.problem = match chosen {
        Ok(chosen) => chosen.and_then(|c| c.problem),
        Err(problem) => Some(problem),
    };

    defs.font_data.insert(
        "phosphor".to_owned(),
        Arc::new(egui_phosphor::Variant::Regular.font_data().tweak(egui::FontTweak {
            scale: 1.0,
            y_offset_factor: 0.02,
            y_offset: 0.0,
            baseline_offset_factor: 0.0,
        })),
    );

    let built_in: Vec<String> = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let chain = |first: Option<String>| -> Vec<String> {
        let mut fonts: Vec<String> = first.into_iter().chain(["phosphor".to_owned()]).collect();
        // What a chosen font lacks.
        if let Some(regular) = regular.as_ref().filter(|r| !fonts.contains(r)) {
            fonts.push(regular.clone());
        }
        let rest: Vec<String> = built_in.iter().filter(|font| !fonts.contains(font)).cloned().collect();
        fonts.extend(rest);
        fonts
    };
    let named = |name: &str| FontFamily::Name(name.into());
    defs.families.insert(FontFamily::Proportional, chain(regular_first));
    defs.families.insert(named(family::SEMIBOLD), chain(semibold));
    defs.families.insert(named(family::BOLD), chain(bold));
    defs.families.insert(named(family::LIGHT), chain(light));
    defs.families.insert(named(family::DISPLAY), chain(display));
    defs.families.insert(named(family::ICONS), chain(None));
    let mut mono_chain = defs.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    mono_chain.splice(0..0, mono);
    mono_chain.insert(1.min(mono_chain.len()), "phosphor".to_owned());
    defs.families.insert(FontFamily::Monospace, mono_chain);
    (defs, report)
}

/// The desktop's font in place of one of Windows' (`_files`), whose size it
/// gets.
#[cfg(target_os = "linux")]
fn system_face(system: &crate::fontconfig::Defaults, key: &str, _files: &[&str]) -> Option<FontData> {
    let file = match key {
        "ui-mono" => system.code(),
        "ui-regular" => system.text(400),
        // There is none like Bahnschrift.
        "ui-semibold" | "ui-display" => system.text(600),
        "ui-bold" => system.text(700),
        "ui-light" => system.text(300),
        _ => None,
    }?;
    load_face(&file.path, file.index).inspect_err(|why| tracing::warn!("{why}")).ok()
}

/// The weights the interface uses: regular, semibold, bold and light.
const WEIGHTS: [u16; 4] = [400, 600, 700, 300];

/// A chosen font, ready for egui.
struct Chosen {
    faces: Vec<FontData>,
    /// For each of [`WEIGHTS`] its place in `faces`.
    weights: [usize; 4],
    /// Why a weight is missing.
    problem: Option<String>,
}

fn chosen_faces(choice: &FontChoice) -> Result<Option<Chosen>, String> {
    let name = match choice {
        FontChoice::Default => return Ok(None),
        FontChoice::File(path) => return Ok(Some(Chosen { faces: vec![load_face(path, 0)?], weights: [0; 4], problem: None })),
        FontChoice::Family(name) => name,
    };
    family_faces(name).map(Some)
}

/// A family's faces.  Many families have two weights only, so a file is often
/// the nearest one for several.
fn family_faces(name: &str) -> Result<Chosen, String> {
    #[cfg(windows)]
    use crate::dwrite::faces;
    #[cfg(target_os = "linux")]
    use crate::fontconfig::faces;
    #[cfg(target_os = "macos")]
    use crate::no_font_list::faces;
    let files = faces(name, &WEIGHTS)?;
    let mut chosen = Chosen { faces: Vec::new(), weights: [0; 4], problem: None };
    for (i, file) in files.iter().enumerate() {
        if let Some(first) = files[..i].iter().position(|f| f == file) {
            chosen.weights[i] = chosen.weights[first];
            continue;
        }
        match load_face(&file.path, file.index) {
            Ok(face) => {
                chosen.weights[i] = chosen.faces.len();
                chosen.faces.push(face);
            }
            // Without the regular weight there is nothing to show.
            Err(why) if i == 0 => return Err(why),
            Err(why) => chosen.problem = Some(format!("“{name}” is shown in its regular weight only.  {why}")),
        }
    }
    Ok(chosen)
}

/// Largest font file that is loaded.  The largest that come with Windows have
/// about 35 MB.
const MAX_FILE: u64 = 64 << 20;

/// Read a font file and make it fit the interface.
fn load_face(path: &Path, index: u32) -> Result<FontData, String> {
    let name = path.display();
    let failed = |e: std::io::Error| format!("Couldn't read the font {name}: {e}");
    let size = std::fs::metadata(path).map_err(failed)?.len();
    if size > MAX_FILE {
        return Err(format!("The font {name} is too large to load ({} MB).", size >> 20));
    }
    let mut bytes = std::fs::read(path).map_err(failed)?;
    fit(&mut bytes, index).map_err(|why| format!("The font {name} {why}."))?;
    Ok(FontData { index, ..FontData::from_owned(bytes) })
}

// Segoe UI's proportions, in parts of the font size, as measured in its file.
// The interface's sizes were chosen with it.
const X_HEIGHT: f32 = 0.5;
const LINE: f32 = 1.33;
/// From the top of a line to the middle of its capitals.
const CAPS_MIDDLE: f32 = 0.729;

/// Check a font, and give it the size and the line height of the default one.
///
/// Fonts of the same nominal size differ a lot: Verdana's small letters are a
/// tenth taller than Segoe UI's, and Gabriola's lines are almost twice as
/// high.  To keep rows and buttons in shape, the copy in memory gets a unit
/// size that makes its small letters as tall as Segoe UI's, and lines as high
/// as Segoe UI's with the capitals at the same place.  The letters themselves
/// stay as they are.
fn fit(data: &mut [u8], index: u32) -> Result<(), &'static str> {
    const NO_FONT: &str = "isn't a TrueType or OpenType font";
    let (units_per_em, x_height, cap_height) = {
        let font = FontRef::try_from_slice_and_index(data, index).map_err(|_| NO_FONT)?;
        if ('a'..='z').chain('A'..='Z').chain('0'..='9').any(|letter| font.glyph_id(letter).0 == 0) {
            return Err("has no Latin letters and digits");
        }
        // `None` for letters without an outline, such as pictures of letters.
        let height = |letter| font.outline(font.glyph_id(letter)).map(|o| (o.bounds.min.y - o.bounds.max.y).abs());
        let (Some(x), Some(cap)) = (height('x'), height('H')) else { return Err("has no outlines for its letters") };
        (font.units_per_em().unwrap_or_default(), x, cap)
    };
    if !(16.0..=16384.0).contains(&units_per_em) {
        return Err(NO_FONT);
    }
    // Capitals-only and script fonts are not scaled all the way.
    let scale = (X_HEIGHT * units_per_em / x_height).clamp(0.8, 1.25);
    let units = (units_per_em / scale).round().clamp(16.0, 16384.0);
    let ascent = CAPS_MIDDLE * units + cap_height * 0.5;
    let descent = LINE * units - ascent;
    let signed = |v: f32| (v.round() as i16) as u16;

    let head = table(data, index, b"head").ok_or(NO_FONT)?;
    put(data, head + 18, units as u16).ok_or(NO_FONT)?;
    let hhea = table(data, index, b"hhea").ok_or(NO_FONT)?;
    for (offset, value) in [(4, signed(ascent)), (6, signed(-descent)), (8, 0)] {
        put(data, hhea + offset, value).ok_or(NO_FONT)?;
    }
    if let Some(os2) = table(data, index, b"OS/2") {
        // Bit 7 of fsSelection says to take the line height from this table.
        let flags = number(data, os2 + 62, 2).ok_or(NO_FONT)?;
        put(data, os2 + 62, (flags & !(1 << 7)) as u16).ok_or(NO_FONT)?;
    }
    // What egui will do with it; nothing above should have broken it.
    FontRef::try_from_slice_and_index(data, index).map(|_| ()).map_err(|_| NO_FONT)
}

/// A big-endian number of `bytes` bytes (up to 4) at a place in the file.
fn number(data: &[u8], at: usize, bytes: usize) -> Option<u32> {
    let field = data.get(at..at.checked_add(bytes)?)?;
    Some(field.iter().fold(0, |n, b| n << 8 | u32::from(*b)))
}

/// Overwrite a 16-bit number.
fn put(data: &mut [u8], at: usize, value: u16) -> Option<()> {
    data.get_mut(at..at.checked_add(2)?)?.copy_from_slice(&value.to_be_bytes());
    Some(())
}

/// Where a table starts in the file.  The layout is in the OpenType
/// specification, "Organization of an OpenType Font".
fn table(data: &[u8], index: u32, tag: &[u8; 4]) -> Option<usize> {
    let font = if data.starts_with(b"ttcf") { number(data, 12 + 4 * index as usize, 4)? as usize } else { 0 };
    let tables = number(data, font.checked_add(4)?, 2)? as usize;
    (0..tables)
        .map(|i| font + 12 + 16 * i)
        .find(|at| data.get(*at..*at + 4) == Some(tag))
        .and_then(|at| number(data, at + 8, 4))
        .map(|at| at as usize)
}

#[cfg(test)]
mod tests {
    use egui::FontId;

    use super::*;
    use crate::theme::font;

    /// Sizes of a line of text and of a small letter, with a font installed.
    fn measured(choice: &FontChoice) -> (FontReport, Vec<f32>, f32) {
        let ctx = Context::default();
        let report = install_font(&ctx, choice);
        // The fonts are there in the first frame.
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let sizes = [FontId::proportional(14.0), FontId::proportional(24.0), font::semibold(14.0), font::light(14.0), font::display(26.0)];
        ctx.fonts(|f| {
            let lines = sizes.iter().map(|id| f.row_height(id)).collect();
            let width = f.glyph_width(&FontId::proportional(14.0), 'n');
            (report, lines, width)
        })
    }

    /// The installed ones of some families everybody knows.
    fn known_families() -> Vec<String> {
        let wanted = [
            "Arial",
            "Calibri",
            "Cambria Math",
            "Comic Sans MS",
            "Consolas",
            "Gabriola",
            "Georgia",
            "Impact",
            "Segoe Print",
            "Times New Roman",
            "Verdana",
            "DejaVu Serif",
            "Liberation Serif",
            "Adwaita Mono",
        ];
        match system_fonts() {
            Ok(installed) => wanted.into_iter().filter(|name| installed.iter().any(|i| i == name)).map(str::to_owned).collect(),
            Err(why) => {
                eprintln!("skipped: {why}");
                Vec::new()
            }
        }
    }

    #[test]
    fn every_font_gives_lines_of_the_same_height() {
        let families = known_families();
        let (_, stock, stock_width) = measured(&FontChoice::Default);
        for name in families {
            let (report, lines, width) = measured(&FontChoice::Family(name.clone()));
            assert_eq!(report.problem, None);
            // The stock numerals are in another font, so they don't count.
            for (line, stock) in lines.iter().zip(&stock).take(4) {
                assert!((line - stock).abs() <= 0.1, "{name}: {lines:?} instead of {stock:?}");
            }
            assert!(width != stock_width, "{name} looks like the default font");
        }
    }

    #[test]
    fn every_listed_font_can_be_used() {
        let families = match system_fonts() {
            Ok(families) => families,
            Err(why) => return eprintln!("skipped: {why}"),
        };
        assert!(!families.is_empty());
        let small = |path: &Path| std::fs::metadata(path).is_ok_and(|m| m.len() < 2 << 20);
        for name in families {
            #[cfg(target_os = "linux")]
            use crate::fontconfig as dwrite;
            #[cfg(target_os = "macos")]
            use crate::no_font_list as dwrite;
            #[cfg(windows)]
            use crate::dwrite;
            for file in dwrite::faces(&name, &WEIGHTS[..1]).unwrap_or_else(|e| panic!("{name}: {e}")) {
                // The large ones only take longer.
                if small(&file.path) {
                    load_face(&file.path, file.index).unwrap_or_else(|e| panic!("{name}: {e}"));
                }
            }
        }
    }

    #[test]
    fn a_font_that_cannot_be_used_is_reported_and_the_default_shown() {
        let dir = std::env::temp_dir().join(format!("openvrx-fonts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder for the test");
        let (_, stock, stock_width) = measured(&FontChoice::Default);
        let mut broken = vec![
            ("text.ttf", b"This is a letter, not a font.".to_vec()),
            ("empty.ttf", Vec::new()),
            // Headers that promise more than there is.
            ("header.ttf", b"\0\x01\0\0\xFF\xFF\0\0\0\0\0\0head".to_vec()),
            ("collection.ttc", b"ttcf\0\x01\0\0\0\0\0\x01\xFF\xFF\xFF\xFF".to_vec()),
            // Only icons.
            ("icons.ttf", egui_phosphor::Variant::Regular.font_data().font.into_owned()),
        ];
        #[cfg(windows)]
        let whole = fonts_dir().map(|dir| dir.join("segoeui.ttf"));
        #[cfg(target_os = "linux")]
        let whole = crate::fontconfig::Defaults::find().text(400).map(|file| file.path);
        #[cfg(target_os = "macos")]
        let whole: Option<std::path::PathBuf> = None;
        if let Some(segoe) = whole.and_then(|file| std::fs::read(file).ok()) {
            // Not every font of Linux has something needed in its second half.
            #[cfg(windows)]
            broken.push(("half.ttf", segoe[..segoe.len() / 2].to_vec()));
            broken.push(("start.ttf", segoe[..300].to_vec()));
        }
        for (name, bytes) in broken {
            let path = dir.join(name);
            std::fs::write(&path, bytes).expect("a file for the test");
            let (report, lines, width) = measured(&FontChoice::File(path));
            let problem = report.problem.unwrap_or_else(|| panic!("{name} was accepted"));
            assert!(problem.contains(name), "{problem}");
            assert_eq!((lines, width), (stock.clone(), stock_width), "{name}");
        }
        for choice in [FontChoice::File(dir.join("missing.ttf")), FontChoice::Family("No Such Font 123".into())] {
            assert!(measured(&choice).0.problem.is_some_and(|p| p.contains(&choice.name())), "{choice:?}");
        }
        std::fs::remove_dir_all(&dir).expect("the test's folder can be removed");
    }
}
