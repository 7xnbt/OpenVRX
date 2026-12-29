//! Icons and models of real devices: what OpenVRX finds, and the pack it can
//! carry them in.

use std::io::Write as _;

use openvrx_assets::icons::{IconKind, IconRequest, IconState};
use openvrx_assets::{ArtPack, SteamVrInstall};
use openvrx_core::logging;

/// `pack [info] [file]`: bundle the device art of the SteamVR install into a
/// pack, or say what is in one.
pub fn pack(args: &[String]) -> Result<(), String> {
    let default_path = logging::runtime_dir().join("device-art.ovxpack");
    let positional: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| !a.starts_with('-'))
        .collect();

    if positional.first().copied() == Some("info") {
        let path = positional
            .get(1)
            .map(std::path::PathBuf::from)
            .unwrap_or(default_path);
        let pack = ArtPack::open(&path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let s = pack.summary();
        println!("art pack: {}", path.display());
        println!("  built from {}", pack.made_from());
        println!(
            "  {} drivers, {} icons, {} models, {:.1} MiB",
            s.drivers,
            s.icons,
            s.models,
            s.bytes as f64 / (1024.0 * 1024.0)
        );
        return Ok(());
    }

    let out = positional
        .iter()
        .copied()
        .find(|a| *a != "build")
        .map(std::path::PathBuf::from)
        .unwrap_or(default_path);
    let install = SteamVrInstall::discover(None);
    if install.runtime.is_none() && install.drivers.is_empty() {
        return Err("no SteamVR installation found to take device art from".into());
    }
    let made_from = install
        .runtime
        .as_ref()
        .map(|r| r.display().to_string())
        .unwrap_or_else(|| "SteamVR drivers".to_owned());
    println!("building device art into {} ...", out.display());
    let last = std::cell::Cell::new(-1i32);
    let summary = openvrx_assets::pack::build(&install, &made_from, &out, &|f| {
        let pct = (f * 100.0) as i32;
        if pct / 5 != last.get() / 5 {
            last.set(pct);
            print!("\r  {pct:3}%");
            let _ = std::io::stdout().flush();
        }
    })
    .map_err(|e| e.to_string())?;
    println!(
        "\r  done: {} drivers, {} icons, {} models, {:.1} MiB",
        summary.drivers,
        summary.icons,
        summary.models,
        summary.bytes as f64 / (1024.0 * 1024.0)
    );
    if !summary.skipped.is_empty() {
        println!("  {} files were left out:", summary.skipped.len());
        for line in summary.skipped.iter().take(10) {
            println!("    {line}");
        }
        if summary.skipped.len() > 10 {
            println!("    ... and {} more", summary.skipped.len() - 10);
        }
    }
    println!("\nOpenVRX will now use this pack; SteamVR is no longer needed for device art.");
    println!("The icons and models are Valve's and the device makers'; do not share this file.");
    Ok(())
}

/// `assets [--load] [--pack file]`: list the drivers, the status icon of each
/// kind of device and the render models; `--load` reads every model.
pub fn assets(args: &[String]) -> Result<(), String> {
    let pack_path = args
        .iter()
        .position(|a| a == "--pack")
        .and_then(|i| args.get(i + 1))
        .map(std::path::PathBuf::from)
        .or_else(|| args.iter().find(|a| a.ends_with(".ovxpack")).map(std::path::PathBuf::from));
    let install = match &pack_path {
        Some(p) => {
            let pack = openvrx_assets::ArtPack::open(p).map_err(|e| format!("cannot open {}: {e}", p.display()))?;
            println!("art pack: {} (built from {})", p.display(), pack.made_from());
            SteamVrInstall::from_pack(std::sync::Arc::new(pack)).with_live(SteamVrInstall::discover(None))
        }
        None => {
            let found = SteamVrInstall::discover(None);
            match &found.runtime {
                Some(rt) => println!("SteamVR runtime: {}", rt.display()),
                None => println!("SteamVR runtime: not found (devices are shown without icons and models)"),
            }
            found
        }
    };
    for s in &install.sources {
        println!("  from {s}");
    }
    // One model by the name a driver gives it, as a game would ask for it.
    if let Some(name) = args.iter().position(|a| a == "--model").and_then(|i| args.get(i + 1)) {
        let (folder, bare) = install.find_render_model(name).ok_or_else(|| format!("no render model is called {name}"))?;
        let model = install.files.model(&folder, &bare).map_err(|e| format!("{name} can't be loaded: {e}"))?;
        println!("{name}: {} in {} ({} triangles)", bare, folder.display(), model.triangle_count());
        return Ok(());
    }
    println!("\ndrivers ({}):", install.drivers.len());
    for d in &install.drivers {
        let mut keys: Vec<&str> = d.status_icons.keys().map(String::as_str).collect();
        keys.truncate(6);
        println!(
            "  {:<22} {:<8} {}{}",
            d.name,
            if d.builtin { "steamvr" } else { "external" },
            d.root.display(),
            if keys.is_empty() { String::new() } else { format!("\n  {:<31} icon keys: {}", "", keys.join(", ")) }
        );
        if let Some(e) = &d.resources_error {
            println!("  {:<31} driver.vrresources unreadable: {e}", "");
        }
    }
    println!("\nready icons per driver and kind:");
    let kinds = [
        IconKind::Headset,
        IconKind::LeftController,
        IconKind::RightController,
        IconKind::Tracker,
        IconKind::BaseStation,
    ];
    for d in install.drivers.iter().map(|d| Some(d.name.as_str())).chain([None]) {
        let mut line = format!("  {:<22}", d.unwrap_or("(generic)"));
        let mut any = false;
        for kind in kinds {
            let req = IconRequest { driver: d.map(str::to_owned), key: None, kind, state: IconState::Ready, named: Vec::new(), own: None };
            let cell = match install.find_icon(&req) {
                Some(src) if d.is_none() || src.origin != "steamvr" => {
                    any = true;
                    src.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
                }
                _ => "-".into(),
            };
            line.push_str(&format!(" {cell:<34}"));
        }
        if any {
            println!("{}", line.trim_end());
        }
    }
    let models = install.render_models();
    println!("\nrender models ({}):", models.len());
    let load = args.iter().any(|a| a == "--load");
    let mut failed = 0;
    for (source, name) in &models {
        if !load {
            println!("  {source:<18} {name}");
            continue;
        }
        let started = std::time::Instant::now();
        let qualified = if source == "steamvr" { name.clone() } else { format!("{{{source}}}{name}") };
        let Some((folder, bare)) = install.find_render_model(&qualified) else {
            println!("  {source:<18} {name:<40} not found");
            failed += 1;
            continue;
        };
        match install.files.model(&folder, &bare) {
            Ok(m) => {
                let tex: Vec<String> = m.textures.iter().map(|t| format!("{}x{}", t.image.width, t.image.height)).collect();
                println!(
                    "  {source:<18} {name:<40} {:>7} tris  {:>2} meshes  tex [{}]  {:>4} ms{}",
                    m.triangle_count(),
                    m.meshes.len(),
                    tex.join(" "),
                    started.elapsed().as_millis(),
                    if m.warnings.is_empty() { String::new() } else { format!("  ({} warnings: {})", m.warnings.len(), m.warnings[0]) }
                );
            }
            Err(e) => {
                println!("  {source:<18} {name:<40} FAILED: {e}");
                failed += 1;
            }
        }
    }
    if load {
        println!("\n{} of {} models loaded", models.len() - failed, models.len());
    }
    Ok(())
}
