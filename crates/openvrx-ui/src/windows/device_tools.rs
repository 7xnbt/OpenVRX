//! What the device tools share: pairing, firmware updates, base stations
//! and the Bluetooth settings all ask the runtime with
//! [`Command::Tool`](crate::backend::Command::Tool), and keep their state
//! here, in the settings' page state, so that the windows and the page can
//! share it.

use std::sync::mpsc;

use openvrx_ipc::tools::{ToolRequest, ToolResponse};

use crate::backend::{Backend, Command};

/// An answer of the runtime to a tool's question.
pub type Answer = Result<Option<ToolResponse>, String>;

/// One question to the runtime at a time, and its answer when it came.
#[derive(Default)]
pub struct Ask {
    reply: Option<mpsc::Receiver<Answer>>,
    /// When it was asked.
    pub since: f64,
}

impl Ask {
    /// A question that is never answered, so that what a test put in place
    /// stays.
    #[cfg(all(test, windows))]
    pub fn unanswered() -> Self {
        let (reply, answer) = mpsc::channel();
        std::mem::forget(reply);
        Self { reply: Some(answer), since: 0.0 }
    }

    /// A question is on its way.
    pub fn busy(&self) -> bool {
        self.reply.is_some()
    }

    /// Ask.  A question still on its way is forgotten.
    pub fn send(&mut self, backend: &Backend, request: ToolRequest, now: f64) {
        let (reply, answer) = mpsc::channel();
        backend.send(Command::Tool { request, reply });
        self.reply = Some(answer);
        self.since = now;
    }

    /// The answer, once it came.
    pub fn answer(&mut self) -> Option<Answer> {
        let reply = self.reply.as_ref()?;
        let answer = match reply.try_recv() {
            Ok(answer) => answer,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("the connection to the runtime ended before it answered".into()),
        };
        self.reply = None;
        Some(answer)
    }
}

/// The state of every device tool.
#[derive(Default)]
pub struct DeviceTools {
    pub pairing: super::pairing::Pairing,
    pub firmware: super::firmware::Firmware,
    pub stations: super::base_stations::Stations,
}

/// What an answer that wasn't expected says.
pub fn unexpected(answer: &Option<ToolResponse>) -> String {
    match answer {
        Some(other) => format!("the runtime answered something else: {other:?}"),
        None => "the runtime answered without the details".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_comes_once_and_a_lost_one_is_an_error() {
        let (tx, rx) = mpsc::channel();
        let mut ask = Ask { reply: Some(rx), since: 0.0 };
        assert!(ask.busy());
        assert!(ask.answer().is_none());
        tx.send(Ok(None)).unwrap();
        assert_eq!(ask.answer(), Some(Ok(None)));
        assert!(!ask.busy() && ask.answer().is_none());

        let (tx, rx) = mpsc::channel::<Answer>();
        let mut ask = Ask { reply: Some(rx), since: 0.0 };
        drop(tx);
        assert!(ask.answer().unwrap().is_err());
    }
}
