//! Windows' fonts for writing that the dashboard's own ones don't have.

use egui::FontData;

use super::Script;

pub(super) const NAME: &str = "Windows";

/// Files in Windows' folder of fonts, the best one first.
fn files(script: Script) -> &'static [&'static str] {
    match script {
        Script::Chinese => &["msyh.ttc", "simsun.ttc"],
        Script::Japanese => &["YuGothM.ttc", "msgothic.ttc"],
        Script::Korean => &["malgun.ttf"],
        Script::Thai => &["LeelawUI.ttf", "tahoma.ttf"],
        Script::Other => &["segoeui.ttf"],
    }
}

/// A font, with a name to tell it from others.
pub(super) fn font_for(script: Script) -> Option<(String, FontData)> {
    let folder = std::env::var_os("WINDIR").map_or_else(|| "C:\\Windows".into(), std::path::PathBuf::from).join("Fonts");
    files(script).iter().find_map(|file| {
        let bytes = std::fs::read(folder.join(file)).inspect_err(|error| tracing::debug!(file, %error, "font not read")).ok()?;
        Some(((*file).to_owned(), FontData::from_owned(bytes)))
    })
}
