//! Linux' fonts for writing that the dashboard's own ones don't have, through
//! `fc-list` of fontconfig, which every desktop uses to find its fonts.

use std::process::{Command, Stdio};

use egui::FontData;

use super::Script;

pub(super) const NAME: &str = "the system";

/// What a font has to have: letters, and for Chinese the language, because the
/// Japanese write some of the same letters differently.  Fonts for "other"
/// writing have that of several: Arabic, Hebrew, Armenian and Georgian.
fn patterns(script: Script) -> &'static [&'static str] {
    match script {
        Script::Chinese => &[":charset=4e2d:lang=zh-cn", ":charset=4e2d"],
        Script::Japanese => &[":charset=3042:lang=ja", ":charset=3042"],
        Script::Korean => &[":charset=ac00:lang=ko", ":charset=ac00"],
        Script::Thai => &[":charset=e01"],
        Script::Other => &[":charset=627 5d0 531 10d0", ":charset=627 5d0", ":charset=627", ":charset=5d0"],
    }
}

/// A file with a font, and its place in there.
#[derive(Debug, PartialEq, Eq)]
struct Found {
    file: String,
    index: u32,
}

/// The best one that egui can show in what `fc-list` prints: upright and of usual
/// weight, and rather one that has only that weight.
fn best(text: &str) -> Option<Found> {
    let faces = text.lines().filter_map(|line| {
        let mut parts = line.split('\t');
        let mut next = || parts.next();
        let (file, index, weight, slant, width, varies, format) = (next()?, next()?, next()?, next()?, next()?, next()?, next()?);
        let index: u32 = index.parse().ok()?;
        // The upper half of the number is a variation, which egui can't show.
        if index >> 16 != 0 || !matches!(format, "TrueType" | "CFF") {
            return None;
        }
        // fontconfig's number for a usual weight is 80.  One that varies has a
        // range in its place.
        let off = weight.parse::<f32>().map_or(500.0, |weight| (weight - 80.0).abs());
        let odd = [slant != "0", width != "100" && varies != "True"].into_iter().filter(|odd| *odd).count();
        Some((odd as f32 * 1000.0 + off, Found { file: file.to_owned(), index }))
    });
    // By name among equals, so that it is the same one every time.
    faces.min_by(|(a, x), (b, y)| a.total_cmp(b).then_with(|| (&x.file, x.index).cmp(&(&y.file, y.index)))).map(|(_, found)| found)
}

fn installed(pattern: &str) -> Option<String> {
    const FORMAT: &str = "%{file}\\t%{index}\\t%{weight}\\t%{slant}\\t%{width}\\t%{variable}\\t%{fontformat}\\n";
    let output = Command::new("fc-list").args(["--format", FORMAT, pattern]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let output = output.inspect_err(|error| tracing::warn!(%error, "fc-list can't be started (package fontconfig)")).ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// A font, with a name to tell it from others.
pub(super) fn font_for(script: Script) -> Option<(String, FontData)> {
    let Found { file, index } = patterns(script).iter().find_map(|pattern| best(&installed(pattern)?))?;
    let bytes = std::fs::read(&file).inspect_err(|error| tracing::warn!(file, %error, "font not read")).ok()?;
    Some((format!("{file}#{index}"), FontData { index, ..FontData::from_owned(bytes) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_font_is_taken_before_others() {
        let face = |file: &str, index: u32, weight: &str, slant: u32, varies: &str| {
            format!("/f/{file}\t{index}\t{weight}\t{slant}\t100\t{varies}\tCFF\n")
        };
        let found = |file: &str, index| Some(Found { file: format!("/f/{file}"), index });
        let (bold, usual) = (face("a.ttc", 0, "200", 0, "False"), face("b.ttc", 2, "80", 0, "False"));
        let (slanted, varying) = (face("c.ttf", 0, "80", 100, "False"), face("d.ttf", 0, "[0 210]", 0, "True"));
        let variation = face("d.ttf", 4 << 16, "80", 0, "False");
        assert_eq!(best(&[bold.clone(), slanted.clone(), usual].concat()), found("b.ttc", 2));
        assert_eq!(best(&[slanted.clone(), bold].concat()), found("a.ttc", 0));
        assert_eq!(best(&[variation, varying, slanted].concat()), found("d.ttf", 0), "better than one that is slanted");
        assert_eq!(best("nonsense\n"), None);
    }

    /// Whatever is installed: fontconfig understands what it is asked.
    #[test]
    fn fontconfig_answers() {
        assert!(best(&installed(":charset=61").expect("fc-list")).is_some(), "some font has an a");
        assert_eq!(best(&installed(":charset=61 10ffff").expect("fc-list")), None);
    }
}
