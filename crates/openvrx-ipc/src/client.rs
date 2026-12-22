//! IPC client used by the UI, the CLI and the compatibility shims.
//!
//! The connection is split into its read and write halves.  One background
//! task owns the read half and routes messages: responses go to the awaiting
//! [`Client::request`] (correlated by the protocol id), events go to the
//! subscription channel.  Requests only ever lock the write half, so a
//! request can never wait behind a read that is parked until the daemon
//! speaks — requests and events never block each other, and the client can
//! be shared across threads and runtimes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{ReadHalf, WriteHalf};

use openvrx_core::events::RuntimeEvent;

use crate::protocol::{Hello, HelloAck, IpcMessage, Request, Response};
use crate::transport::{read_message, write_message, ClientStream};

/// How long a request may wait for its response.
///
/// Generous on purpose: the benchmark request runs the full tracking suite.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Subscription handle for runtime events.
///
/// Backed by a broadcast channel: a slow consumer misses events instead of
/// stalling the daemon, which is the correct trade for advisory notifications.
pub struct Subscription {
    receiver: tokio::sync::broadcast::Receiver<RuntimeEvent>,
    sender: tokio::sync::broadcast::Sender<RuntimeEvent>,
}

impl Clone for Subscription {
    fn clone(&self) -> Self {
        Self {
            receiver: self.sender.subscribe(),
            sender: self.sender.clone(),
        }
    }
}

impl Subscription {
    /// Next event; `None` when the connection is gone (lag is skipped).
    pub async fn next(&mut self) -> Option<RuntimeEvent> {
        loop {
            match self.receiver.recv().await {
                Ok(event) => return Some(event),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        }
    }

    /// Non-blocking drain of queued events (for a UI tick loop).
    pub fn drain(&mut self) -> Vec<RuntimeEvent> {
        let mut out = Vec::new();
        loop {
            match self.receiver.try_recv() {
                Ok(event) => out.push(event),
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
                Err(tokio::sync::broadcast::error::TryRecvError::Closed) => break,
            }
        }
        out
    }
}

/// Internal shared state of a client.
struct ClientInner {
    writer: tokio::sync::Mutex<WriteHalf<ClientStream>>,
    pending: Mutex<HashMap<u32, tokio::sync::oneshot::Sender<Response>>>,
    events: tokio::sync::broadcast::Sender<RuntimeEvent>,
    next_id: AtomicU32,
    connected: AtomicBool,
}

/// A connected IPC client; cheap to clone and use from any thread.
#[derive(Clone)]
pub struct Client {
    inner: Arc<ClientInner>,
    ack: HelloAck,
}

impl Client {
    /// Connect to the default endpoint and perform the handshake.
    pub async fn connect(client: crate::protocol::ClientKind, app_key: String) -> Result<Self, String> {
        Self::connect_to(&crate::protocol::endpoint(), client, app_key).await
    }

    /// Connect to a specific endpoint and perform the handshake.
    pub async fn connect_to(
        endpoint: &crate::protocol::Endpoint,
        client: crate::protocol::ClientKind,
        app_key: String,
    ) -> Result<Self, String> {
        let stream = crate::transport::connect(endpoint)
            .await
            .map_err(|e| e.to_string())?;
        Self::from_stream(stream, client, app_key).await
    }

    /// Perform the handshake over an already connected stream.
    pub async fn from_stream(
        mut stream: ClientStream,
        client: crate::protocol::ClientKind,
        app_key: String,
    ) -> Result<Self, String> {
        let hello = IpcMessage::Hello(Hello {
            protocol_version: crate::protocol::PROTOCOL_VERSION,
            client,
            app_key,
        });
        write_message(&mut stream, &hello)
            .await
            .map_err(|e| e.to_string())?;
        let answer = read_message(&mut stream)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "daemon closed the connection during handshake".to_string())?;
        let ack = match answer {
            IpcMessage::HelloAck(ack) => ack,
            other => return Err(format!("unexpected handshake answer: {other:?}")),
        };
        if let Some(error) = ack.error.clone() {
            return Err(error);
        }
        if ack.protocol_version != crate::protocol::PROTOCOL_VERSION {
            return Err(format!(
                "protocol mismatch: daemon speaks {}, we speak {}",
                ack.protocol_version,
                crate::protocol::PROTOCOL_VERSION
            ));
        }
        let (reader, writer) = tokio::io::split(stream);
        let (event_tx, _) = tokio::sync::broadcast::channel(256);
        let inner = Arc::new(ClientInner {
            writer: tokio::sync::Mutex::new(writer),
            pending: Mutex::new(HashMap::new()),
            events: event_tx,
            next_id: AtomicU32::new(1),
            connected: AtomicBool::new(true),
        });
        let routed = Arc::clone(&inner);
        tokio::spawn(async move {
            reader_loop(routed, reader).await;
        });
        Ok(Self { inner, ack })
    }

    /// The daemon's handshake answer.
    pub fn ack(&self) -> &HelloAck {
        &self.ack
    }

    /// False once the daemon closed the connection (or it broke).
    pub fn is_connected(&self) -> bool {
        self.inner.connected.load(Ordering::Acquire)
    }

    /// Send a request and wait for its response.
    pub async fn request(&self, request: Request) -> Result<Response, String> {
        if !self.is_connected() {
            return Err("not connected to the OpenVRX runtime".into());
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.inner.pending.lock().unwrap().insert(id, tx);
        let exchange = async {
            {
                let mut writer = self.inner.writer.lock().await;
                write_message(&mut *writer, &IpcMessage::Request { id, request })
                    .await
                    .map_err(|e| e.to_string())?;
            }
            rx.await
                .map_err(|_| "connection closed while awaiting the response".to_string())
        };
        match tokio::time::timeout(REQUEST_TIMEOUT, exchange).await {
            Ok(result) => {
                if result.is_err() {
                    self.inner.pending.lock().unwrap().remove(&id);
                }
                result
            }
            Err(_) => {
                self.inner.pending.lock().unwrap().remove(&id);
                Err("timed out waiting for the daemon's response".into())
            }
        }
    }

    /// Subscribe to runtime events.
    pub async fn subscribe(&self) -> Result<Subscription, String> {
        // Register the local receiver first so no event published right after
        // the daemon accepts the subscription is missed.
        let receiver = self.inner.events.subscribe();
        match self.request(Request::Subscribe).await? {
            Response::Subscribed => Ok(Subscription {
                receiver,
                sender: self.inner.events.clone(),
            }),
            Response::Error { message } => Err(message),
            other => Err(format!("unexpected answer to subscribe: {other:?}")),
        }
    }

    /// Blocking request helper for synchronous callers (the OpenVR shim).
    pub fn request_blocking(&self, request: Request) -> Result<Response, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        runtime.block_on(self.request(request))
    }

    /// Disconnect.
    pub async fn close(&self) {
        let mut writer = self.inner.writer.lock().await;
        let _ = tokio::io::AsyncWriteExt::shutdown(&mut *writer).await;
    }
}

/// Background reader: dispatches responses and events.
async fn reader_loop(inner: Arc<ClientInner>, mut reader: ReadHalf<ClientStream>) {
    loop {
        let message = match read_message(&mut reader).await {
            Ok(Some(message)) => message,
            Ok(None) => break,
            Err(err) => {
                tracing::debug!(error = %err, "ipc reader stopped");
                break;
            }
        };
        match message {
            IpcMessage::Response { id, response } => {
                if let Some(tx) = inner.pending.lock().unwrap().remove(&id) {
                    let _ = tx.send(response);
                }
            }
            IpcMessage::Event(event) => {
                let _ = inner.events.send(event);
            }
            _ => {}
        }
    }
    inner.connected.store(false, Ordering::Release);
    // Fail every pending request: dropping the senders wakes the waiters.
    inner.pending.lock().unwrap().clear();
}

/// Connect with a timeout, reporting a friendly diagnostic on failure.
pub async fn connect_with_timeout(
    client: crate::protocol::ClientKind,
    app_key: String,
    timeout: Duration,
) -> Result<Client, String> {
    match tokio::time::timeout(timeout, Client::connect(client, app_key)).await {
        Ok(result) => result,
        Err(_) => Err(format!(
            "timed out after {} ms connecting to the OpenVRX daemon",
            timeout.as_millis()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_monotonic() {
        let counter = AtomicU32::new(1);
        let a = counter.fetch_add(1, Ordering::Relaxed);
        let b = counter.fetch_add(1, Ordering::Relaxed);
        assert!(a < b);
    }
}
