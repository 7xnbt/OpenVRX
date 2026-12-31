//! Requests and answers over the runtime's pipe, which is a Unix socket on Linux.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use openvrx_ipc::protocol::{decode, encode, ClientKind, Hello, HelloAck, IpcMessage, Request, Response, PROTOCOL_VERSION};

use crate::pipe::Pipe;
use crate::ClientError;

/// Lock a mutex even if a thread panicked while it had it: the data behind
/// every mutex of this crate is valid at any time, and a game should not
/// follow one of its threads into the abyss.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A connection to the runtime.  Requests of several threads take turns.
#[derive(Debug)]
pub struct Connection {
    state: Mutex<State>,
    broken: AtomicBool,
    server_pid: u32,
}

#[derive(Debug)]
struct State {
    pipe: Pipe,
    next_id: u32,
    /// What was read of the next message.
    received: Vec<u8>,
}

impl State {
    fn receive(&mut self, deadline: Instant) -> Result<IpcMessage, ClientError> {
        loop {
            match decode(&self.received) {
                Ok(Some((message, used))) => {
                    self.received.drain(..used);
                    return Ok(message);
                }
                Ok(None) => {}
                Err(error) => return Err(ClientError::Disconnected(error.to_string())),
            }
            let old = self.received.len();
            self.received.resize(old + 16 * 1024, 0);
            let read = self.pipe.read(&mut self.received[old..], deadline);
            self.received.truncate(old + read.as_ref().copied().unwrap_or(0));
            match read {
                Ok(0) => return Err(ClientError::Disconnected("the runtime closed the connection".into())),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::TimedOut => return Err(ClientError::Timeout),
                Err(error) => return Err(ClientError::Disconnected(error.to_string())),
            }
        }
    }
}

impl Connection {
    /// Connect to the pipe `name` and introduce the program.
    pub fn open(name: &str, client: ClientKind, app_key: &str, deadline: Instant) -> Result<(Self, HelloAck), ClientError> {
        let pipe = Pipe::connect(name, deadline).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => ClientError::NotRunning,
            _ => ClientError::Disconnected(format!("cannot open {name}: {error}")),
        })?;
        let server_pid = pipe.server_pid().unwrap_or(0);
        let hello = Hello { protocol_version: PROTOCOL_VERSION, client, app_key: app_key.to_owned() };
        let frame = encode(&IpcMessage::Hello(hello)).map_err(|e| ClientError::Disconnected(e.to_string()))?;
        pipe.write_all(&frame, deadline).map_err(|e| ClientError::Disconnected(e.to_string()))?;
        let mut state = State { pipe, next_id: 0, received: Vec::new() };
        let ack = match state.receive(deadline)? {
            IpcMessage::HelloAck(ack) => ack,
            other => return Err(ClientError::Incompatible(format!("the runtime answered the greeting with {other:?}"))),
        };
        if let Some(error) = ack.error {
            return Err(ClientError::Incompatible(error));
        }
        Ok((Self { state: Mutex::new(state), broken: AtomicBool::new(false), server_pid }, ack))
    }

    /// Process id of the runtime, 0 when the system doesn't tell.
    pub fn server_pid(&self) -> u32 {
        self.server_pid
    }

    /// True once the connection can't be used any more.
    pub fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Acquire)
    }

    /// Ask something and wait for the answer.
    pub fn request(&self, request: Request, timeout: Duration) -> Result<Response, ClientError> {
        if self.is_broken() {
            return Err(ClientError::Disconnected("the runtime has ended".into()));
        }
        let deadline = Instant::now() + timeout;
        let result = self.exchange(request, deadline);
        match &result {
            Err(ClientError::Disconnected(reason)) => {
                if !self.broken.swap(true, Ordering::AcqRel) {
                    tracing::warn!(%reason, "lost the connection to the runtime");
                }
            }
            Err(error) => tracing::warn!(%error, "a request to the runtime failed"),
            Ok(_) => {}
        }
        result
    }

    fn exchange(&self, request: Request, deadline: Instant) -> Result<Response, ClientError> {
        let mut state = lock(&self.state);
        state.next_id = state.next_id.wrapping_add(1).max(1);
        let id = state.next_id;
        let frame = encode(&IpcMessage::Request { id, request }).map_err(|e| ClientError::Disconnected(e.to_string()))?;
        // After half a request nothing more can be said on this connection.
        state.pipe.write_all(&frame, deadline).map_err(|e| ClientError::Disconnected(e.to_string()))?;
        loop {
            match state.receive(deadline)? {
                IpcMessage::Response { id: got, response } if got == id => return Ok(response),
                // The late answer to a request that was given up.
                other => tracing::debug!(?other, "skipped a message"),
            }
        }
    }
}
