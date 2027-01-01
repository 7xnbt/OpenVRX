//! The side of a test that has the runtime.
//!
//! It starts the program, does what the program asks for ([`crate::world`])
//! and looks at how it ended.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glam::{Quat, Vec2, Vec3};
use openvrx_client::identity::AppIdentity;
use openvrx_client::{ClientError, ConnectOptions, Overlay, RuntimeLink};
use openvrx_compositor::api::CompositorApi;
use openvrx_compositor::headless::Tickets;
use openvrx_core::components::BoneTransform;
use openvrx_core::device::Handedness;
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::registry::DeviceEntry;
use openvrx_ipc::protocol::{ClientKind, INSTANCE_VARIABLE};
use openvrx_ipc::session::{AppApi, AppKind, AppRequest, OverlayPurpose};
use openvrx_ipc::shared::{component_bit, ImageRef};
use openvrx_openxr::manifest;
use openvrx_room_setup::SeatedOrigin;
use openvrx_sessions::testing::{wait_until, NoRuntime, TestOptions, TestRuntime};
use serde_json::{json, Value};
#[cfg(windows)]
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

use crate::devices::Devices;
use crate::world::{World, MARK};

/// Names the scene a process is the program of.
const SCENE: &str = "OPENVRX_TEST_SCENE";
/// Set in a test process that will die, see [`Setup::mortal`].
const MORTAL: &str = "OPENVRX_TEST_MORTAL";
/// What a program writes at its end when nobody can be told any more.
const LAST_WORDS: &str = "the program has reached its end alone";
/// Path of the OpenXR loader; see the crate's documentation.
pub const LOADER: &str = "OPENVRX_TEST_OPENXR_LOADER";
/// Folder of the API layers; see the crate's documentation.
const LAYERS: &str = "OPENVRX_TEST_OPENXR_LAYERS";
/// Show everything the program writes.
const VERBOSE: &str = "OPENVRX_TEST_VERBOSE";
/// Key of the settings for the program.
const APP_KEY: &str = "test.openxr";
/// A program that takes longer hangs.
const TIMEOUT: Duration = Duration::from_secs(60);

/// What a test wants to be different from usual.
#[derive(Default)]
pub struct Setup {
    /// The headset and the settings.
    pub runtime: TestOptions,
    /// The program breaks rules on purpose, so Khronos' validation layer
    /// must not stop it.
    pub careless: bool,
    /// The program ends without saying goodbye.
    pub walks_out: bool,
    /// The validation layer has to find something: the scene is about
    /// whether it looks at all.
    pub complaints: bool,
    /// The runtime dies on the way, with the process that it is in.  The
    /// program has to end with that: see [`World::kill_runtime`].
    pub mortal: bool,
}

/// Run a program against a runtime.  `program` runs in another process.
///
/// Fails when the program does, and when the validation layer saw it or the
/// runtime do something wrong.
pub fn play<F: Fn(&World)>(setup: Setup, program: F) {
    let name = name_of(&program);
    if let Some(scene) = std::env::var_os(SCENE) {
        assert_eq!(scene, name.as_str(), "the process was started for another scene");
        let world = World;
        program(&world);
        if setup.mortal {
            eprintln!("{LAST_WORDS}");
        } else {
            world.done();
        }
        return;
    }
    if setup.mortal && std::env::var_os(MORTAL).is_none() {
        return outlive(&name);
    }
    let folder = new_folder(std::process::id());
    // First the runtime: it decides under which name programs find it.  A
    // program without that name would find the runtime the user runs.
    let mut host = Host::new(setup.runtime);
    let mut child = start(&name, &folder, setup.careless);
    let report = host.serve(&mut child);
    let mut written = read_all(&folder);
    if home_for(&folder) != folder {
        written.extend(read_all(&home_for(&folder)));
    }
    let complaints: Vec<_> = written.iter().flat_map(|(_, text)| complaints(text)).collect();
    if std::env::var_os(VERBOSE).is_some() || !report.well || complaints.is_empty() == setup.complaints {
        eprintln!("--- {name}: the program wrote\n{}", report.output);
        for (path, text) in &written {
            eprintln!("--- {}\n{text}", path.display());
        }
    }
    assert!(report.well || (setup.walks_out && report.walked_out), "the program of {name} failed, see above ({})", report.end);
    assert!(setup.complaints || complaints.is_empty(), "the validation layer complains:\n{}", complaints.join("\n"));
    assert!(!setup.complaints || !complaints.is_empty() || !has_layers(), "the validation layer saw nothing");
    drop(host);
    // Only tidying up; the next `cargo clean` gets what is left.
    let _ = std::fs::remove_dir_all(&folder);
}

/// Play a scene in which the process with the runtime dies: in one more
/// process, whose end and that of its program are seen from here.
fn outlive(name: &str) {
    let mut command = Command::new(std::env::current_exe().expect("the path of this program"));
    command.args([name, "--exact", "--nocapture", "--test-threads=1"]).env(MORTAL, "1");
    // On Linux it makes a folder of its own, and doesn't disturb the runtimes of
    // the other tests in this process.
    if cfg!(not(windows)) {
        command.env_remove("OPENVRX_HOME");
    }
    let child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().expect("the process starts");
    let (process, folder) = (child.id(), folder_of(child.id(), 0));
    // The program writes its errors to the same pipe, so this returns when
    // both of them have ended.
    let output = child.wait_with_output().expect("what it wrote");
    let errors = String::from_utf8_lossy(&output.stderr);
    let written = read_all(&folder);
    let complaints: Vec<_> = written.iter().flat_map(|(_, text)| complaints(text)).collect();
    let well = errors.contains(LAST_WORDS) && !errors.contains("panicked");
    if std::env::var_os(VERBOSE).is_some() || !well || !complaints.is_empty() {
        eprintln!("--- {name}: the program wrote\n{errors}");
        for (path, text) in &written {
            eprintln!("--- {}\n{text}", path.display());
        }
    }
    if cfg!(not(windows)) {
        // The runtime's folder, which nobody was left to remove.
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("openvrx-test-{process}")));
    }
    assert!(well, "the program of {name} failed, see above");
    assert!(complaints.is_empty(), "the validation layer complains:\n{}", complaints.join("\n"));
    // Only tidying up; the next `cargo clean` gets what is left.
    let _ = std::fs::remove_dir_all(&folder);
}

/// The path of the test that a closure is in, as the test harness names it.
fn name_of<F>(_: &F) -> String {
    let whole = std::any::type_name::<F>();
    let inside = whole.split_once("::").map_or(whole, |(_, rest)| rest);
    inside.split("::{{closure}}").next().unwrap_or(inside).to_owned()
}

/// The folder for the files of the program number `number` of a process.
fn folder_of(process: u32, number: u32) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("program-{process}-{number}"))
}

/// A new folder for the program's files.
fn new_folder(process: u32) -> PathBuf {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let folder = folder_of(process, NUMBER.fetch_add(1, Ordering::Relaxed));
    std::fs::create_dir_all(&folder).expect("a folder for the program's files");
    folder
}

/// The library that was built for this test.
pub fn library() -> PathBuf {
    let here = std::env::current_exe().expect("the path of this program");
    let folder = here.parent().expect("it is in a folder");
    let found = [folder, folder.parent().unwrap_or(folder)].map(|f| f.join(manifest::LIBRARY_NAME));
    found.into_iter().find(|path| path.is_file()).unwrap_or_else(|| panic!("{} isn't next to the test", manifest::LIBRARY_NAME))
}

/// Start this program again, as the program of a scene.
fn start(name: &str, folder: &Path, careless: bool) -> Child {
    let manifest_path = folder.join(manifest::FILE_NAME);
    std::fs::write(&manifest_path, manifest::text(&library().to_string_lossy())).expect("the manifest");
    let instance = std::env::var(INSTANCE_VARIABLE).expect("the test runtime has a name of its own");
    assert!(instance.starts_with("test-"), "{instance} isn't a test's runtime");
    let mut command = Command::new(std::env::current_exe().expect("the path of this program"));
    command
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(SCENE, name)
        .env(INSTANCE_VARIABLE, instance)
        .env("OPENVRX_HOME", home_for(folder))
        .env("OPENVRX_APP_KEY", APP_KEY)
        .env("OPENVRX_APP_LOG", "debug")
        .env("XR_RUNTIME_JSON", &manifest_path)
        // A layer that Virtual Desktop installs for every program.
        .env("DISABLE_XR_APILAYER_VIRTUALDESKTOP_OCULUS_COMPATIBILITY", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // Who outlives this process needs somebody else who listens.
        .stderr(if std::env::var_os(MORTAL).is_some() { Stdio::inherit() } else { Stdio::piped() });
    match (std::env::var_os(LOADER), std::env::var_os(LAYERS)) {
        (None, _) => eprintln!("without {LOADER} the program talks to the library directly"),
        (Some(_), Some(layers)) if !careless => {
            command
                .env("XR_API_LAYER_PATH", layers)
                .env("XR_ENABLE_API_LAYERS", "XR_APILAYER_LUNARG_core_validation")
                .env("XR_CORE_VALIDATION_EXPORT_TYPE", "text")
                .env("XR_CORE_VALIDATION_FILE_NAME", folder.join("validation.txt"));
        }
        (Some(_), None) if !careless => eprintln!("without {LAYERS} nobody else checks the program"),
        _ => {}
    }
    command.spawn().expect("the program starts")
}

/// The folder for the program's logs.  Linux has the way to the runtime there
/// as well, so programs need the one of the test's runtime.
fn home_for(folder: &Path) -> PathBuf {
    if cfg!(windows) {
        return folder.to_owned();
    }
    std::env::var_os("OPENVRX_HOME").expect("the test runtime has a folder").into()
}

/// Whether the validation layer is there.
fn has_layers() -> bool {
    std::env::var_os(LOADER).is_some() && std::env::var_os(LAYERS).is_some()
}

/// Every text file of a program.
fn read_all(folder: &Path) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|end| end == "log" || end == "txt") {
                let text = std::fs::read(&path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
                files.push((path, text));
            }
        }
    }
    files
}

/// What the validation layer didn't like.
fn complaints(text: &str) -> Vec<String> {
    text.lines().filter(|line| line.contains("VALID_ERROR") || line.contains("VALID_WARNING")).map(str::to_owned).collect()
}

/// How a program ended.
struct Report {
    /// Everything it wrote except its wishes.
    output: String,
    /// It reached its end, and nothing failed.
    well: bool,
    /// It left without reaching the end, but nothing failed either.
    walked_out: bool,
    /// How it ended, in words.
    end: String,
}

/// What opens the dashboard: the test runtime has none of its own.
struct Dashboard {
    overlay: Overlay,
}

/// The runtime and what belongs to it.
struct Host {
    options: TestOptions,
    test: Option<TestRuntime>,
    /// What it has besides the headset and two Index controllers.
    devices: Arc<Devices>,
    /// Between two runtimes: keeps other tests from starting theirs.
    none: Option<NoRuntime>,
    dashboard: Option<Dashboard>,
}

impl Host {
    fn new(options: TestOptions) -> Self {
        let mut host = Self { options, test: None, devices: Arc::default(), none: None, dashboard: None };
        host.start();
        host
    }

    /// Start a runtime.
    fn start(&mut self) {
        // Nobody can start one while this is there.
        self.none = None;
        let test = TestRuntime::with(self.options.clone());
        self.devices = Arc::default();
        test.runtime.add_provider(Arc::clone(&self.devices) as _);
        self.test = Some(test);
    }

    /// Do what the program asks until it ends.
    fn serve(&mut self, child: &mut Child) -> Report {
        let mut wishes = child.stdin.take().expect("its input");
        let output = BufReader::new(child.stdout.take().expect("its output"));
        let errors = child.stderr.take().map(BufReader::new);
        let collected = Arc::new(Mutex::new(String::new()));
        let write = |line: &str| {
            let mut all = collected.lock().unwrap();
            all.push_str(line);
            all.push('\n');
        };
        let (mut done, start) = (false, Instant::now());
        let ended = AtomicU32::new(0);
        let child = Mutex::new(child);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // A read that fails is the end as well.
                for line in errors.into_iter().flat_map(|errors| errors.split(b'\n')).map_while(Result::ok) {
                    write(String::from_utf8_lossy(&line).trim_end());
                }
            });
            scope.spawn(|| {
                while ended.load(Ordering::Acquire) == 0 {
                    if start.elapsed() > TIMEOUT {
                        write("the test: this takes too long; the program is stopped");
                        // It may just have ended by itself.
                        let _ = child.lock().unwrap().kill();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            for line in output.split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line).into_owned();
                let Some((_, wish)) = line.split_once(MARK) else {
                    write(line.trim_end());
                    continue;
                };
                let wish: Value = serde_json::from_str(wish).expect("a wish is written as JSON");
                done |= wish["do"] == "done" || wish["do"] == "skip";
                let answer = self.grant(&wish).unwrap_or_else(|error| json!({ "error": error }));
                // The program may have ended without waiting for the answer.
                let _ = writeln!(wishes, "{answer}").and_then(|()| wishes.flush());
            }
            ended.store(1, Ordering::Release);
        });
        let status = child.into_inner().unwrap().wait().expect("how the program ended");
        let output = std::mem::take(&mut *collected.lock().unwrap());
        Report { output, well: done && status.success(), walked_out: !done && status.success(), end: format!("{status}, reached its end: {done}") }
    }

    fn test(&self) -> Result<&TestRuntime, String> {
        self.test.as_ref().ok_or_else(|| "there is no runtime at the moment".into())
    }

    /// The device a wish is about, and the number of the component it names.
    fn device(&self, wish: &Value) -> Result<(Arc<DeviceEntry>, u32), String> {
        let index = wish["device"].as_u64().ok_or("no device")? as u32;
        let device = self.test()?.runtime.registry().get_by_index(index).ok_or_else(|| format!("there is no device {index}"))?;
        let path = wish["path"].as_str().unwrap_or_default();
        let component = device.components().all().iter().position(|component| component.path == path);
        if component.is_none() && !path.is_empty() {
            return Err(format!("the device {index} has no {path}"));
        }
        Ok((device, component.unwrap_or_default() as u32))
    }

    /// Do one thing for the program.
    fn grant(&mut self, wish: &Value) -> Result<Value, String> {
        let number = |name: &str| wish[name].as_f64().ok_or_else(|| format!("{name} is missing in {wish}"));
        let numbers = |name: &str| -> Result<Vec<f32>, String> {
            let list = wish[name].as_array().ok_or_else(|| format!("{name} is missing in {wish}"))?;
            Ok(list.iter().map(|v| v.as_f64().unwrap_or(f64::NAN) as f32).collect())
        };
        let bone = |numbers: &[f32]| -> Result<BoneTransform, String> {
            let [x, y, z, rotation @ ..] = numbers else { return Err("a bone has seven numbers".into()) };
            Ok(BoneTransform { position: [*x, *y, *z], rotation: rotation.try_into().map_err(|_| "a bone has seven numbers")? })
        };
        let yes = |name: &str| wish[name] == true;
        match wish["do"].as_str().unwrap_or_default() {
            "done" => {}
            "skip" => eprintln!("skipped: {}", wish["reason"].as_str().unwrap_or_default()),
            "adapter" => return Ok(json!({ "luid": self.test()?.compositor.adapter_luid() })),
            "input" => {
                let (device, component) = self.device(wish)?;
                device.set_component(component, number("value")? as f32, self.test()?.runtime.now());
            }
            "offset" => {
                let (device, component) = self.device(wish)?;
                device.set_component_offset(component, bone(&numbers("offset")?)?, self.test()?.runtime.now());
            }
            "bones" => {
                let (device, component) = self.device(wish)?;
                let bones = numbers("bones")?.chunks(7).map(bone).collect::<Result<Vec<_>, _>>()?;
                device.set_skeleton(component, yes("with_controller"), &bones, self.test()?.runtime.now());
            }
            "add" => {
                let text = |name: &str| wish[name].as_str().unwrap_or_default();
                let hand = match text("hand") {
                    "left" => Some(Handedness::Left),
                    "right" => Some(Handedness::Right),
                    _ => None,
                };
                return Ok(json!({ "index": self.devices.add(text("kind"), text("serial"), hand, yes("skeleton"))? }));
            }
            "pose" => {
                let vector = |name| numbers(name).map(|v| Vec3::from_slice(&v));
                let pose = Pose {
                    position: vector("position")?,
                    orientation: Quat::from_slice(&numbers("rotation")?),
                    linear_velocity: vector("velocity")?,
                    angular_velocity: vector("spin")?,
                    result: if yes("lost") { TrackingResult::Lost } else { TrackingResult::Valid },
                    timestamp: self.test()?.runtime.now(),
                    ..Pose::identity_valid()
                };
                self.device(wish)?.0.publish_pose(pose, pose.timestamp, self.test()?.runtime.events());
            }
            "connect" => {
                let runtime = &self.test()?.runtime;
                self.device(wish)?.0.set_connected(yes("connected"), runtime.now(), runtime.events());
                // Programs see it when the runtime has looked once more.
                let seen = runtime.tick_count() + 2;
                wait_until("the runtime looks", || runtime.tick_count() >= seen);
            }
            "worn" => self.devices.set_worn(&self.device(wish)?.0, yes("worn"))?,
            "hide" => {
                let hidden: Vec<[f32; 2]> = numbers("points")?.chunks_exact(2).map(|point| [point[0], point[1]]).collect();
                self.test()?.display().change(|geometry| {
                    geometry.eyes.iter_mut().for_each(|eye| eye.hidden_area.clone_from(&hidden));
                });
            }
            "dashboard" => {
                self.dashboard.get_or_insert_with(Dashboard::start);
                self.test()?.manager.show_dashboard(yes("visible"))?;
            }
            "take" => {
                let device = self.device(wish)?.0;
                let all = device.components().all();
                let mut components = 0;
                for path in wish["paths"].as_array().ok_or("paths are missing")? {
                    let index = all.iter().position(|component| *path == component.path).ok_or_else(|| format!("there is no {path}"))?;
                    components |= component_bit(index);
                }
                let taken = vec![(device.tracked_index().ok_or("the device is gone")?, components)];
                let dashboard = self.dashboard.get_or_insert_with(Dashboard::start);
                dashboard.overlay.session().link().tell(AppRequest::TakeInputs { taken }).map_err(|error| error.to_string())?;
            }
            "end_dashboard" => {
                self.dashboard = None;
                let devices = &self.test()?.manager.publisher().block().devices;
                wait_until("everything is given back", || devices.iter().all(|device| device.taken.load(Ordering::Acquire) == 0));
            }
            "quit" => {
                let test = self.test()?;
                let session = newest_session(test)?;
                test.manager.quit_session(session)?;
            }
            "limits" => {
                let mut config = self.options.config.clone();
                let profile = config.applications.entry(APP_KEY.into()).or_default();
                profile.world_scale = Some(number("world_scale")? as f32);
                profile.field_of_view = Some(number("field_of_view")? as f32);
                profile.render_scale = Some(number("render_scale")? as f32);
                profile.frame_rate_cap = Some(number("frame_rate_cap")? as f32);
                self.test()?.manager.set_config(&config);
            }
            "room" => {
                let test = self.test()?;
                let mut room = test.room();
                room.play_area_center = Vec3::from_slice(&numbers("center")?);
                room.play_area_yaw = number("yaw")? as f32;
                room.play_area_size = Vec2::from_slice(&numbers("size")?);
                room.floor_height = Some(number("floor")? as f32);
                room.seated_origin = Some(SeatedOrigin { position: Vec3::from_slice(&numbers("seat")?), yaw: number("seat_yaw")? as f32 });
                test.set_room(room);
            }
            "tickets" => {
                let tickets = match wish["how"].as_str() {
                    Some("steady") => Tickets::Steady,
                    Some("hurried") => Tickets::Hurried,
                    Some("missing") => Tickets::Missing,
                    how => return Err(format!("no tickets are like {how:?}")),
                };
                self.test()?.compositor.set_tickets(tickets);
            }
            "refresh_rate" => {
                let refresh_hz = number("hz")? as f32;
                self.test()?.display().change(|geometry| geometry.refresh_hz = refresh_hz);
            }
            "end" => {
                self.dashboard = None;
                let test = self.test.take().ok_or("the runtime has ended already")?;
                self.none = Some(test.end());
            }
            "die" => {
                assert!(std::env::var_os(MORTAL).is_some(), "this scene isn't mortal");
                return Err(format!("the process lives on: {:?}", die()));
            }
            "start" => self.start(),
            "vibrations" => {
                let test = self.test()?;
                let all = test.vibrations().into_iter().chain(self.devices.vibrations()).map(|v| {
                    let device = test.runtime.registry().get_by_index(v.device);
                    let path = v.component.and_then(|c| Some(device?.components().get(c)?.path.clone()));
                    json!({
                        "device": v.device, "path": path, "seconds": v.event.duration_secs, "hz": v.event.frequency_hz,
                        "strength": v.event.amplitude,
                    })
                });
                return Ok(json!({ "vibrations": all.collect::<Vec<_>>() }));
            }
            "frame" => return self.frame(wish["time"].as_u64().ok_or("no time")?),
            "newest" => {
                let test = self.test()?;
                let frame = newest_session(test).ok().and_then(|session| test.compositor.last_frame(session));
                return Ok(json!({ "frame": frame.map(|frame| hex(crate::world::bytes_of(&frame))) }));
            }
            "pixel" => {
                let test = self.test()?;
                let [swapchain, image, slice, x, y] = ["swapchain", "image", "slice", "x", "y"].map(|name| number(name).map(|n| n as u32));
                let image = ImageRef { swapchain: swapchain?, image: image?, slice: slice?, reserved: 0 };
                return Ok(json!({ "bytes": test.compositor.read_pixel(newest_session(test)?, image, x?, y?) }));
            }
            "sessions" => {
                let sessions = self.test()?.manager.sessions();
                let sessions = sessions.iter().map(|s| json!({ "name": s.name, "key": s.app_key, "state": format!("{:?}", s.state) }));
                return Ok(json!({ "sessions": sessions.collect::<Vec<_>>() }));
            }
            other => return Err(format!("nobody knows how to do {other:?}")),
        }
        Ok(json!({}))
    }

    /// The frame that was drawn for a moment, once it has arrived.
    fn frame(&self, display_time_ns: u64) -> Result<Value, String> {
        let test = self.test()?;
        let session = newest_session(test)?;
        let mut frame = None;
        wait_until("the program's frame arrives", || {
            frame = test.compositor.last_frame(session).filter(|frame| frame.display_time_ns == display_time_ns);
            frame.is_some()
        });
        let frame = frame.ok_or("no frame")?;
        Ok(json!({ "frame": hex(crate::world::bytes_of(&frame)) }))
    }
}

/// End this process, as the task manager does it.
#[cfg(windows)]
fn die() -> windows::core::Result<()> {
    // SAFETY: that is what is wanted.
    unsafe { TerminateProcess(GetCurrentProcess(), 1) }
}

/// End this process, as `kill -9` does it.
#[cfg(not(windows))]
fn die() -> std::io::Error {
    // SAFETY: that is what is wanted.
    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    std::io::Error::last_os_error()
}

/// The program's session.  A moment after it opened a second one the first
/// may still be there.
fn newest_session(test: &TestRuntime) -> Result<u32, String> {
    let sessions = test.manager.sessions();
    let own = sessions.iter().filter(|s| s.app_key == APP_KEY).map(|s| s.session);
    own.max().ok_or_else(|| "the program has no session".into())
}

impl Dashboard {
    fn start() -> Self {
        let identity = AppIdentity { app_key: "dashboard".into(), name: "dashboard".into(), ..AppIdentity::current() };
        let mut options = ConnectOptions::application(identity, false);
        options.client = ClientKind::ControlPanel;
        let deadline = Instant::now() + Duration::from_secs(5);
        let link = loop {
            match RuntimeLink::connect(&options) {
                Err(ClientError::NotRunning) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                other => break other.expect("a connection"),
            }
        };
        let session = link.open_session(AppApi::OpenXr, AppKind::Overlay, None).expect("a session for the dashboard");
        Self { overlay: session.create_overlay("test.dashboard", "Dashboard", OverlayPurpose::Dashboard).expect("the dashboard") }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
