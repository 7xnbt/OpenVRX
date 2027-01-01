//! What the runtime answers over the pipe.

use std::sync::Arc;
use std::time::{Duration, Instant};

use openvrx_core::components::HapticEvent;
use openvrx_core::device::{DeviceId, DeviceSnapshot};
use openvrx_core::events::SetupPlace;
use openvrx_core::logging;
use openvrx_core::runtime::RuntimeState;
use openvrx_diagnostics::{DeviceDiagnostics, FrameStats};
use openvrx_ipc::room::RoomStatus;
use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::{AppErrorCode, AppRequest, AppResponse};
use openvrx_ipc::status::{ApplicationEntry, CompositorStatus, RefreshTiming, SessionSummary};
use openvrx_ipc::tools::{ToolRequest, ToolResponse};
use openvrx_ipc::{BenchmarkLine, ProviderSummary, RuntimeInfo, Service, TimingSample};

use crate::daemon::Daemon;
use crate::{console, firmware, headset_tracker, room};

/// What a device does to show which one it is.
const PULSE: HapticEvent = HapticEvent { duration_secs: 0.15, frequency_hz: 0.0, amplitude: 1.0 };
/// Number of pulses, and the time from one to the next.
const PULSES: (u32, Duration) = (3, Duration::from_millis(350));

#[openvrx_ipc::async_trait::async_trait]
impl Service for Daemon {
    async fn status(&self) -> (RuntimeState, usize, f32, String) {
        let state = if self.is_ending() { RuntimeState::Stopping } else { self.runtime.state() };
        (state, self.runtime.registry().len(), self.started.elapsed().as_secs_f32(), logging::build_id())
    }

    async fn devices(&self) -> Vec<DeviceSnapshot> {
        let providers = self.runtime.providers();
        let mut devices = self.runtime.registry().snapshot();
        // The registry has what programs see: the user's IPD while the
        // override stands in.  The panels show the headset's own.
        let headset_ipd = self.devices.host.headset_ipd();
        for device in &mut devices {
            let provider = providers.iter().find(|p| p.provider_id() == device.descriptor.provider);
            device.quality = provider.and_then(|p| p.tracking_quality(device.descriptor.id));
            // Only a driver's headset has one there; there is one headset.
            if device.ipd.is_some() {
                device.ipd = headset_ipd.or(device.ipd);
            }
        }
        devices
    }

    async fn config_toml(&self) -> Result<String, String> {
        toml::to_string_pretty(&*self.settings.current()).map_err(|e| e.to_string())
    }

    async fn set_config_toml(&self, toml: &str) -> Result<(), String> {
        headset_tracker::apply_sent(self, openvrx_config::parse(toml).map_err(|e| e.to_string())?)
    }

    async fn room_setup_toml(&self) -> Result<String, String> {
        toml::to_string_pretty(&self.room.current()).map_err(|e| e.to_string())
    }

    async fn set_room_setup_toml(&self, toml: &str) -> Result<(), String> {
        self.room.replace(toml::from_str(toml).map_err(|e| e.to_string())?)?;
        // The file is whole again.
        self.set_problem("room", self.room.problem());
        Ok(())
    }

    async fn room_status(&self) -> RoomStatus {
        RoomStatus { dashboard: self.sessions.dashboard_open(), ..self.room.status() }
    }

    async fn draw_room(&self, line: Vec<[f32; 2]>, floor: Option<f32>, wrong: bool, by: Option<SetupPlace>) -> Result<(), String> {
        self.room.draw(line, floor, wrong, by, Instant::now())
    }

    async fn set_up_room(&self, by: SetupPlace, under_way: bool, take_over: bool, left: bool) -> Result<(), String> {
        self.room.set_up(by, under_way, take_over, left, Instant::now());
        Ok(())
    }

    async fn hardware(&self) -> Result<openvrx_core::hardware::HardwareReport, String> {
        Ok(self.devices.report())
    }

    async fn rescan_devices(&self) -> Result<(), String> {
        self.devices.rescan();
        let runtime = Arc::clone(&self.runtime);
        let errors = tokio::task::spawn_blocking(move || runtime.rescan()).await.map_err(|e| format!("the search failed: {e}"))?;
        if errors.is_empty() {
            return Ok(());
        }
        Err(errors.iter().map(|(provider, error)| format!("{provider}: {error}")).collect::<Vec<_>>().join("; "))
    }

    async fn run_benchmarks(&self) -> Result<Vec<BenchmarkLine>, String> {
        // They keep a processor busy for about a second, which must not hold
        // up the other requests.
        let results = tokio::task::spawn_blocking(openvrx_diagnostics::benchmark_lines).await.map_err(|e| format!("the benchmarks failed: {e}"))?;
        Ok(results
            .into_iter()
            .map(|result| BenchmarkLine {
                value: result
                    .metrics
                    .get(&result.judged_metric)
                    .copied()
                    .unwrap_or_else(|| result.metrics.values().copied().fold(0.0, f64::max)),
                name: result.name,
                metric: result.judged_metric,
                threshold: result.threshold,
                passed: result.passed,
            })
            .collect())
    }

    async fn shutdown(&self) -> Result<(), String> {
        tracing::info!("a client asks the runtime to end");
        self.stop();
        Ok(())
    }

    async fn set_device_activated(&self, device: u32, activated: bool) -> Result<(), String> {
        let entry = self.runtime.device(DeviceId(device)).ok_or_else(|| no_device(device))?;
        entry.set_activated(activated, self.runtime.events());
        let provider = entry.descriptor().provider;
        for p in self.runtime.providers().iter().filter(|p| p.provider_id() == provider) {
            p.set_device_activated(entry.id(), activated);
        }
        Ok(())
    }

    async fn runtime_info(&self) -> RuntimeInfo {
        let devices = self.runtime.registry().snapshot();
        let providers = self.runtime.providers();
        RuntimeInfo {
            runtime_name: "OpenVRX".into(),
            build_id: logging::build_id(),
            pid: std::process::id(),
            host: logging::host_description(),
            runtime_dir: logging::runtime_dir().display().to_string(),
            config_path: self.settings.path().display().to_string(),
            log_path: logging::daemon_log_path().display().to_string(),
            room_setup_path: room::default_path().display().to_string(),
            endpoint: openvrx_ipc::protocol::endpoint().to_string(),
            housekeeping_hz: self.timing.rate(),
            providers: providers
                .iter()
                .map(|provider| {
                    let (major, minor, patch) = provider.version();
                    ProviderSummary {
                        id: provider.provider_id().to_string(),
                        name: provider.display_name().to_string(),
                        version: format!("{major}.{minor}.{patch}"),
                        simulation: provider.is_simulation(),
                        devices: devices.iter().filter(|d| d.descriptor.provider == provider.provider_id()).count(),
                    }
                })
                .collect(),
            // The server knows these.
            clients: Vec::new(),
            native_drivers: self.devices.summary(),
            native_drivers_enabled: self.settings.current().drivers.allow_native_drivers,
            problems: self.problems(),
            left_out: self.devices.left_out(),
        }
    }

    async fn create_report(&self) -> Result<String, String> {
        let devices = self.devices().await;
        let tracking = devices
            .iter()
            .filter_map(|device| {
                Some(DeviceDiagnostics {
                    serial: device.descriptor.serial.clone(),
                    class: format!("{:?}", device.descriptor.class),
                    quality: device.quality?,
                })
            })
            .collect();
        let frames = self.sessions.compositor().and_then(|c| summarize(&c.frame_timing(0).0));
        #[cfg(windows)]
        let system = Vec::new();
        #[cfg(target_os = "linux")]
        let system = {
            let shown = crate::compositor::shown(&Service::compositor(self).await);
            let around = tokio::task::spawn_blocking(crate::compositor::surroundings).await;
            shown.into_iter().chain(around.map_err(|e| format!("the desktop can't be asked: {e}"))?).collect()
        };
        let report = openvrx_diagnostics::build_report(frames, tracking, self.problems(), system);
        let path = openvrx_diagnostics::write_report(&report).map_err(|e| e.to_string())?;
        tracing::info!(path = %path.display(), "report written");
        Ok(path.display().to_string())
    }

    async fn timing(&self, since: u64) -> (Vec<TimingSample>, u64) {
        self.timing.since(since)
    }

    async fn debug_command(&self, line: &str) -> Result<String, String> {
        console::run(self, line).await
    }

    async fn reset_seated_origin(&self) -> Result<(), String> {
        Daemon::reset_seated_origin(self)
    }

    async fn compositor(&self) -> CompositorStatus {
        match self.sessions.compositor() {
            Some(compositor) => compositor.status(),
            None => CompositorStatus { problem: Some("The compositor isn't running.".into()), ..Default::default() },
        }
    }

    async fn frame_timing(&self, since: u64) -> (Vec<RefreshTiming>, u64) {
        match self.sessions.compositor() {
            Some(compositor) => compositor.frame_timing(since),
            None => (Vec::new(), since),
        }
    }

    async fn sessions(&self) -> Vec<SessionSummary> {
        // OpenVRX's own programs, such as its dashboard, are no applications
        // to anybody who asks.
        self.sessions.application_sessions()
    }

    async fn waiting_start(&self) -> Option<openvrx_ipc::switching::WaitingStart> {
        self.apps.waiting()
    }

    async fn quit_session(&self, session: u32) -> Result<(), String> {
        self.sessions.quit_session(session)
    }

    async fn closing(&self) -> Vec<openvrx_ipc::switching::Closing> {
        self.closing_programs()
    }

    async fn end_application(&self, pid: u32) -> Result<(), String> {
        self.sessions.end_by_user(pid)
    }

    async fn applications(&self) -> Result<Vec<ApplicationEntry>, String> {
        self.application_list().await
    }

    async fn launch_application(&self, key: &str) -> Result<(), String> {
        let daemon = self.me.upgrade().ok_or("the runtime has ended")?;
        let key = key.to_owned();
        tokio::task::spawn_blocking(move || daemon.launch(&key)).await.map_err(|e| format!("starting it failed: {e}"))?
    }

    async fn cancel_launch(&self, key: &str) -> Result<(), String> {
        let daemon = self.me.upgrade().ok_or("the runtime has ended")?;
        let key = key.to_owned();
        tokio::task::spawn_blocking(move || daemon.cancel(&key)).await.map_err(|e| format!("taking it back failed: {e}"))?
    }

    async fn add_application(&self, path: &str) -> Result<(), String> {
        let path = std::path::PathBuf::from(path);
        self.with_library(move |library| library.add(&path, None).map(|_| ())).await
    }

    async fn remove_application(&self, key: &str) -> Result<(), String> {
        let key = key.to_owned();
        self.with_library(move |library| library.remove(&key)).await
    }

    async fn set_application_auto_launch(&self, key: &str, enabled: bool) -> Result<(), String> {
        let key = key.to_owned();
        self.with_library(move |library| library.set_auto_launch(&key, enabled)).await
    }

    async fn show_dashboard(&self, visible: bool) -> Result<(), String> {
        self.sessions.show_dashboard(visible)
    }

    fn camera(&self) -> Option<Arc<openvrx_core::camera::CameraFeed>> {
        Some(Arc::clone(self.runtime.registry().camera()))
    }

    async fn identify_device(&self, device: u32) -> Result<(), String> {
        let entry = self.runtime.device(DeviceId(device)).ok_or_else(|| no_device(device))?;
        let descriptor = entry.descriptor();
        let provider = self.runtime.providers().into_iter().find(|p| p.provider_id() == descriptor.provider);
        let provider = provider.filter(|p| p.trigger_haptic(entry.id(), None, PULSE)).ok_or_else(|| format!("{} cannot vibrate", descriptor.model))?;
        tokio::spawn(async move {
            for _ in 1..PULSES.0 {
                tokio::time::sleep(PULSES.1).await;
                // It may have been switched off meanwhile.
                provider.trigger_haptic(entry.id(), None, PULSE);
            }
        });
        Ok(())
    }

    async fn turn_off_device(&self, device: u32) -> Result<(), String> {
        let entry = self.runtime.device(DeviceId(device)).ok_or_else(|| no_device(device))?;
        let descriptor = entry.descriptor();
        let what = device_words(&descriptor);
        if !openvrx_ipc::turn_off::offered_for(descriptor.class) {
            return Err(format!("only controllers and trackers can be turned off here, not the {what}"));
        }
        if !entry.connected() {
            return Err(format!("the {what} is off already"));
        }
        let can = entry.with_properties(|properties| properties.bool(openvrx_core::properties::id::DEVICE_CAN_POWER_OFF)).unwrap_or(false);
        let provider = self.runtime.providers().into_iter().find(|p| p.provider_id() == descriptor.provider);
        if !can || !provider.is_some_and(|provider| provider.turn_off(entry.id())) {
            return Err(format!("the driver of the {what} ({}) can't turn it off", descriptor.provider));
        }
        tracing::info!(device, provider = %descriptor.provider, "the device's driver was asked to turn it off");
        // Whether it went off shows when it disconnects; a driver may ignore
        // the request.  The log says so, and the panels tell the user.
        tokio::spawn(async move {
            tokio::time::sleep(openvrx_ipc::turn_off::PATIENCE).await;
            if entry.connected() {
                tracing::warn!(device, "the device is still on after its driver was asked to turn it off");
            }
        });
        Ok(())
    }

    async fn try_driver_again(&self, driver: &str) -> Result<(), String> {
        self.devices.try_again(driver)
    }

    async fn tool(&self, request: ToolRequest) -> Result<Option<ToolResponse>, String> {
        let daemon = self.me.upgrade().ok_or("the runtime has ended")?;
        // Bluetooth and SteamVR's files take a while.
        tokio::task::spawn_blocking(move || tool(&daemon, request)).await.map_err(|e| format!("that failed: {e}"))?
    }

    async fn app_request(&self, client: &ClientIdentity, request: AppRequest) -> AppResponse {
        // Opening a process or creating textures can take a moment.
        let (sessions, client) = (Arc::clone(&self.sessions), client.clone());
        tokio::task::spawn_blocking(move || sessions.handle(&client, request)).await.unwrap_or_else(|error| {
            tracing::error!(%error, "a program's request made the runtime fail");
            AppResponse::failed(AppErrorCode::Internal, "the runtime failed at this; its log says more")
        })
    }

    async fn client_gone(&self, client: &ClientIdentity) {
        let (sessions, connection) = (Arc::clone(&self.sessions), client.connection);
        if let Err(error) = tokio::task::spawn_blocking(move || sessions.client_gone(connection)).await {
            tracing::error!(%error, "tidying up after a program failed");
        }
    }
}

fn no_device(device: u32) -> String {
    format!("there is no device #{device}")
}

/// What to call a device in a message: its model, or its kind.
fn device_words(descriptor: &openvrx_core::device::DeviceDescriptor) -> String {
    use openvrx_core::device::DeviceClass;
    if !descriptor.model.is_empty() {
        return descriptor.model.clone();
    }
    match descriptor.class {
        DeviceClass::HeadMountedDisplay => "headset",
        DeviceClass::Controller => "controller",
        DeviceClass::GenericTracker => "tracker",
        DeviceClass::TrackingReference => "base station",
        _ => "device",
    }
    .to_owned()
}

/// The figures of the support report from the compositor's log of refreshes.
fn summarize(refreshes: &[RefreshTiming]) -> Option<FrameStats> {
    if refreshes.is_empty() {
        return None;
    }
    let of_programs: Vec<&RefreshTiming> = refreshes.iter().filter(|r| r.session != 0).collect();
    let mean = |values: &mut dyn Iterator<Item = f32>| {
        let (sum, count) = values.fold((0.0, 0u32), |(sum, count), v| (sum + v, count + 1));
        sum / count.max(1) as f32
    };
    let mut cpu: Vec<f32> = of_programs.iter().filter(|r| r.fresh).map(|r| r.app_cpu_ms).collect();
    cpu.sort_by(f32::total_cmp);
    Some(FrameStats {
        presented: refreshes.len() as u64,
        dropped: refreshes.iter().map(|r| u64::from(r.missed)).sum(),
        reprojected: of_programs.iter().filter(|r| !r.fresh).count() as u64,
        cpu_time_ms: mean(&mut cpu.iter().copied()),
        cpu_time_p99_ms: cpu.get(cpu.len().saturating_sub(1) * 99 / 100).copied().unwrap_or(0.0),
        gpu_time_ms: mean(&mut of_programs.iter().filter(|r| r.fresh).map(|r| r.app_gpu_ms)),
        motion_to_photon_ms: mean(&mut refreshes.iter().map(|r| r.pose_age_ms)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_counts_missed_and_repeated_frames() {
        assert!(summarize(&[]).is_none());
        let refresh = |session, fresh, missed, app_cpu_ms| RefreshTiming { session, fresh, missed, app_cpu_ms, pose_age_ms: 10.0, ..Default::default() };
        let stats = summarize(&[refresh(1, true, 0, 4.0), refresh(1, false, 2, 4.0), refresh(1, true, 0, 6.0), refresh(0, false, 0, 0.0)]).unwrap();
        assert_eq!((stats.presented, stats.dropped, stats.reprojected), (4, 2, 1));
        assert_eq!((stats.cpu_time_ms, stats.motion_to_photon_ms), (5.0, 10.0));
        // Nothing but the surroundings was shown.
        assert_eq!(summarize(&[refresh(0, false, 0, 0.0)]).unwrap().cpu_time_ms, 0.0);
    }
}

/// Do what a device tool of the PC app asks.  Blocks: Bluetooth and
/// SteamVR's files.
fn tool(daemon: &Daemon, request: ToolRequest) -> Result<Option<ToolResponse>, String> {
    let stations = &daemon.devices.stations;
    let answer = match request {
        ToolRequest::Pairing => ToolResponse::Pairing { status: daemon.pairing.status() },
        ToolRequest::StartPairing { dongle, seconds } => ToolResponse::Pairing { status: daemon.pairing.start(&dongle, seconds)? },
        ToolRequest::BaseStations => ToolResponse::BaseStations { status: stations.status(daemon) },
        ToolRequest::ListenForBaseStations => ToolResponse::BaseStations { status: stations.listen(daemon)? },
        ToolRequest::BaseStationPower { address, power } => ToolResponse::BaseStationPower { power: stations.tell(address, power)? },
        ToolRequest::IdentifyBaseStation { address } => {
            stations.identify(address)?;
            return Ok(None);
        }
        ToolRequest::BaseStationChannel { address } => ToolResponse::BaseStationChannel { channel: stations.channel(address)? },
        ToolRequest::SetBaseStationChannel { address, channel } => ToolResponse::BaseStationChannel { channel: stations.set_channel(address, channel)? },
        ToolRequest::ForgetBaseStation { address } => ToolResponse::BaseStations { status: stations.forget(address, daemon)? },
        ToolRequest::Firmware => ToolResponse::Firmware { status: firmware::status(daemon) },
        ToolRequest::HeadsetTracker => ToolResponse::HeadsetTracker { status: headset_tracker::status(daemon) },
        ToolRequest::CalibrateHeadsetTracker { serial } => ToolResponse::HeadsetTracker { status: headset_tracker::calibrate(daemon, &serial)? },
        ToolRequest::CancelHeadsetTrackerCalibration => ToolResponse::HeadsetTracker { status: headset_tracker::cancel(daemon) },
        ToolRequest::ForgetHeadsetTrackerCalibration => ToolResponse::HeadsetTracker { status: headset_tracker::forget(daemon)? },
        ToolRequest::UseHeadsetTracker { on, serial } => ToolResponse::HeadsetTracker { status: headset_tracker::turn(daemon, on, serial)? },
    };
    Ok(Some(answer))
}
