//! Runs one SteamVR driver and prints what comes of it: devices, their
//! properties, poses and buttons, the headset's display, and the interfaces
//! the driver asked for in vain.
//!
//! ```text
//! cargo run -p openvrx-drivers --example run_driver -- <name> [seconds]
//!     [--folder <path>]       also look at the driver in this folder
//!     [--with <name>]         start this driver before
//!     [--times <number>]      stop it and start it again, so often in all
//!     [--set <section>/<key>=<value>]
//!     [--no-network]          keep drivers from waiting for connections
//!     [--vibrate]             pulse every motor once a second
//!     [--textures]            have a driver that shows pictures make textures
//!     [--ask <text>]          send every device a debug request
//!     [--properties]          print every property in the end
//!     [--quiet]               print only what the driver itself writes
//! ```
//!
//! Without a name it lists what is connected and which of the installed
//! drivers would run with it.  Everything it writes goes to `OPENVRX_HOME`, or
//! to a folder among the temporary files.  A crash is reported with the place
//! where it happened.

#[cfg_attr(not(windows), path = "crash_linux.rs")]
mod crash;
#[cfg_attr(not(windows), path = "network_linux.rs")]
mod network;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use openvrx_core::components::{Component, ComponentKind, HapticEvent};
use openvrx_core::display::{DistortionGrid, HeadsetDisplay, HeadsetOutput, SwapTextureDesc};
use openvrx_core::properties::{tag, PropertyValue};
use openvrx_core::registry::{DeviceEntry, DeviceObserver};
use openvrx_core::time::{SystemClock, TimeSource};
use openvrx_core::{Pose, Runtime};
use openvrx_drivers::{DriverHost, DriverState, HostEvent, HostOptions, SettingValue, Situation};
use openvrx_hardware::{HardwareError, HardwareWatcher, KnownDriver};

struct Arguments {
    name: Option<String>,
    seconds: f32,
    folders: Vec<PathBuf>,
    with: Vec<String>,
    times: u32,
    settings: Vec<(String, String, SettingValue)>,
    no_network: bool,
    vibrate: bool,
    textures: bool,
    ask: Option<String>,
    properties: bool,
    quiet: bool,
}

fn arguments() -> Result<Arguments, String> {
    let mut found = Arguments {
        name: None,
        seconds: 10.0,
        folders: Vec::new(),
        with: Vec::new(),
        times: 1,
        settings: Vec::new(),
        no_network: false,
        vibrate: false,
        textures: false,
        ask: None,
        properties: false,
        quiet: false,
    };
    let mut rest = std::env::args().skip(1);
    while let Some(argument) = rest.next() {
        let mut value = || rest.next().ok_or_else(|| format!("{argument} needs a value"));
        match argument.as_str() {
            "--folder" => found.folders.push(value()?.into()),
            "--with" => found.with.push(value()?),
            "--times" => found.times = value()?.parse().map_err(|_| "--times needs a whole number")?,
            "--set" => found.settings.push(setting(&value()?)?),
            "--no-network" => found.no_network = true,
            "--vibrate" => found.vibrate = true,
            "--textures" => found.textures = true,
            "--ask" => found.ask = Some(value()?),
            "--properties" => found.properties = true,
            "--quiet" => found.quiet = true,
            unknown if unknown.starts_with("--") => return Err(format!("there is no option {unknown}")),
            name if found.name.is_none() => found.name = Some(name.to_owned()),
            seconds => found.seconds = seconds.parse().map_err(|_| format!("`{seconds}` isn't a number of seconds"))?,
        }
    }
    Ok(found)
}

/// `section/key=value`; the value is true, false, a number or a text.
fn setting(text: &str) -> Result<(String, String, SettingValue), String> {
    let (path, value) = text.split_once('=').ok_or_else(|| format!("`{text}` has no value"))?;
    let (section, key) = path.split_once('/').ok_or_else(|| format!("`{path}` has no section"))?;
    let value = match (value.parse::<bool>(), value.parse::<i32>(), value.parse::<f32>()) {
        (Ok(flag), ..) => SettingValue::Bool(flag),
        (_, Ok(whole), _) => SettingValue::Int32(whole),
        (.., Ok(number)) => SettingValue::Float(number),
        _ => SettingValue::String(value.to_owned()),
    };
    Ok((section.to_owned(), key.to_owned(), value))
}

fn main() -> ExitCode {
    let arguments = match arguments() {
        Ok(arguments) => arguments,
        Err(problem) => {
            eprintln!("{problem}");
            return ExitCode::from(2);
        }
    };
    if std::env::var_os("OPENVRX_HOME").is_none() {
        // No other thread is running yet that could look at it.
        std::env::set_var("OPENVRX_HOME", std::env::temp_dir().join("openvrx-run-driver"));
    }
    openvrx_core::logging::init_tracing(if arguments.quiet { "openvrx_drivers::log=info,error" } else { "info,openvrx_drivers=debug" });
    crash::report_crashes();
    match run(&arguments) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: &Arguments) -> Result<bool, Box<dyn std::error::Error>> {
    if arguments.no_network {
        network::refuse()?;
    }
    let (sender, events) = mpsc::channel();
    let mut options = HostOptions { events: Some(sender), ..HostOptions::discover() };
    options.places.external.splice(0..0, arguments.folders.iter().cloned());
    println!("writing to {}", options.data_dir.display());
    let host = DriverHost::new(options)?;
    for (section, key, value) in &arguments.settings {
        host.set_setting(section, key, value.clone())?;
    }
    let Some(name) = &arguments.name else {
        list(&host)?;
        return Ok(true);
    };

    let runtime = Runtime::new();
    runtime.start()?;
    for other in &arguments.with {
        runtime.add_provider(host.provider(other)?);
    }
    let begin = Instant::now();
    for time in 1..=arguments.times {
        watch(arguments, name, &host, &runtime, &events, begin)?;
        if time < arguments.times {
            let ending = Instant::now();
            runtime.remove_provider(name);
            println!("\nstopped within {:.3} s, to start again\n", ending.elapsed().as_secs_f32());
        }
    }
    let ending = Instant::now();
    host.shutdown();
    println!("\nstopped within {:.3} s", ending.elapsed().as_secs_f32());
    let status = host.drivers().into_iter().find(|status| status.name.eq_ignore_ascii_case(name)).ok_or("the driver is gone from the list")?;
    println!("state: {:?}: {}", status.state, status.message);
    println!("built for: {}", status.interfaces.join(", "));
    println!("refused: {}", status.refused_interfaces.join(", "));
    Ok(status.state != DriverState::Failed)
}

/// Print what is connected, and what would run with it in which order.
fn list(host: &DriverHost) -> Result<(), HardwareError> {
    let known = host.installed().map(|driver| KnownDriver {
        name: driver.name.clone(),
        path: driver.root.clone(),
        hmd_presence: driver.manifest.hmd_presence.clone(),
        other_presence: driver.manifest.other_presence.clone(),
    });
    let report = HardwareWatcher::start(known.collect(), |_| {})?.report();
    for item in &report.items {
        println!("connected: {} ({:?}), panel {:?}", item.name, item.kind, item.panel);
    }
    for choice in host.choose(&Situation { hardware: report.items, ..Situation::default() }) {
        println!("{:<10} {:<24} {}", if choice.run { "runs" } else { "" }, choice.name, choice.reason);
    }
    Ok(())
}

/// Start the driver, and print what happens until the time is over.
fn watch(
    arguments: &Arguments,
    name: &str,
    host: &Arc<DriverHost>,
    runtime: &Runtime,
    events: &mpsc::Receiver<HostEvent>,
    begin: Instant,
) -> Result<(), Box<dyn std::error::Error>> {
    let provider = host.provider(name)?;
    let start = Instant::now();
    runtime.add_provider(Arc::clone(&provider));
    println!("[{:6.3}] start() returned after {:.3} s", begin.elapsed().as_secs_f32(), start.elapsed().as_secs_f32());

    let ages = Arc::new(Ages::default());
    runtime.registry().set_observer(Some(Arc::clone(&ages) as Arc<dyn DeviceObserver>));
    let mut watch = Watch { begin, devices: HashMap::new(), ages };
    let mut next_report = Instant::now();
    let mut asked = false;
    let end = start + Duration::from_secs_f32(arguments.seconds);
    let state = || host.drivers().into_iter().find(|status| status.name.eq_ignore_ascii_case(name));
    while Instant::now() < end {
        for event in events.try_iter() {
            match event {
                HostEvent::StateChanged { driver } => {
                    if let Some(status) = host.drivers().into_iter().find(|status| status.name == driver) {
                        println!("[{:6.3}] {driver}: {:?}: {}", begin.elapsed().as_secs_f32(), status.state, status.message);
                    }
                }
                other => println!("[{:6.3}] {other:?}", begin.elapsed().as_secs_f32()),
            }
        }
        if state().is_some_and(|status| status.state == DriverState::Failed) {
            break;
        }
        watch.look(runtime);
        if Instant::now() >= next_report {
            next_report += Duration::from_secs(1);
            watch.report(runtime);
            for device in runtime.registry().all() {
                if arguments.vibrate {
                    let pulse = HapticEvent { duration_secs: 0.1, frequency_hz: 150.0, amplitude: 0.5 };
                    if provider.trigger_haptic(device.id(), None, pulse) {
                        println!("         vibration sent to device {:?}", device.tracked_index());
                    }
                }
                if let Some(request) = arguments.ask.as_ref().filter(|_| !asked) {
                    println!("         {request:?} to device {:?}: {:?}", device.tracked_index(), host.debug_request(device.id(), request));
                }
            }
            asked = !runtime.registry().is_empty();
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    for device in runtime.registry().all() {
        println!("\n{}", describe(&device, arguments.properties));
        if let Some(display) = device.display().filter(|_| arguments.textures) {
            ask_for_textures(&*display);
        }
    }
    Ok(())
}

/// How far the moment a driver gives a pose is from when it hands the pose
/// over: the youngest and the oldest since the last report, in milliseconds.
/// Whoever predicts poses has to make up for that.
#[derive(Default)]
struct Ages {
    clock: SystemClock,
    spans: Mutex<HashMap<u32, [f32; 2]>>,
}

impl DeviceObserver for Ages {
    fn pose_published(&self, device: &DeviceEntry, pose: &Pose) {
        let Some(index) = device.tracked_index() else { return };
        let age = (self.clock.now().diff_secs(pose.timestamp) * 1000.0) as f32;
        let mut spans = self.spans.lock().unwrap_or_else(PoisonError::into_inner);
        let span = spans.entry(index).or_insert([age; 2]);
        *span = [span[0].min(age), span[1].max(age)];
    }

    fn component_updated(&self, _: &DeviceEntry, _: u32, _: &Component) {}
}

/// What was last seen of each device.
struct Watch {
    begin: Instant,
    devices: HashMap<u32, Seen>,
    ages: Arc<Ages>,
}

#[derive(Default)]
struct Seen {
    connected: bool,
    activated: bool,
    poses: u64,
    values: Vec<f32>,
    display: Option<String>,
}

impl Watch {
    /// Print what has changed.
    fn look(&mut self, runtime: &Runtime) {
        for device in runtime.registry().all() {
            let time = self.begin.elapsed().as_secs_f32();
            let Some(index) = device.tracked_index() else { continue };
            let seen = self.devices.entry(index).or_insert_with(|| {
                let descriptor = device.descriptor();
                println!("[{time:6.3}] device {index}: {:?} {}", descriptor.class, descriptor.serial);
                Seen::default()
            });
            let now = (device.connected(), device.activated());
            if now != (seen.connected, seen.activated) {
                println!("[{time:6.3}] device {index}: connected {}, activated {}", now.0, now.1);
                (seen.connected, seen.activated) = now;
            }
            let components = device.components().all();
            seen.values.resize(components.len(), 0.0);
            for (component, value) in components.iter().zip(&mut seen.values) {
                let step = if component.kind == ComponentKind::Boolean { 0.5 } else { 0.25 };
                if (component.value() - *value).abs() >= step {
                    *value = component.value();
                    println!("[{time:6.3}] device {index}: {} = {value:.2}", component.path);
                }
            }
            let display = device.display().map(|display| describe_display(&*display));
            if display != seen.display {
                println!("[{time:6.3}] device {index}: display\n{}", display.as_deref().unwrap_or("  none"));
                seen.display = display;
            }
        }
    }

    /// Print where everything is.
    fn report(&mut self, runtime: &Runtime) {
        for device in runtime.registry().all() {
            let Some(seen) = device.tracked_index().and_then(|index| self.devices.get_mut(&index)) else { continue };
            let pose = device.pose();
            let updates = device.pose_updates();
            let [x, y, z] = pose.position.to_array();
            let [qx, qy, qz, qw] = pose.orientation.to_array();
            let index = device.tracked_index().unwrap_or(u32::MAX);
            let span = self.ages.spans.lock().unwrap_or_else(PoisonError::into_inner).remove(&index);
            let ages = span.map_or(String::new(), |[least, most]| format!(", {least:.2} to {most:.2} ms old"));
            println!(
                "[{:6.3}] device {:2}: {:?} at {x:7.3} {y:7.3} {z:7.3}, turned {qw:6.3} {qx:6.3} {qy:6.3} {qz:6.3}, {} new poses{ages}",
                self.begin.elapsed().as_secs_f32(),
                index,
                pose.result,
                updates - seen.poses,
            );
            seen.poses = updates;
        }
    }
}

/// Have a driver that shows pictures itself make textures for both eyes, as
/// the compositor does.
fn ask_for_textures(display: &dyn HeadsetDisplay) {
    let HeadsetOutput::DriverDirect(direct) = display.output() else {
        println!("  the driver has no textures to give");
        return;
    };
    let [width, height] = display.geometry().recommended_size;
    // `DXGI_FORMAT_R8G8B8A8_UNORM_SRGB`
    let desc = SwapTextureDesc { width, height, format: 29, sample_count: 1 };
    let process = std::process::id();
    let sets = [0, 1].map(|_| direct.create_textures(process, desc));
    println!("  textures of {width}x{height}: {sets:x?}");
    if let [Some(left), Some(right)] = sets {
        println!("  the next ones: {:?}", direct.next_texture([left.handles[0], right.handles[0]]));
        direct.destroy_textures(left.handles[0]);
    }
    direct.destroy_all_textures(process);
    println!("  its frame timing: {:?}", direct.frame_timing());
}

/// What the lens correction does, in words: how far it moves points of the
/// picture, as a part of the picture's size, and how much of the panel shows
/// nothing because the picture ends before.
fn correction(grid: &DistortionGrid) -> String {
    const STEPS: usize = 64;
    let (mut most, mut inside) = (0.0f32, 0);
    for step in 0..STEPS * STEPS {
        let place = [step % STEPS, step / STEPS].map(|at| (at as f32 + 0.5) / STEPS as f32);
        let point = grid.at(place);
        // Beyond the picture's edge a driver may say anything.
        if point.green.iter().all(|at| (0.0..=1.0).contains(at)) {
            let colors = [point.red, point.green, point.blue];
            let moved = colors.iter().flat_map(|color| [color[0] - place[0], color[1] - place[1]]);
            most = moved.fold(most, |most, by| most.max(by.abs()));
            inside += 1;
        }
    }
    let black = 100.0 * (1.0 - inside as f32 / (STEPS * STEPS) as f32);
    format!("the lens correction moves points by up to {most:.3} and leaves {black:.0} % of the panel black")
}

fn describe_display(display: &dyn HeadsetDisplay) -> String {
    let geometry = display.geometry();
    let output = match display.output() {
        HeadsetOutput::Display => "a panel that OpenVRX draws on",
        HeadsetOutput::DriverDirect(_) => "the driver shows both eyes' images itself",
        HeadsetOutput::Virtual(_) => "the driver shows the finished image itself",
    };
    let window = geometry.window;
    let mut text = format!(
        "  {output}\n  window {}x{} at {},{}; on the desktop: {}; real: {}; {} Hz; {:.4} s to the photons; EDID {:?}\n  to draw {}x{}; IPD {:.4} m",
        window.width,
        window.height,
        window.x,
        window.y,
        geometry.on_desktop,
        geometry.real,
        geometry.refresh_hz,
        geometry.vsync_to_photons_secs,
        geometry.edid,
        geometry.recommended_size[0],
        geometry.recommended_size[1],
        geometry.ipd(),
    );
    for (name, eye) in ["left", "right"].iter().zip(&geometry.eyes) {
        let part = eye.viewport;
        let _ = write!(
            text,
            "\n  {name}: {}x{} at {},{}; sees {:.3?}; at {:.4?}; {}; {} hidden triangles",
            part.width,
            part.height,
            part.x,
            part.y,
            eye.fov.to_openvr_raw(),
            eye.eye_to_head.map(|row| row[3]),
            correction(&eye.distortion),
            eye.hidden_area.len() / 3,
        );
    }
    text
}

/// Everything about a device.  Writing to a string can't fail.
fn describe(device: &DeviceEntry, properties: bool) -> String {
    let descriptor = device.descriptor();
    let mut text = format!(
        "device {:?}: {:?} {} ({} {}), {} poses, battery {:?}\n  interfaces: {}\n  looks like {:?}",
        device.tracked_index(),
        descriptor.class,
        descriptor.serial,
        descriptor.manufacturer,
        descriptor.model,
        device.pose_updates(),
        device.battery(),
        descriptor.interfaces.join(", "),
        descriptor.appearance,
    );
    for component in device.components().all() {
        let _ = write!(text, "\n  {:?} {} = {}", component.kind, component.path, component.value());
        if let Some(offset) = component.offset() {
            let _ = write!(text, ", at {:.3?} turned {:.3?}", offset.position, offset.rotation);
        }
        if component.skeleton().is_some() {
            text.push_str(", with bones");
        }
    }
    if properties {
        let mut all: Vec<_> = device.properties().iter().map(|(id, value)| (id, show(value))).collect();
        all.sort();
        for (id, value) in all {
            let _ = write!(text, "\n  {id} = {value}");
        }
    }
    text
}

fn show(value: &PropertyValue) -> String {
    let shown = match value.tag {
        tag::FLOAT => value.as_float().map(|v| v.to_string()),
        tag::INT32 => value.as_int32().map(|v| v.to_string()),
        tag::UINT64 => value.as_uint64().map(|v| format!("{v:#x}")),
        tag::BOOL => value.as_bool().map(|v| v.to_string()),
        tag::STRING => value.as_str().map(|v| format!("{v:?}")),
        _ => None,
    };
    shown.unwrap_or_else(|| format!("{} bytes of type {}", value.data.len(), value.tag))
}
