//! Bindings out of made-up files of SteamVR.

use super::*;
use crate::testing::Folder;

/// A binding with one button.
fn sample(app: &str, controller: &str, name: &str, more: &str) -> String {
    format!(
        r#"{{ "app_key" : "{app}", "controller_type" : "{controller}", "name" : "{name}", {more} "bindings" : {{ "/actions/main" : {{ "sources" : [
            {{ "path" : "/user/hand/left/input/trigger", "mode" : "button", "inputs" : {{ "click" : {{ "output" : "/actions/main/in/fire" }} }} }} ] }} }} }}"#
    )
}

/// SteamVR's files: two libraries, saved bindings and items of the Workshop.
struct SteamVr {
    steam: Folder,
    documents: Folder,
}

impl SteamVr {
    fn new(name: &str, settings: &str) -> Self {
        let steam = Folder::new(name);
        steam.write("config/steamvr.vrsettings", settings);
        steam.write("steamapps/appmanifest_1.acf", r#""AppState" { "name" "First game" }"#);
        Self { steam, documents: Folder::new(&format!("{name}-documents")) }
    }

    fn save(&self, file: &str, content: &str) {
        self.documents.write(&format!("steamvr/input/{file}"), content);
    }

    fn read(&self) -> Vec<Found> {
        read(&Places::with_documents(self.steam.path(), Some(self.documents.path().to_owned()))).unwrap()
    }
}

fn title(found: &Found) -> Result<&str, &str> {
    found.binding.as_ref().map(|usable| usable.title.as_str()).map_err(String::as_str)
}

#[test]
fn the_newest_copy_of_what_was_made_in_steamvr_is_in_the_documents() {
    let settings = r#"{ "steam.app.1" : {
        "knuckles_250820_AutosaveURL_steamvrinput" : "vr-input-workshop://11", "knuckles_250820_CurrentURL_steamvrinput" : "vr-input-workshop://11",
        "knuckles_250820_NeedToUpdateAutosave_steamvrinput" : true,
        "oculus_touch_250820_AutosaveURL_steamvrinput" : "vr-input-workshop://12", "oculus_touch_250820_CurrentURL_steamvrinput" : "vr-input-workshop://13",
        "vive_controller_250820_AutosaveURL_steamvrinput" : "vr-input-workshop://14", "vive_controller_250820_PreviousURL_steamvrinput" : "vr-input-workshop://14"
    }, "steamvr" : { "enableHomeApp" : false }, "dashboard" : 3 }"#;
    let steamvr = SteamVr::new("newest", settings);
    steamvr.steam.write("steamapps/workshop/content/250820/11/11_legacy.bin", sample("steam.app.1", "knuckles", "Uploaded", ""));
    steamvr.steam.write("steamapps/workshop/content/250820/13/13_legacy.bin", sample("steam.app.1", "oculus_touch", "Shared", ""));
    for controller in ["knuckles", "oculus_touch", "vive_controller"] {
        steamvr.save(&format!("steam.app.1_{controller}.json"), &sample("steam.app.1", controller, &format!("Mine for {controller}"), r#""category" : "steamvr_input","#));
    }
    steamvr.save("notes.json", "{}");
    let found = steamvr.read();
    let shown: Vec<_> = found.iter().map(|f| (f.controller.as_str(), f.in_use, f.source, title(f).unwrap())).collect();
    assert_eq!(
        shown,
        [
            ("knuckles", true, Source::Saved, "Mine for knuckles"),
            ("oculus_touch", true, Source::Workshop, "Shared"),
            // The user changed one, but uses another, or the application's own.
            ("oculus_touch", false, Source::Saved, "Mine for oculus_touch"),
            ("vive_controller", false, Source::Saved, "Mine for vive_controller"),
        ]
    );
    assert!(found.iter().all(|f| f.app_key == "steam.app.1" && f.name.as_deref() == Some("First game")));
    assert_eq!(found[0].binding.as_ref().unwrap().text, sample("steam.app.1", "knuckles", "Mine for knuckles", r#""category" : "steamvr_input","#), "every letter");
}

#[test]
fn addresses_of_files_are_understood_in_every_form() {
    let folder = Folder::new("addresses");
    let file = folder.write("my binding.json", sample("some.tool", "knuckles", "A file", ""));
    let plain = file.to_string_lossy().into_owned();
    let slashes = plain.replace('\\', "/");
    let address = format!("file:///{}", slashes.trim_start_matches('/'));
    for address in [plain.replace('\\', "\\\\"), address.clone(), address.replace(' ', "%20"), address.replace(':', "%3A").replacen("%3A", ":", 1)] {
        // Also as older versions of SteamVR called the setting.
        for name in ["knuckles_250820_CurrentURL_steamvrinput", "knuckles_250820_CurrentURL", "knuckles_CurrentURL"] {
            let steamvr = SteamVr::new("addresses-steam", &format!(r#"{{ "some.tool" : {{ "{name}" : "{address}" }} }}"#));
            let found = steamvr.read();
            assert_eq!((found.len(), title(&found[0]), found[0].source), (1, Ok("A file"), Source::File), "{address}");
            assert_eq!((found[0].controller.as_str(), found[0].name.as_deref(), found[0].in_use), ("knuckles", None, true));
        }
    }
}

#[test]
fn what_cannot_come_along_says_why() {
    let settings = r#"{
        "a.tool" : { "knuckles_250820_CurrentURL_steamvrinput" : "vr-input-workshop://404" },
        "b.tool" : { "knuckles_250820_CurrentURL_openxr" : "vr-input-workshop://1", "vive_controller_250820_CurrentURL_legacy" : "vr-input-workshop://1" },
        "c.tool" : { "knuckles_250820_CurrentURL_steamvrinput" : "file:///X:/gone/away.json", "vive_controller_250820_CurrentURL_steamvrinput" : "https://example.com/1" },
        "d.tool" : { "knuckles_250820_CurrentURL_steamvrinput" : "bindings.json", "vive_controller_250820_CurrentURL_mind" : "vr-input-workshop://1" },
        "e.tool" : { "knuckles_250820_CurrentURL_steamvrinput" : "", "vive_controller_250820_CurrentURL_steamvrinput" : 7, "_CurrentURL" : "x" },
        "openvr.component.vrcompositor" : { "knuckles_250820_CurrentURL_steamvrinput" : "vr-input-workshop://1" }
    }"#;
    let steamvr = SteamVr::new("reasons", settings);
    steamvr.save("f.json", &sample("f.tool", "knuckles", "", "").replace(r#""inputs""#, r#""nothing""#));
    steamvr.save("g.json", r#"{ "app_key" : "g.tool", "controller_type" : "knuckles" }"#);
    let reasons: Vec<(String, String)> = steamvr.read().into_iter().map(|f| (format!("{} {}", f.app_key, f.controller), f.binding.unwrap_err())).collect();
    let expected = [
        ("a.tool knuckles", "no copy of it on this PC"),
        ("b.tool knuckles", "OpenXR application"),
        ("b.tool vive_controller", "without SteamVR Input"),
        ("c.tool knuckles", if cfg!(windows) { "There is no file" } else { "no file" }),
        ("c.tool vive_controller", "this kind of address"),
        ("d.tool knuckles", "not complete"),
        ("d.tool vive_controller", "way of input"),
        ("f.tool knuckles", "nothing in it"),
        ("g.tool knuckles", "OpenVRX can't read it"),
        ("openvr.component.vrcompositor knuckles", "own dashboard"),
    ];
    assert_eq!(reasons.len(), expected.len(), "{reasons:#?}");
    for ((about, reason), (expected_about, part)) in reasons.iter().zip(expected) {
        assert!(about == expected_about && reason.contains(part), "{about}: {reason}");
    }
}

#[test]
fn what_is_different_with_openvrx_is_told_in_words() {
    let more = r#""options" : { "simulated_controller_type" : "oculus_touch", "device_offsets" : [ { "offset_position" : [0, 0.1, 0] } ] },
        "simulated_actions" : [ { "name" : "x" } ],"#;
    let odd = sample("some.tool", "knuckles", "", more).replace(r#""mode" : "button""#, r#""mode" : "button", "parameters" : { "sparkle" : 1 }"#);
    let usable = check(&odd, "vive_controller").unwrap();
    let parts = ["another controller (Valve Index", "sparkle", "another controller (Oculus Touch)", "moves or turns the hands", "simulates"];
    assert_eq!(usable.notes.len(), parts.len(), "{:#?}", usable.notes);
    assert!(usable.notes.iter().zip(parts).all(|(note, part)| note.contains(part)), "{:#?}", usable.notes);
    let lost = sample("some.tool", "knuckles", "", "").replace(r#""click" :"#, r#""wave" : { "output" : "/actions/main/in/a" }, "click" :"#);
    assert!(check(&lost, "knuckles").unwrap().notes[0].contains("wave (button)"));

    // Nothing to tell about an ordinary one.
    let still = r#""options" : { "simulated_controller_type" : "knuckles", "device_offsets" : [ { "offset_position" : [0, 0, 0] } ] }, "simulated_actions" : [],"#;
    assert_eq!(check(&sample("some.tool", "knuckles", "", still), "knuckles").unwrap().notes, [""; 0]);
}

#[test]
fn without_steamvr_there_is_a_reason_and_no_panic() {
    let steam = Folder::new("without");
    let places = Places::with_documents(steam.path(), None);
    assert!(read(&places).unwrap_err().starts_with("There is no file"));
    for broken in ["", "{", "[]"] {
        steam.write("config/steamvr.vrsettings", broken);
        assert!(read(&places).unwrap_err().contains("can't be understood"), "{broken}");
    }
    steam.write("config/steamvr.vrsettings", "{}");
    assert_eq!(read(&places), Ok(Vec::new()));
}
