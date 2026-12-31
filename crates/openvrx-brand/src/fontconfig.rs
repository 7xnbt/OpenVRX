//! Linux' fonts by name, through `fc-list` and `fc-match` of fontconfig, which
//! every desktop uses to find its fonts.
//!
//! Many families come as one file whose weight can be varied.  egui shows such
//! a file in its usual weight only, so they count as having no other.

use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Where one weight of a family is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FaceFile {
    pub path: PathBuf,
    /// Position in a file that holds several fonts.
    pub index: u32,
}

/// An upright face, with a weight as fonts count it: 400 is regular.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Face {
    family: String,
    weight: u16,
    file: FaceFile,
}

/// The interface's fonts for a PC where the desktop's own has no bold face:
/// widespread ones that do, the best first.
const WITH_BOLD: [&str; 9] =
    ["Inter", "Noto Sans", "Open Sans", "Roboto", "Ubuntu", "Source Sans 3", "Cantarell", "DejaVu Sans", "Liberation Sans"];
/// From here on a face counts as bold.
const BOLD: u16 = 600;

fn run(program: &str, arguments: &[&str]) -> Result<String, String> {
    let output = Command::new(program).args(arguments).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let output = output.map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("the program {program} isn't installed (package fontconfig)"),
        _ => format!("{program} can't be started: {e}"),
    })?;
    if !output.status.success() {
        return Err(format!("{program} failed ({})", output.status));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The upright faces that can write English.
fn installed() -> Result<Vec<Face>, String> {
    const FORMAT: &str = "%{file}\\t%{index}\\t%{weight}\\t%{slant}\\t%{width}\\t%{variable}\\t%{fontformat}\\t%{family[0]}\\n";
    run("fc-list", &["--format", FORMAT, ":lang=en"]).map(|text| text.lines().filter_map(face_in).collect())
}

/// What a line of `fc-list` says; `None` for faces that aren't of use here.
fn face_in(line: &str) -> Option<Face> {
    let mut parts = line.split('\t');
    let mut next = || parts.next();
    let (path, index, weight, slant, width, variable, format, family) = (next()?, next()?, next()?, next()?, next()?, next()?, next()?, next()?);
    let index: u32 = index.parse().ok()?;
    // The upper half of the number is a variation, which egui can't show.
    let usable = index >> 16 == 0 && variable != "True" && matches!(format, "TrueType" | "CFF");
    // Not slanted, and neither narrow nor wide.
    let plain = slant == "0" && width == "100";
    let weight = weight_of(weight.parse().ok()?);
    (usable && plain && !family.is_empty()).then(|| Face { family: family.to_owned(), weight, file: FaceFile { path: path.into(), index } })
}

/// fontconfig counts weights in its own way.
fn weight_of(fontconfig: f32) -> u16 {
    const KNOWN: [(f32, u16); 11] =
        [(0.0, 100), (40.0, 200), (50.0, 300), (55.0, 350), (75.0, 380), (80.0, 400), (100.0, 500), (180.0, 600), (200.0, 700), (205.0, 800), (210.0, 900)];
    let distance = |known: &(f32, u16)| (known.0 - fontconfig).abs();
    KNOWN.into_iter().min_by(|a, b| distance(a).total_cmp(&distance(b))).map_or(400, |(_, weight)| weight)
}

/// The file of the family's face nearest to a weight.
fn nearest(faces: &[Face], family: &str, weight: u16) -> Option<FaceFile> {
    let of_family = faces.iter().filter(|face| face.family.eq_ignore_ascii_case(family));
    // Of two that are as near, the one on the same side of regular.
    let distance = |face: &Face| (face.weight.abs_diff(weight), if weight > 400 { 1000 - face.weight } else { face.weight });
    of_family.min_by_key(|face| distance(face)).map(|face| face.file.clone())
}

/// The families that can write Latin text, sorted by name.
pub(crate) fn families() -> Result<Vec<String>, String> {
    let mut names: Vec<String> = installed()?.into_iter().map(|face| face.family).collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    Ok(names)
}

/// The files of a family's upright faces nearest to `weights` (400 is
/// regular, 700 bold), in the same order.
pub(crate) fn faces(family: &str, weights: &[u16]) -> Result<Vec<FaceFile>, String> {
    let installed = installed().map_err(|why| format!("The font “{family}” can't be looked for: {why}."))?;
    let files: Option<Vec<FaceFile>> = weights.iter().map(|weight| nearest(&installed, family, *weight)).collect();
    files.ok_or_else(|| format!("The font “{family}” isn't installed on this computer."))
}

/// The interface's own fonts on this PC.
#[derive(Debug, Default)]
pub(crate) struct Defaults {
    faces: Vec<Face>,
    text: Option<String>,
    code: Option<String>,
}

impl Defaults {
    /// Ask fontconfig.  Without it there are none, and the log says why.
    pub fn find() -> Defaults {
        let faces = installed().unwrap_or_else(|why| {
            tracing::warn!("the built-in font is used: {why}");
            Vec::new()
        });
        let desktops = |kind: &str| run("fc-match", &["--format", "%{family[0]}", kind]).ok();
        Self::choose(faces, desktops("sans-serif"), desktops("monospace"))
    }

    /// The desktop's own font for text, unless it has no bold face and another
    /// one here does.
    fn choose(faces: Vec<Face>, text: Option<String>, code: Option<String>) -> Defaults {
        let is_here = |name: &str, at_least: u16| faces.iter().any(|face| face.family.eq_ignore_ascii_case(name) && face.weight >= at_least);
        let with_bold = text.iter().map(String::as_str).chain(WITH_BOLD).find(|name| is_here(name, BOLD)).map(str::to_owned);
        let text = with_bold.or_else(|| text.into_iter().chain(WITH_BOLD.map(str::to_owned)).find(|name| is_here(name, 0)));
        let code = code.filter(|name| is_here(name, 0));
        Defaults { faces, text, code }
    }

    /// The file for text in a weight.
    pub fn text(&self, weight: u16) -> Option<FaceFile> {
        nearest(&self.faces, self.text.as_deref()?, weight)
    }

    /// The file for code and logs.
    pub fn code(&self) -> Option<FaceFile> {
        nearest(&self.faces, self.code.as_deref()?, 400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(family: &str, weight: u16) -> Face {
        Face { family: family.into(), weight, file: FaceFile { path: format!("/{family}-{weight}").into(), index: 0 } }
    }

    #[test]
    fn only_upright_faces_that_egui_can_show_are_taken() {
        let line = |index: &str, weight: &str, slant: &str, variable: &str| {
            face_in(&format!("/f/A.ttf\t{index}\t{weight}\t{slant}\t100\t{variable}\tTrueType\tA Sans"))
        };
        let bold = Face { family: "A Sans".into(), weight: 700, file: FaceFile { path: "/f/A.ttf".into(), index: 2 } };
        assert_eq!(line("2", "200", "0", "False"), Some(bold));
        assert_eq!(line("458752", "200", "0", "False"), None, "a variation");
        assert_eq!(line("0", "[0 210]", "0", "True"), None, "all of them");
        assert_eq!(line("0", "80", "100", "False"), None, "italic");
        assert_eq!(face_in("nonsense"), None);
    }

    #[test]
    fn the_nearest_weight_is_shown() {
        let faces = [face("A", 300), face("A", 400), face("A", 700), face("B", 600)];
        let weight = |wanted| nearest(&faces, "a", wanted).unwrap().path;
        assert_eq!([300, 400, 600, 900].map(weight), ["/A-300", "/A-400", "/A-700", "/A-700"].map(PathBuf::from));
        assert_eq!(nearest(&faces, "C", 400), None);
    }

    #[test]
    fn the_desktops_font_is_used_if_it_has_a_bold_face() {
        let text = |faces: &[Face], desktops: &str| Defaults::choose(faces.to_vec(), Some(desktops.into()), None).text;
        let both = |family| [face(family, 400), face(family, 700)];
        let (own, noto) = (both("Own Sans"), both("Noto Sans"));
        assert_eq!(text(&[own.clone(), noto.clone()].concat(), "Own Sans").as_deref(), Some("Own Sans"));
        assert_eq!(text(&[&own[..1], &noto[..]].concat(), "Own Sans").as_deref(), Some("Noto Sans"));
        assert_eq!(text(&own[..1], "Own Sans").as_deref(), Some("Own Sans"), "better than the built-in one");
        assert_eq!(text(&[], "Own Sans"), None);
    }
}
