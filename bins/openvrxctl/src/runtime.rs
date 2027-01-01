//! Commands that ask the runtime.

use std::time::Duration;

use openvrx_core::hardware::{DriverMatch, PanelState};
use openvrx_ipc::status::RefreshTiming;
use openvrx_ipc::{connect_with_timeout, Client, ClientKind, Request, Response};

type Done = Result<(), String>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Connect and run a command.
pub fn run(command: &str, arguments: &[String]) -> Done {
    let threads = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("cannot start: {e}"))?;
    threads.block_on(async {
        let client = connect_with_timeout(ClientKind::ControlPanel, "openvrxctl".into(), CONNECT_TIMEOUT)
            .await
            .map_err(|e| format!("the runtime can't be reached; is OpenVRX running? ({e})"))?;
        let done = answer(&client, command, arguments).await;
        client.close().await;
        done
    })
}

async fn answer(client: &Client, command: &str, arguments: &[String]) -> Done {
    let first = arguments.first().map(String::as_str);
    match command {
        "status" => status(client).await,
        "info" => info(client).await,
        "devices" => devices(client).await,
        "identify" => order(client, Request::IdentifyDevice { device: number(first, "identify <id>")? }, "it vibrates").await,
        "turn-off" => {
            let device = number(first, "turn-off <id>")?;
            order(client, Request::TurnOffDevice { device }, "its driver was asked to turn it off; it is off when `devices` says offline").await
        }
        "try-driver" => {
            let driver = first.ok_or("usage: try-driver <name> (`info` lists the names)")?.to_owned();
            order(client, Request::TryDriverAgain { driver }, "it is tried again").await
        }
        "hardware" => hardware(client).await,
        "picture" => picture(client).await,
        "sessions" => sessions(client).await,
        "quit" => order(client, Request::QuitSession { session: number(first, "quit <session>")? }, "it was asked to quit").await,
        "apps" => applications(client).await,
        "launch" => {
            let key = first.ok_or("usage: launch <key> (`apps` lists the keys)")?.to_owned();
            launch(client, key).await
        }
        "dashboard" => match first {
            Some("open") => order(client, Request::ShowDashboard { visible: true }, "the dashboard is open").await,
            Some("close") => order(client, Request::ShowDashboard { visible: false }, "the dashboard is closed").await,
            _ => Err("usage: dashboard open|close".into()),
        },
        "config" => config(client, arguments).await,
        "room" => room(client, arguments).await,
        "recenter" => order(client, Request::ResetSeatedOrigin, "seated position reset").await,
        "rescan" => order(client, Request::RescanDevices, "looked for new devices").await,
        "console" => {
            let line = if arguments.is_empty() { "help".to_owned() } else { arguments.join(" ") };
            match ask(client, Request::DebugCommand { line }).await? {
                Response::DebugOutput { ok: true, text } => {
                    println!("{text}");
                    Ok(())
                }
                Response::DebugOutput { text, .. } => Err(text),
                other => Err(unexpected(&other)),
            }
        }
        "bench" => benchmarks(client).await,
        "report" => match ask(client, Request::CreateReport).await? {
            Response::Report { path } => {
                println!("written to {path}");
                Ok(())
            }
            other => Err(unexpected(&other)),
        },
        "stop" => order(client, Request::Shutdown, "the runtime ends").await,
        other => Err(format!("{other} isn't implemented")),
    }
}

async fn ask(client: &Client, request: Request) -> Result<Response, String> {
    match client.request(request).await? {
        Response::Error { message } => Err(message),
        response => Ok(response),
    }
}

fn unexpected(response: &Response) -> String {
    format!("the runtime answered something else: {response:?}")
}

/// Something that is done or not.
async fn order(client: &Client, request: Request, done: &str) -> Done {
    match ask(client, request).await? {
        Response::Ok => {
            println!("{done}");
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn number(argument: Option<&str>, usage: &str) -> Result<u32, String> {
    argument.and_then(|a| a.trim_start_matches('#').parse().ok()).ok_or_else(|| format!("usage: {usage}"))
}

async fn status(client: &Client) -> Done {
    match ask(client, Request::GetStatus).await? {
        Response::Status { state, device_count, uptime_secs, build_id } => {
            println!("runtime  {build_id}\nstate    {state:?}\nuptime   {uptime_secs:.0} s\ndevices  {device_count}");
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

async fn info(client: &Client) -> Done {
    let Response::RuntimeInfo { info } = ask(client, Request::GetRuntimeInfo).await? else {
        return Err("the runtime answered something else".into());
    };
    println!("runtime    {} {} (process {})", info.runtime_name, info.build_id, info.pid);
    println!("loop       {:.0} Hz", info.housekeeping_hz);
    println!("pipe       {}", info.endpoint);
    println!("settings   {}", info.config_path);
    println!("room       {}", info.room_setup_path);
    println!("log        {}", info.log_path);
    for problem in &info.problems {
        println!("problem    {problem}");
    }
    println!("providers");
    for p in &info.providers {
        println!("  {:<18} {:<26} {:<8} {} device(s){}", p.id, p.name, p.version, p.devices, if p.simulation { "  [simulated]" } else { "" });
    }
    println!("clients");
    for c in &info.clients {
        println!("  #{:<4} {:?} {} ({:.0} s)", c.id, c.kind, c.app_key, c.connected_secs);
    }
    println!("SteamVR's drivers ({})", if info.native_drivers_enabled { "used" } else { "switched off" });
    for d in &info.native_drivers {
        let state = match (&d.error, d.loaded) {
            (Some(error), _) => error.as_str(),
            (None, true) => "running",
            (None, false) => "not needed",
        };
        println!("  {:<22} {state}", d.name);
    }
    Ok(())
}

async fn devices(client: &Client) -> Done {
    let Response::Devices { devices } = ask(client, Request::GetDevices).await? else {
        return Err("the runtime answered something else".into());
    };
    if devices.is_empty() {
        println!("no devices");
    }
    for d in devices {
        let battery = d.battery.and_then(|b| b.level).map(|l| format!("  battery {:.0}%", l * 100.0)).unwrap_or_default();
        let away = if d.connected { "" } else { "  (not connected)" };
        println!("#{:<4} {:<28} {:<22} {:?}{battery}{away}", d.descriptor.id.0, d.descriptor.model, d.descriptor.serial, d.pose.result);
    }
    Ok(())
}

async fn hardware(client: &Client) -> Done {
    let Response::Hardware { report } = ask(client, Request::GetHardware).await? else {
        return Err("the runtime answered something else".into());
    };
    if report.items.is_empty() {
        println!("no VR hardware is plugged in");
    }
    for item in &report.items {
        println!("{} ({:?})", item.name, item.kind);
        println!("  usb      {}", item.usb.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "));
        let panel = match &item.panel {
            PanelState::NotNeeded => None,
            PanelState::Missing => Some("not connected".to_owned()),
            PanelState::Desktop { monitor, refresh_hz, .. } => Some(format!("an ordinary monitor, {monitor} at {refresh_hz:.0} Hz")),
            PanelState::Reserved { .. } => Some(if cfg!(windows) { "kept off the desktop by Windows" } else { "kept off the desktop" }.to_owned()),
            PanelState::DirectMode { vendor } => Some(format!("in {vendor}'s direct mode")),
        };
        if let Some(panel) = panel {
            println!("  display  {panel}");
        }
        match &item.driver {
            DriverMatch::Installed { name, .. } => println!("  driver   {name}"),
            DriverMatch::Missing { name, get } => println!("  driver   {name} is missing: {get}"),
            DriverMatch::Unknown => println!("  driver   none known"),
        }
        if let Some(blocked) = &item.blocked {
            println!("  problem  {blocked}");
        }
    }
    Ok(())
}

async fn picture(client: &Client) -> Done {
    let Response::Compositor { status } = ask(client, Request::GetCompositor).await? else {
        return Err("the runtime answered something else".into());
    };
    println!("picture   {}", if status.presenting { "shown" } else { "not shown" });
    for (label, value) in [("output", &status.output), ("graphics", &status.adapter)] {
        if !value.is_empty() {
            println!("{label:<9} {value}");
        }
    }
    if status.refresh_hz > 0.0 {
        println!("refresh   {:.1} Hz\nper eye   {} x {}", status.refresh_hz, status.render_size[0], status.render_size[1]);
    }
    if let Some(problem) = &status.problem {
        println!("problem   {problem}");
    }
    let Response::FrameTiming { refreshes, .. } = ask(client, Request::GetFrameTiming { since: 0 }).await? else {
        return Err("the runtime answered something else".into());
    };
    if let Some(line) = frames(&refreshes) {
        println!("frames    {line}");
    }
    Ok(())
}

/// A summary of the last refreshes.
fn frames(refreshes: &[RefreshTiming]) -> Option<String> {
    let (first, last) = (refreshes.first()?, refreshes.last()?);
    let mean = |of: fn(&RefreshTiming) -> f32| refreshes.iter().map(of).sum::<f32>() / refreshes.len() as f32;
    let missed: u32 = refreshes.iter().map(|r| r.missed).sum();
    let mistimed: u32 = refreshes.iter().map(|r| r.mistimed).sum();
    let repeated = refreshes.iter().filter(|r| r.session != 0 && !r.fresh).count();
    Some(format!(
        "{} in {:.1} s, {missed} missed, {repeated} repeated, {mistimed} at the wrong refresh; compositor {:.2} ms CPU, {:.2} ms GPU; pose {:.1} ms old",
        refreshes.len(),
        (last.at_ms - first.at_ms) / 1000.0,
        mean(|r| r.compositor_cpu_ms),
        mean(|r| r.compositor_gpu_ms),
        mean(|r| r.pose_age_ms),
    ))
}

/// Start an application, and say what it waits for.
async fn launch(client: &Client, key: String) -> Result<(), String> {
    let before = matches!(ask(client, Request::GetSessions).await?, Response::Sessions { waiting: Some(_), .. });
    match ask(client, Request::LaunchApplication { key }).await? {
        Response::Ok => {}
        other => return Err(unexpected(&other)),
    }
    match ask(client, Request::GetSessions).await? {
        Response::Sessions { waiting: Some(waiting), .. } => println!("{} starts next: {}", waiting.name, waiting.words()),
        _ if before => println!("it is starting, in place of the one that waited"),
        _ => println!("it is starting"),
    }
    Ok(())
}

async fn sessions(client: &Client) -> Done {
    let Response::Sessions { sessions, waiting, closing } = ask(client, Request::GetSessions).await? else {
        return Err("the runtime answered something else".into());
    };
    if sessions.is_empty() {
        println!("no program is running in VR");
    }
    for s in sessions {
        println!(
            "#{:<4} {:<28} {:?} {:?} {:?}  {:.0} fps  {} x {}  (process {}, {})",
            s.session, s.name, s.api, s.kind, s.state, s.fps, s.render_size[0], s.render_size[1], s.pid, s.app_key
        );
    }
    if let Some(waiting) = waiting {
        println!("{} starts next: {}", waiting.name, waiting.words());
    }
    for closing in closing {
        println!("{} (process {}): {}", closing.name, closing.pid, closing.words());
    }
    Ok(())
}

async fn applications(client: &Client) -> Done {
    let Response::Applications { applications } = ask(client, Request::GetApplications).await? else {
        return Err("the runtime answered something else".into());
    };
    if applications.is_empty() {
        println!("no VR applications were found");
    }
    for a in applications {
        let state = match (&a.problem, a.running) {
            (_, true) => "  running".to_owned(),
            (Some(problem), _) => format!("  {problem}"),
            _ => String::new(),
        };
        println!("{:<28} {}{state}", a.key, a.name);
    }
    Ok(())
}

async fn config(client: &Client, arguments: &[String]) -> Done {
    if let Some(text) = file_to_set(arguments, "config")? {
        // Checked here too, so that the message names the line.
        openvrx_config::parse(&text).map_err(|e| e.to_string())?;
        return order(client, Request::SetConfig { toml: text }, "the settings are in use").await;
    }
    match ask(client, Request::GetConfig).await? {
        Response::Config { toml } => {
            print!("{toml}");
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

async fn room(client: &Client, arguments: &[String]) -> Done {
    if let Some(text) = file_to_set(arguments, "room")? {
        toml::from_str::<openvrx_room_setup::RoomSetup>(&text).map_err(|e| format!("this is no room setup: {e}"))?;
        return order(client, Request::SetRoomSetup { toml: text }, "the room setup is in use").await;
    }
    match ask(client, Request::GetRoomSetup).await? {
        Response::RoomSetup { toml, .. } => {
            print!("{toml}");
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// The text of the file after `set`, if that is what was asked for.
fn file_to_set(arguments: &[String], command: &str) -> Result<Option<String>, String> {
    match arguments {
        [] => Ok(None),
        [set, path] if set == "set" => std::fs::read_to_string(path).map(Some).map_err(|e| format!("cannot read {path}: {e}")),
        _ => Err(format!("usage: {command} [set <file>]")),
    }
}

async fn benchmarks(client: &Client) -> Done {
    let Response::Benchmarks { results } = ask(client, Request::RunBenchmarks).await? else {
        return Err("the runtime answered something else".into());
    };
    for r in &results {
        println!("{} {:<30} {} = {:.5} (limit {:.5})", if r.passed { "PASS" } else { "FAIL" }, r.name, r.metric, r.value, r.threshold);
    }
    match results.iter().filter(|r| !r.passed).count() {
        0 => Ok(()),
        failed => Err(format!("{failed} of {} benchmarks failed", results.len())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_runtime_it_says_so() {
        std::env::set_var(openvrx_ipc::protocol::INSTANCE_VARIABLE, format!("ctl-test-{}", std::process::id()));
        let error = run("status", &[]).unwrap_err();
        assert!(error.contains("is OpenVRX running"), "{error}");
    }

    #[test]
    fn frames_are_summed_up() {
        assert!(frames(&[]).is_none());
        let refresh = |at_ms, fresh, missed| RefreshTiming { at_ms, session: 1, fresh, missed, mistimed: 2 * missed, pose_age_ms: 12.0, ..Default::default() };
        let line = frames(&[refresh(0.0, true, 0), refresh(500.0, false, 1), refresh(1000.0, true, 0)]).unwrap();
        assert!(line.starts_with("3 in 1.0 s, 1 missed, 1 repeated, 2 at the wrong refresh;") && line.ends_with("pose 12.0 ms old"), "{line}");
    }

    #[test]
    fn wrong_arguments_are_explained() {
        let words = |line: &str| line.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        assert!(file_to_set(&words("set"), "config").unwrap_err().contains("usage"));
        assert!(file_to_set(&words("set there/is/no.toml"), "config").unwrap_err().contains("cannot read"));
        assert!(file_to_set(&[], "config").unwrap().is_none());
        assert_eq!(number(Some("#12"), ""), Ok(12));
        assert!(number(Some("x"), "quit <session>").unwrap_err().contains("quit <session>"));
    }
}
