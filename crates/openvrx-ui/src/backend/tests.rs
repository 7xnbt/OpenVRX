//! The worker against a runtime with made-up answers, over the real pipe.

use std::sync::Arc;
use std::time::{Duration, Instant};

use openvrx_ipc::protocol::{BenchmarkLine, Endpoint};
use openvrx_ipc::server::{serve_at, ServerHub, Service};
use openvrx_ipc::session::{AppRequest, AppResponse};
use openvrx_ipc::setting::SettingValue;

use super::*;
use crate::model::Model;
use crate::sample::SampleRuntime;

/// An address nothing else uses.
fn address(name: &str) -> Endpoint {
    let name = format!("openvrx-ui-test-{}-{name}", std::process::id());
    if cfg!(windows) {
        Endpoint::NamedPipe(format!(r"\\.\pipe\{name}"))
    } else {
        Endpoint::Unix(std::env::temp_dir().join(name))
    }
}

/// A runtime in a thread, and the app's end of the connection.
struct Connection {
    backend: Backend,
    model: Model,
    /// Everything that was worth a notification.
    notices: Vec<String>,
    end: tokio::sync::watch::Sender<bool>,
    server: Option<std::thread::JoinHandle<()>>,
}

impl Connection {
    fn new(name: &str, service: Arc<dyn Service>, hub: ServerHub) -> Connection {
        let endpoint = address(name);
        let (end, ended) = tokio::sync::watch::channel(false);
        let listen = endpoint.clone();
        let server = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(serve_at(listen, service, hub, ended)).unwrap();
        });
        let backend = Backend::start(egui::Context::default(), endpoint);
        Connection { backend, model: Model::default(), notices: Vec::new(), end, server: Some(server) }
    }

    /// Take updates until something is so.
    fn until(&mut self, what: &str, is_so: impl Fn(&Model, &[String]) -> bool) {
        let begun = Instant::now();
        while !is_so(&self.model, &self.notices) {
            assert!(begun.elapsed() < Duration::from_secs(20), "waited too long until {what}");
            for update in self.backend.drain() {
                self.notices.extend(self.model.apply(update).into_iter().map(|n| format!("{} {}", n.title, n.body)));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.end.send_replace(true);
        if let Some(server) = self.server.take() {
            let ended = server.join();
            assert!(ended.is_ok() || std::thread::panicking(), "the made-up runtime failed");
        }
    }
}

#[test]
fn everything_the_runtime_knows_arrives() {
    let hub = ServerHub::default();
    let service = Arc::new(SampleRuntime::new(true, None, hub.clone()));
    let mut it = Connection::new("filled", service.clone(), hub);
    it.until("hardware, sessions and compositor are there", |model, _| {
        model.connected() && model.live.hardware.is_some() && !model.live.sessions.is_empty() && model.live.presenting()
    });
    assert!(it.model.live.frames.is_empty() && it.model.live.applications.is_none(), "nobody looked at these");

    it.backend.send(Command::Watch(Watch { loops: true, frames: true, applications: true }));
    it.until("what is on screen arrives", |model, _| model.live.frames.len() > 20 && !model.live.library().is_empty() && !model.timing.is_empty());
    let frames: Vec<u64> = it.model.live.frames.iter().map(|f| f.seq).collect();
    assert!(frames.windows(2).all(|w| w[1] == w[0] + 1), "every refresh once, in order");
    assert_eq!(it.model.live.scene().map(|s| s.name.as_str()), Some("Example Game 3"));

    it.backend.send(Command::Launch { key: "sample.game1".into(), name: "Example Game 1".into() });
    it.backend.send(Command::Launch { key: "other".into(), name: "Another game".into() });
    it.until("the user hears that one can't be started", |_, notices| notices.iter().any(|n| n.contains("start Another game")));
    assert_eq!(service.launched(), ["sample.game1"]);
    let waits = |model: &Model| model.live.waiting.as_ref().map(|waiting| waiting.words());
    it.until("it waits for the one that runs", |model, _| waits(model).as_deref() == Some("Waiting for Example Game 3 to close"));
    it.backend.send(Command::CancelLaunch { key: "sample.game1".into(), name: "Example Game 1".into() });
    it.until("it doesn't wait any more", |model, _| waits(model).is_none());

    it.backend.send(Command::Quit { session: 11, name: "Example Game 3".into() });
    it.until("it has ended", |model, _| model.live.scene().is_none());

    it.backend.send(Command::ShowDashboard(true));
    it.until("the dashboard is open", |model, _| model.live.dashboard);
    it.backend.send(Command::ShowDashboard(false));
    it.until("the dashboard is closed", |model, _| !model.live.dashboard);

    it.backend.send(Command::Identify { device: 1, name: "headset".into() });
    it.until("the user hears that a headset can't vibrate", |_, notices| notices.iter().any(|n| n.contains("make the headset vibrate")));
}

#[test]
fn a_runtime_without_anything_is_no_error() {
    let hub = ServerHub::default();
    let mut it = Connection::new("empty", Arc::new(SampleRuntime::new(false, None, hub.clone())), hub);
    it.backend.send(Command::Watch(Watch { loops: true, frames: true, applications: true }));
    it.until("the empty library is there", |model, _| matches!(&model.live.applications, Some(Ok(list)) if list.is_empty()));
    it.until("the compositor says why", |model, _| model.live.compositor.as_ref().is_some_and(|c| c.problem.is_some()));
    assert!(!it.model.live.presenting() && it.model.live.scene().is_none());
    assert_eq!(it.notices, Vec::<String>::new());
}

/// A runtime that only knows settings, as the drivers' host keeps them.
#[derive(Default)]
struct Settings(std::sync::Mutex<std::collections::HashMap<(String, String), SettingValue>>);

#[openvrx_ipc::async_trait::async_trait]
impl Service for Settings {
    async fn status(&self) -> (openvrx_core::runtime::RuntimeState, usize, f32, String) {
        (openvrx_core::runtime::RuntimeState::Running, 0, 1.0, "test".into())
    }
    async fn devices(&self) -> Vec<openvrx_core::DeviceSnapshot> {
        Vec::new()
    }
    async fn config_toml(&self) -> Result<String, String> {
        Ok(String::new())
    }
    async fn set_config_toml(&self, _toml: &str) -> Result<(), String> {
        Ok(())
    }
    async fn room_setup_toml(&self) -> Result<String, String> {
        Ok(String::new())
    }
    async fn set_room_setup_toml(&self, _toml: &str) -> Result<(), String> {
        Ok(())
    }
    async fn rescan_devices(&self) -> Result<(), String> {
        Ok(())
    }
    async fn run_benchmarks(&self) -> Result<Vec<BenchmarkLine>, String> {
        Ok(Vec::new())
    }
    async fn shutdown(&self) -> Result<(), String> {
        Ok(())
    }
    async fn set_device_activated(&self, _device: u32, _activated: bool) -> Result<(), String> {
        Ok(())
    }
    async fn app_request(&self, _client: &openvrx_ipc::ClientIdentity, request: AppRequest) -> AppResponse {
        let mut settings = self.0.lock().unwrap();
        match request {
            AppRequest::GetSetting { section, key } => AppResponse::Setting { value: settings.get(&(section, key)).cloned() },
            AppRequest::SetSetting { key, .. } if key == "nobody" => {
                AppResponse::failed(openvrx_ipc::session::AppErrorCode::Invalid, "no tracker with the serial number `nobody` is in use")
            }
            AppRequest::SetSetting { section, key, value } => {
                settings.insert((section, key), value);
                AppResponse::Done
            }
            other => panic!("not asked for: {other:?}"),
        }
    }
}

#[test]
fn settings_are_read_and_changed_by_steamvrs_names() {
    let hub = ServerHub::default();
    let mut it = Connection::new("settings", Arc::new(Settings::default()), hub);
    it.until("connected", |model, _| model.connected());
    let read = |it: &Connection, key: &str| {
        let (reply, answer) = std::sync::mpsc::channel();
        it.backend.send(Command::GetSetting { section: "trackers".into(), key: key.into(), reply });
        answer.recv_timeout(Duration::from_secs(20)).expect("an answer")
    };
    assert_eq!(read(&it, "LHR-1"), Ok(None));

    let waist = SettingValue::Text("TrackerRole_Waist".into());
    it.backend.send(Command::SetSetting { section: "trackers".into(), key: "LHR-1".into(), value: waist.clone(), what: "change the role" });
    assert_eq!(read(&it, "LHR-1"), Ok(Some(waist.clone())), "a read after a change sees it");

    it.backend.send(Command::SetSetting { section: "trackers".into(), key: "nobody".into(), value: waist, what: "change the role" });
    it.until("the user hears why it failed", |_, notices| notices.iter().any(|n| n.contains("change the role") && n.contains("nobody")));
}
