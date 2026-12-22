//! Lists the VR applications on this PC, as the runtime finds them.  Nothing
//! is started, and nothing is changed.
//!
//! `--registered` lists them the way OpenVR programs see them instead.

use std::time::Instant;

use openvrx_apps::{default_runtimes, AppLibrary, LibraryOptions};

fn main() {
    let library = AppLibrary::new(LibraryOptions::new(openvrx_core::logging::runtime_dir()));
    let start = Instant::now();
    let problems = library.refresh();
    let took = start.elapsed();
    if std::env::args().any(|argument| argument == "--registered") {
        for one in library.registered() {
            let marks = [(one.dashboard_overlay, "overlay"), (one.template, "template"), (one.hidden, "hidden"), (one.auto_launch, "starts along")];
            let marks: Vec<&str> = marks.iter().filter(|(is, _)| *is).map(|(_, mark)| *mark).collect();
            println!("{}  \"{}\"  [{}]  {}", one.key, one.name, one.source, marks.join(", "));
            println!("    starts    {}{} {}", one.binary, one.url, one.arguments);
            println!("    manifest  {}", one.manifest);
            println!("    last      {}", one.last_launch);
        }
    } else {
        for app in library.applications() {
            println!("{}  \"{}\"  [{:?}, {:?}, {:?}]{}", app.key, app.name, app.source, app.kind, app.apis, if app.guess { "  a guess" } else { "" });
            if !app.other_keys.is_empty() {
                println!("    also      {}", app.other_keys.join(", "));
            }
            println!("    starts    {} {}", app.program.unwrap_or_default().display(), app.arguments);
            println!("    in        {}", app.working_folder.unwrap_or_default().display());
            println!("    picture   {}", app.image.unwrap_or_default().display());
            if app.starts_with_steamvr {
                println!("    starts along with SteamVR");
            }
            app.notes.iter().for_each(|note| println!("    note      {note}"));
            if let Some(problem) = app.problem {
                println!("    PROBLEM   {problem}");
            }
        }
    }
    println!("\n{} applications in {} ms", library.applications().len(), took.as_millis());
    problems.iter().for_each(|problem| println!("problem: {problem}"));
    println!("default runtimes: {:#?}", default_runtimes());
}
