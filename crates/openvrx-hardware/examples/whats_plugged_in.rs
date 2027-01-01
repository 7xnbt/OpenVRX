//! Print the VR hardware that is plugged into this PC, then what changes.
//!
//! ```text
//! cargo run -p openvrx-hardware --example whats_plugged_in -- [seconds to watch]
//! ```
//!
//! What the watcher does, and how long it takes, goes to the error output.
//!
//! The keys, and on Linux the list of displays, contain the serial numbers of the devices. Mind that before you
//! show the output to others.

use std::error::Error;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use openvrx_assets::{json, SteamVrInstall};
use openvrx_core::hardware::{DriverMatch, HardwareItem};
use openvrx_hardware::{explain, HardwareWatcher, KnownDriver};

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_writer(std::io::stderr).init();
    let seconds = std::env::args().nth(1).map_or(Ok(10), |text| text.parse())?;

    let drivers = installed_drivers();
    println!("SteamVR drivers on this PC: {}", drivers.iter().map(|driver| driver.name.as_str()).collect::<Vec<_>>().join(", "));

    let (tell, changes) = mpsc::channel();
    let start = Instant::now();
    let watcher = HardwareWatcher::start(drivers, move |change| {
        // An error means that this program is ending.
        let _ = tell.send(change.clone());
    })?;
    let report = watcher.report();
    println!("The first look took {} ms and found {} things.", start.elapsed().as_millis(), report.items.len());
    report.items.iter().for_each(print);
    #[cfg(not(windows))]
    print_connectors(&report)?;

    // The first look is told as a change too. It's printed already.
    changes.recv()?;
    println!("\nWatching for {seconds} s. Plug something in or out.");
    let end = Instant::now() + Duration::from_secs(seconds);
    while let Ok(change) = changes.recv_timeout(end.saturating_duration_since(Instant::now())) {
        println!("\nChange {} after {:.1} s:", change.report.generation, start.elapsed().as_secs_f32());
        change.vanished.iter().for_each(|item| println!("- {} ({}) is gone", item.name, item.key));
        change.appeared.iter().for_each(|item| println!("+ {} ({}) is here", item.name, item.key));
        change.report.headsets().for_each(print);
    }
    Ok(())
}

fn print(item: &HardwareItem) {
    let usb: Vec<String> = item.usb.iter().map(ToString::to_string).collect();
    let driver = match &item.driver {
        DriverMatch::Installed { name, path } => format!("{name} in {path}"),
        DriverMatch::Missing { name, .. } => format!("{name}, which is missing"),
        DriverMatch::Unknown => "unknown".to_owned(),
    };
    let explanation = explain(item);
    println!("\n{:?}: {} by {}", item.kind, item.name, if item.vendor.is_empty() { "an unknown maker" } else { &item.vendor });
    println!("  key     {}", item.key);
    println!("  usb     {}", usb.join(" "));
    println!("  display {:?}", item.panel);
    println!("  driver  {driver}");
    println!("  {}: {}", if explanation.ready { "ready" } else { "not ready" }, explanation.text);
    if let Some(advice) = explanation.advice {
        println!("  advice: {advice}");
    }
}

/// What is at the graphics cards, and where each headset's display is.
#[cfg(not(windows))]
fn print_connectors(report: &openvrx_core::hardware::HardwareReport) -> std::io::Result<()> {
    let connectors = openvrx_hardware::connectors()?;
    println!("\nDisplays at the graphics cards: {}", connectors.len());
    connectors.iter().for_each(|connector| println!("{connector:#?}"));
    for headset in report.headsets() {
        match openvrx_hardware::connector_of(headset) {
            Ok(connector) => println!("The display of the {} is at {} of {}.", headset.name, connector.name, connector.card.name),
            Err(error) => println!("The {} has no connector: {error}.", headset.name),
        }
    }
    Ok(())
}

/// SteamVR's drivers and the ones that other programs have registered with it.
fn installed_drivers() -> Vec<KnownDriver> {
    let mut drivers = Vec::new();
    for driver in SteamVrInstall::discover(None).drivers {
        let manifest = match json::read(&driver.root.join("driver.vrdrivermanifest")) {
            Ok(manifest) => manifest,
            Err(error) => {
                eprintln!("the driver {} is left out: {error}", driver.name);
                continue;
            }
        };
        let list = |key: &str| -> Vec<String> {
            let patterns = manifest.get(key).and_then(|value| value.as_array()).into_iter().flatten();
            patterns.filter_map(|pattern| pattern.as_str()).map(str::to_owned).collect()
        };
        drivers.push(KnownDriver {
            name: driver.name,
            path: driver.root,
            hmd_presence: list("hmd_presence"),
            other_presence: list("other_presence"),
        });
    }
    drivers
}
