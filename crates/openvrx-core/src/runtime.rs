//! Runtime lifecycle: assembling providers, the registry and the clock into a
//! running VR server.
//!
//! The runtime owns the process in the `openvrxd` daemon: it starts the IPC
//! endpoint, loads providers (native drivers first, then built-in backends),
//! runs the tracking poller and drives subsystem ticks such as the chaperone
//! proximity check.  It is deliberately independent of any presentation or
//! graphics API so it can run on headless machines (CI, benchmarks).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::device::{DeviceClass, DeviceId};
use crate::events::{EventBus, RuntimeEvent};
use crate::provider::{ProviderContext, ProviderRef};
use crate::registry::DeviceRegistry;
use crate::time::{SystemClock, TimeSource, Timestamp};

/// Polling interval of the runtime main loop.
///
/// Lighthouse tracking publishes poses from its own IMU-rate thread, so this
/// loop only handles housekeeping (disconnect detection, chaperone, telemetry)
/// and is intentionally coarse.
pub const HOUSEKEEPING_INTERVAL: Duration = Duration::from_millis(4);

/// Runtime state exposed to the UI and IPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RuntimeState {
    /// Constructed, nothing started yet.
    Idle,
    /// Providers are loading and enumerating hardware.
    Starting,
    /// Fully running and accepting applications.
    Running,
    /// Standby: runtime alive but not rendering (no HMD active).
    Standby,
    /// Shutting down.
    Stopping,
    /// Stopped.
    Stopped,
}

/// Central runtime object.
pub struct Runtime {
    config_path: Option<std::path::PathBuf>,
    state: std::sync::RwLock<RuntimeState>,
    registry: Arc<DeviceRegistry>,
    events: EventBus,
    time: Arc<dyn TimeSource>,
    providers: std::sync::RwLock<Vec<ProviderRef>>,
    running: AtomicBool,
    context: std::sync::RwLock<Option<ProviderContext>>,
    /// Total number of housekeeping ticks executed.
    ticks: std::sync::atomic::AtomicU64,
    /// Timestamp of the last tick.
    last_tick: std::sync::atomic::AtomicU64,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime")
            .field("state", &self.state())
            .field("providers", &self.provider_count())
            .field("devices", &self.registry.len())
            .finish()
    }
}

impl Runtime {
    /// Create a runtime with the system clock and an empty provider set.
    pub fn new() -> Self {
        Self::with_clock(Arc::new(SystemClock::new()))
    }

    /// Create a runtime with a custom clock (tests, replay).
    pub fn with_clock(time: Arc<dyn TimeSource>) -> Self {
        let events = EventBus::new();
        let registry = Arc::new(DeviceRegistry::new(events.clone()));
        Self {
            config_path: None,
            state: std::sync::RwLock::new(RuntimeState::Idle),
            registry,
            events,
            time,
            providers: std::sync::RwLock::new(Vec::new()),
            running: AtomicBool::new(false),
            context: std::sync::RwLock::new(None),
            ticks: std::sync::atomic::AtomicU64::new(0),
            last_tick: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Current runtime state.
    pub fn state(&self) -> RuntimeState {
        *self.state.read().unwrap()
    }

    /// Device registry.
    pub fn registry(&self) -> &Arc<DeviceRegistry> {
        &self.registry
    }

    /// Event bus.
    pub fn events(&self) -> &EventBus {
        &self.events
    }

    /// Shared clock.
    pub fn time(&self) -> &dyn TimeSource {
        &*self.time
    }

    /// Current time.
    pub fn now(&self) -> Timestamp {
        self.time.now()
    }

    /// Config file this runtime was started from, if any.
    pub fn config_path(&self) -> Option<&std::path::Path> {
        self.config_path.as_deref()
    }

    /// Where runtime configuration should live for this platform.
    pub fn default_config_path() -> std::path::PathBuf {
        crate::logging::runtime_dir().join("openvrx.toml")
    }

    /// Number of housekeeping ticks executed.
    pub fn tick_count(&self) -> u64 {
        self.ticks.load(Ordering::Relaxed)
    }

    /// Install a provider.  Before [`Runtime::start`] it waits for that; a
    /// running runtime starts it at once.
    pub fn add_provider(&self, provider: ProviderRef) {
        self.providers.write().unwrap().push(Arc::clone(&provider));
        let context = self.context.read().unwrap().clone();
        if let Some(context) = context {
            self.start_provider(&provider, &context);
        }
    }

    /// Stop a provider and forget its devices.  Returns false when there is
    /// none with this id.
    pub fn remove_provider(&self, id: &str) -> bool {
        let provider = {
            let mut providers = self.providers.write().unwrap();
            let Some(at) = providers.iter().position(|p| p.provider_id() == id) else {
                return false;
            };
            providers.remove(at)
        };
        tracing::info!(provider = id, "removing device provider");
        provider.stop();
        for entry in self.registry.all() {
            if entry.descriptor().provider == id {
                self.registry.remove(entry.id(), self.now());
            }
        }
        true
    }

    fn start_provider(&self, provider: &ProviderRef, context: &ProviderContext) {
        tracing::info!(provider = provider.provider_id(), "starting device provider");
        if let Err(err) = provider.start(context) {
            tracing::error!(provider = provider.provider_id(), error = %err, "provider failed to start");
            self.events.publish(RuntimeEvent::ProviderError {
                provider: provider.provider_id().to_string(),
                message: err.to_string(),
            });
        }
    }

    /// All installed providers.
    pub fn providers(&self) -> Vec<ProviderRef> {
        self.providers.read().unwrap().clone()
    }

    /// Number of installed providers.
    pub fn provider_count(&self) -> usize {
        self.providers.read().unwrap().len()
    }

    /// Find a device by runtime id.
    pub fn device(&self, id: DeviceId) -> Option<Arc<crate::registry::DeviceEntry>> {
        self.registry.get(id)
    }

    /// First device of a class that is connected and activated.
    pub fn first_device_of_class(&self, class: DeviceClass) -> Option<DeviceId> {
        self.registry
            .all()
            .into_iter()
            .find(|d| d.descriptor().class == class && d.connected() && d.activated())
            .map(|d| d.id())
    }

    /// Start every provider that has not started yet and enter `Running`.
    ///
    /// Provider failures are reported through [`RuntimeEvent::ProviderError`]
    /// and the provider is skipped rather than aborting the whole runtime:
    /// a broken HMD driver must not take the trackers down with it.
    pub fn start(&self) -> crate::error::OpenResult<()> {
        *self.state.write().unwrap() = RuntimeState::Starting;
        let ctx = ProviderContext::new(
            Arc::clone(&self.registry),
            self.events.clone(),
            Arc::clone(&self.time),
        );
        let providers = self.providers.read().unwrap().clone();
        for provider in &providers {
            self.start_provider(provider, &ctx);
        }
        *self.context.write().unwrap() = Some(ctx);
        self.running.store(true, Ordering::SeqCst);
        *self.state.write().unwrap() = RuntimeState::Running;
        Ok(())
    }

    /// Ask every provider to look for new devices.  This can take a while.
    /// Returns what went wrong, with the provider's name.
    pub fn rescan(&self) -> Vec<(String, crate::error::OpenVrXError)> {
        let Some(context) = self.context.read().unwrap().clone() else {
            return Vec::new();
        };
        self.providers()
            .iter()
            .filter_map(|provider| Some((provider.display_name().to_string(), provider.rescan(&context).err()?)))
            .collect()
    }

    /// Enter standby (no applications are rendering).
    pub fn enter_standby(&self) {
        let mut state = self.state.write().unwrap();
        if *state == RuntimeState::Running {
            *state = RuntimeState::Standby;
        }
    }

    /// Leave standby back into `Running`.
    pub fn resume(&self) {
        let mut state = self.state.write().unwrap();
        if *state == RuntimeState::Standby {
            *state = RuntimeState::Running;
        }
    }

    /// Run one housekeeping tick: poll cheap providers and check for devices
    /// that stopped publishing (disconnect detection).
    ///
    /// Returns the number of providers polled so callers (and benchmarks) can
    /// verify the loop is actually doing work.
    pub fn housekeeping_tick(&self) -> usize {
        self.ticks.fetch_add(1, Ordering::Relaxed);
        let began = self.now();
        self.last_tick.store(began.as_ns(), Ordering::Relaxed);
        let budget = HOUSEKEEPING_INTERVAL;
        let providers = self.providers.read().unwrap().clone();
        let mut polled = 0;
        let context = self.context.read().unwrap().clone();
        if let Some(ctx) = context {
            for provider in &providers {
                provider.poll(&ctx, budget);
                polled += 1;
            }
        }
        self.detect_stalled_devices(began);
        polled
    }

    /// Timestamp of the last housekeeping tick.
    pub fn last_tick(&self) -> Timestamp {
        Timestamp::from_ns(self.last_tick.load(Ordering::Relaxed))
    }

    /// Mark devices whose provider stopped publishing for >1s as disconnected.
    ///
    /// This is what makes "yank the USB cable" behave like SteamVR: the device
    /// disappears from the UI and applications see an out-of-range pose instead
    /// of a frozen last-known pose.
    ///
    /// `now` is when this round began.  A provider that takes long for its
    /// turn keeps the others from publishing, which isn't their fault.
    fn detect_stalled_devices(&self, now: Timestamp) {
        for entry in self.registry.all() {
            if !entry.connected() || entry.reports_connection() {
                continue;
            }
            let stale_ns = now
                .as_ns()
                .saturating_sub(entry.last_update().as_ns());
            if stale_ns > 1_000_000_000 {
                tracing::debug!(device = entry.descriptor().serial, "device stopped publishing; marking disconnected");
                self.registry.mark_disconnected(entry.id(), now);
                self.events.publish(RuntimeEvent::ProviderError {
                    provider: entry.descriptor().provider.clone(),
                    message: format!("device {} stopped publishing", entry.descriptor().serial),
                });
            }
        }
    }

    /// Draw the system notification overlay / restart-aware shutdown path.
    pub fn shutdown(&self) {
        *self.state.write().unwrap() = RuntimeState::Stopping;
        self.running.store(false, Ordering::SeqCst);
        self.events.publish(RuntimeEvent::ShuttingDown);
        let providers = self.providers.read().unwrap().clone();
        for provider in &providers {
            tracing::info!(provider = provider.provider_id(), "stopping device provider");
            provider.stop();
        }
        *self.context.write().unwrap() = None;
        *self.state.write().unwrap() = RuntimeState::Stopped;
    }

    /// True between [`Runtime::start`] and [`Runtime::shutdown`].
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{DeviceProvider, ProviderInfo};

    struct DummyProvider;

    impl ProviderInfo for DummyProvider {
        fn provider_id(&self) -> &str {
            "dummy"
        }
        fn display_name(&self) -> &str {
            "Dummy"
        }
        fn version(&self) -> (u16, u16, u16) {
            (0, 1, 0)
        }
    }

    impl DeviceProvider for DummyProvider {
        fn start(&self, _ctx: &ProviderContext) -> crate::error::OpenResult<()> {
            Ok(())
        }
        fn stop(&self) {}
        fn supports_class(&self, _class: DeviceClass) -> bool {
            true
        }
    }

    #[test]
    fn runtime_lifecycle() {
        let runtime = Runtime::new();
        runtime.add_provider(Arc::new(DummyProvider));
        assert_eq!(runtime.state(), RuntimeState::Idle);
        runtime.start().unwrap();
        assert_eq!(runtime.state(), RuntimeState::Running);
        runtime.housekeeping_tick();
        assert_eq!(runtime.tick_count(), 1);
        runtime.enter_standby();
        assert_eq!(runtime.state(), RuntimeState::Standby);
        runtime.resume();
        assert_eq!(runtime.state(), RuntimeState::Running);
        runtime.shutdown();
        assert_eq!(runtime.state(), RuntimeState::Stopped);
        assert!(!runtime.is_running());
    }

    /// Registers one device when started.
    struct OneDevice;

    impl ProviderInfo for OneDevice {
        fn provider_id(&self) -> &str {
            "one"
        }
        fn display_name(&self) -> &str {
            "One device"
        }
        fn version(&self) -> (u16, u16, u16) {
            (0, 1, 0)
        }
    }

    impl DeviceProvider for OneDevice {
        fn start(&self, ctx: &ProviderContext) -> crate::error::OpenResult<()> {
            ctx.register_device(crate::device::DeviceDescriptor {
                id: DeviceId::INVALID,
                class: DeviceClass::HeadMountedDisplay,
                serial: "ONE".into(),
                model: "m".into(),
                manufacturer: "f".into(),
                tracking_system: "t".into(),
                provider: "one".into(),
                firmware: "0".into(),
                interfaces: vec![],
                autospawn: true,
                handedness: None,
                appearance: Default::default(),
            })?;
            Ok(())
        }
        fn stop(&self) {}
        fn supports_class(&self, _class: DeviceClass) -> bool {
            true
        }
    }

    #[test]
    fn providers_come_and_go_while_running() {
        let runtime = Runtime::new();
        runtime.start().unwrap();
        runtime.add_provider(Arc::new(OneDevice));
        let first = runtime.registry().get_by_serial("ONE").expect("started at once");
        assert_eq!(first.tracked_index(), Some(0));
        assert!(runtime.remove_provider("one"));
        assert!(runtime.registry().is_empty());
        assert!(!runtime.remove_provider("one"));
        // The next headset is device 0 again.
        runtime.add_provider(Arc::new(OneDevice));
        assert_eq!(runtime.registry().get_by_index(0).unwrap().descriptor().serial, "ONE");
    }

    #[test]
    fn stalled_devices_are_marked_disconnected() {
        let clock = crate::time::ManualClock::new();
        let runtime = Runtime::with_clock(Arc::new(clock.clone()));
        runtime.start().unwrap();
        runtime.registry.events().publish(RuntimeEvent::ShuttingDown);
        let entry = runtime
            .registry
            .register(
                crate::device::DeviceDescriptor {
                    id: DeviceId::INVALID,
                    class: DeviceClass::Controller,
                    serial: "STALE".into(),
                    model: "m".into(),
                    manufacturer: "f".into(),
                    tracking_system: "t".into(),
                    provider: "p".into(),
                    firmware: "0".into(),
                    interfaces: vec![],
                    autospawn: true,
                    handedness: None,
                    appearance: Default::default(),
                },
                Timestamp::from_ns(0),
            )
            .unwrap();
        // Advance the manual clock far past the 1s stall threshold.
        clock.advance_secs(2.0);
        runtime.housekeeping_tick();
        assert!(!entry.connected());
    }

    /// Takes two seconds for each turn.
    struct Slow(crate::time::ManualClock);

    impl ProviderInfo for Slow {
        fn provider_id(&self) -> &str {
            "slow"
        }
        fn display_name(&self) -> &str {
            "Slow"
        }
        fn version(&self) -> (u16, u16, u16) {
            (0, 1, 0)
        }
    }

    impl DeviceProvider for Slow {
        fn start(&self, _ctx: &ProviderContext) -> crate::error::OpenResult<()> {
            Ok(())
        }
        fn stop(&self) {}
        fn supports_class(&self, _class: DeviceClass) -> bool {
            true
        }
        fn poll(&self, _ctx: &ProviderContext, _budget: Duration) {
            self.0.advance_secs(2.0);
        }
    }

    #[test]
    fn a_slow_provider_doesnt_make_the_devices_of_others_look_stalled() {
        let clock = crate::time::ManualClock::new();
        let runtime = Runtime::with_clock(Arc::new(clock.clone()));
        runtime.start().unwrap();
        runtime.add_provider(Arc::new(OneDevice));
        runtime.add_provider(Arc::new(Slow(clock)));
        let entry = runtime.registry().get_by_serial("ONE").unwrap();
        runtime.housekeeping_tick();
        assert!(entry.connected(), "it had no turn since");
        runtime.housekeeping_tick();
        assert!(!entry.connected(), "it had one and said nothing");
    }
}