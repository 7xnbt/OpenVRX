//! Pairing controllers and trackers with the radio dongles of SteamVR's
//! `lighthouse` driver, the way SteamVR's "Pair controller" does it: the
//! driver opens a mailbox called `lighthouse_pairing` (`IVRMailbox_002`, see
//! `openvrx_drivers::mailbox`), and is sent
//!
//! * `{"type":"discover_dongles","returnAddress":…}`, answered by
//!   `{"type":"discover_dongles_response","isPairing":…,"dongles":[…]}`;
//! * `{"type":"start_pairing","returnAddress":…,"serial":<dongle>,
//!   "timeoutSeconds":10,"sendStatusUpdates":true}`, after which it sends
//!   `{"type":"pairing_result","result":"success"|"timeout"|…,
//!   "connectedSerial":…}`.
//!
//! These are the messages of SteamVR's own settings page.  The driver keeps
//! running meanwhile: nothing has to be stopped.

use std::sync::{Arc, Mutex};

use openvrx_drivers::mailbox::{MailboxHandle, Mailboxes};
use openvrx_ipc::tools::{Dongle, PairingResult, PairingStatus};
use openvrx_sessions::lock;
use serde_json::{json, Value};

/// The `lighthouse` driver's mailbox.
pub const DRIVER: &str = "lighthouse_pairing";
/// OpenVRX's own, for the answers.
const MINE: &str = "openvrx_pairing";
/// The longest a dongle may be asked to wait.
const MOST_SECONDS: u32 = 120;

/// Pairing, for the PC app's pairing window.
pub struct Pairing {
    mailboxes: Arc<Mailboxes>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    mine: Option<MailboxHandle>,
    status: PairingStatus,
}

impl Pairing {
    /// With the mailboxes of the runtime's drivers.
    pub fn new(mailboxes: Arc<Mailboxes>) -> Self {
        Self { mailboxes, state: Mutex::default() }
    }

    /// How it goes; asks the driver for its dongles again, so the next look
    /// has them fresh.
    pub fn status(&self) -> PairingStatus {
        let mut state = lock(&self.state);
        self.read_answers(&mut state);
        if state.status.available {
            if let Err(problem) = self.send(&mut state, |me| json!({ "type": "discover_dongles", "returnAddress": me })) {
                state.status.problem = Some(problem);
            }
        }
        state.status.clone()
    }

    /// Have a dongle wait for a device in pairing mode.
    pub fn start(&self, dongle: &str, seconds: u32) -> Result<PairingStatus, String> {
        let mut state = lock(&self.state);
        self.read_answers(&mut state);
        if !state.status.available {
            return Err(not_running());
        }
        if !state.status.dongles.is_empty() && !state.status.dongles.iter().any(|known| known.serial == dongle) {
            return Err(format!("the lighthouse driver has no dongle {dongle}"));
        }
        let seconds = seconds.clamp(1, MOST_SECONDS);
        self.send(&mut state, |me| start_message(me, dongle, seconds))?;
        tracing::info!(dongle, seconds, "the lighthouse driver was asked to pair a device");
        state.status.pairing = true;
        state.status.result = None;
        state.status.problem = None;
        for known in &mut state.status.dongles {
            known.is_pairing = known.serial == dongle;
        }
        Ok(state.status.clone())
    }

    /// Take what the driver sent, and see whether it is still there.
    fn read_answers(&self, state: &mut State) {
        state.status.available = self.mailboxes.exists(DRIVER);
        if !state.status.available {
            state.status.dongles.clear();
            state.status.pairing = false;
            state.status.problem = None;
            return;
        }
        let Some(mine) = state.mine.filter(|mine| self.mailboxes.name(*mine).is_some()) else { return };
        loop {
            match self.mailboxes.take(mine) {
                Ok(Some(message)) => {
                    if let Err(problem) = apply(&mut state.status, &message) {
                        tracing::warn!(problem, "an answer of the lighthouse driver wasn't understood");
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    state.mine = None;
                    state.status.problem = Some(format!("OpenVRX's mailbox for pairing was lost: {error}"));
                    break;
                }
            }
        }
    }

    /// Send the driver a message, from OpenVRX's mailbox, which is opened
    /// the first time.
    fn send(&self, state: &mut State, message: impl FnOnce(&str) -> Value) -> Result<(), String> {
        let mine = match state.mine.filter(|mine| self.mailboxes.name(*mine).is_some()) {
            Some(mine) => mine,
            None => {
                let mine = self.mailboxes.open(MINE).map_err(|error| format!("OpenVRX's mailbox for pairing can't be opened: {error}"))?;
                state.mine = Some(mine);
                mine
            }
        };
        let text = message(MINE).to_string();
        self.mailboxes.send(mine, DRIVER, &text).map_err(|error| match self.mailboxes.exists(DRIVER) {
            false => not_running(),
            true => format!("the lighthouse driver can't be asked: {error}"),
        })
    }
}

fn not_running() -> String {
    "SteamVR's lighthouse driver isn't running, and only it pairs controllers and trackers".to_owned()
}

/// The message that starts pairing, as SteamVR's settings send it.
fn start_message(me: &str, dongle: &str, seconds: u32) -> Value {
    json!({
        "type": "start_pairing",
        "returnAddress": me,
        "serial": dongle,
        "timeoutSeconds": seconds,
        "sendStatusUpdates": true,
    })
}

/// Take in a message of the driver.
fn apply(status: &mut PairingStatus, message: &str) -> Result<(), String> {
    let value: Value = serde_json::from_str(message).map_err(|error| format!("{error}: {message}"))?;
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    match value.get("type").and_then(Value::as_str) {
        Some("discover_dongles_response") => {
            let dongles = value.get("dongles").and_then(Value::as_array).ok_or_else(|| format!("no dongles in {message}"))?;
            status.dongles = dongles
                .iter()
                .map(|dongle| Dongle {
                    serial: text(dongle, "serial"),
                    connected_serial: text(dongle, "connectedSerial"),
                    firmware_version: match dongle.get("firmwareVersion") {
                        Some(Value::String(version)) => version.clone(),
                        Some(Value::Null) | None => String::new(),
                        Some(other) => other.to_string(),
                    },
                    expected_controller_type: text(dongle, "expectedControllerType"),
                    is_pairing: dongle.get("isPairing").and_then(Value::as_bool).unwrap_or(false),
                })
                .filter(|dongle| !dongle.serial.is_empty())
                .collect();
            let any = status.dongles.iter().any(|dongle| dongle.is_pairing);
            status.pairing = value.get("isPairing").and_then(Value::as_bool).unwrap_or(any) || any;
            Ok(())
        }
        Some("pairing_result") => {
            status.pairing = false;
            for dongle in &mut status.dongles {
                dongle.is_pairing = false;
            }
            let result = PairingResult { result: text(&value, "result"), connected_serial: text(&value, "connectedSerial") };
            tracing::info!(result = result.result, device = result.connected_serial, "pairing ended");
            status.result = Some(result);
            Ok(())
        }
        Some(other) => Err(format!("a message of the type {other}")),
        None => Err(format!("a message without a type: {message}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands in for the driver: opens its mailbox as it does.
    fn driver(mailboxes: &Mailboxes) -> MailboxHandle {
        mailboxes.open(DRIVER).unwrap()
    }

    fn answer(mailboxes: &Mailboxes, from: MailboxHandle, message: Value) {
        mailboxes.send(from, MINE, &message.to_string()).unwrap();
    }

    #[test]
    fn without_the_lighthouse_driver_nothing_can_be_paired() {
        let pairing = Pairing::new(Arc::default());
        let status = pairing.status();
        assert!(!status.available);
        assert_eq!(pairing.start("D1", 10).unwrap_err(), not_running());
    }

    #[test]
    fn dongles_are_asked_for_and_pairing_is_started_as_steamvr_does() {
        let mailboxes = Arc::new(Mailboxes::default());
        let lighthouse = driver(&mailboxes);
        let pairing = Pairing::new(Arc::clone(&mailboxes));

        assert!(pairing.status().available);
        let asked: Value = serde_json::from_str(&mailboxes.take(lighthouse).unwrap().unwrap()).unwrap();
        assert_eq!(asked, json!({ "type": "discover_dongles", "returnAddress": MINE }));

        answer(
            &mailboxes,
            lighthouse,
            json!({ "type": "discover_dongles_response", "isPairing": false, "dongles": [
                { "serial": "D1", "connectedSerial": "LHR-1", "firmwareVersion": "1532585738", "expectedControllerType": "", "isPairing": false },
                { "serial": "D2", "connectedSerial": "", "firmwareVersion": 5, "isPairing": false },
            ]}),
        );
        let status = pairing.status();
        assert_eq!(status.dongles.len(), 2);
        assert_eq!(status.dongles[0].connected_serial, "LHR-1");
        assert_eq!(status.dongles[1].firmware_version, "5");
        assert!(!status.pairing);

        assert!(pairing.start("D9", 10).is_err(), "no such dongle");
        while mailboxes.take(lighthouse).unwrap().is_some() {}
        let status = pairing.start("D2", 10).unwrap();
        assert!(status.pairing && status.dongles[1].is_pairing && !status.dongles[0].is_pairing);
        let asked: Value = serde_json::from_str(&mailboxes.take(lighthouse).unwrap().unwrap()).unwrap();
        assert_eq!(asked, json!({ "type": "start_pairing", "returnAddress": MINE, "serial": "D2", "timeoutSeconds": 10, "sendStatusUpdates": true }));

        answer(&mailboxes, lighthouse, json!({ "type": "pairing_result", "result": "success", "connectedSerial": "LHR-2" }));
        let status = pairing.status();
        assert!(!status.pairing);
        assert_eq!(status.result.as_ref().unwrap().words(), "Paired with LHR-2.");
    }

    #[test]
    fn when_the_driver_goes_its_dongles_go_too() {
        let mailboxes = Arc::new(Mailboxes::default());
        let lighthouse = driver(&mailboxes);
        let pairing = Pairing::new(Arc::clone(&mailboxes));
        pairing.status();
        answer(&mailboxes, lighthouse, json!({ "type": "discover_dongles_response", "isPairing": true, "dongles": [{ "serial": "D1", "isPairing": true }] }));
        assert!(pairing.status().pairing);
        mailboxes.close(lighthouse).unwrap();
        let status = pairing.status();
        assert!(!status.available && status.dongles.is_empty() && !status.pairing);
    }

    #[test]
    fn strange_messages_change_nothing() {
        let mut status = PairingStatus::default();
        assert!(apply(&mut status, "not json").is_err());
        assert!(apply(&mut status, r#"{"type":"something_else"}"#).is_err());
        assert!(apply(&mut status, r#"{"dongles":[]}"#).is_err());
        assert!(apply(&mut status, r#"{"type":"discover_dongles_response"}"#).is_err());
        assert_eq!(status, PairingStatus::default());
    }
}
