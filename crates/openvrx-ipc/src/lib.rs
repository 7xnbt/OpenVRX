//! IPC between the OpenVRX daemon, the desktop UI, the CLI tools and the
//! compatibility shims (OpenVR/OpenXR applications run against this endpoint).
//!
//! The crate has three layers:
//!
//! 1. [`protocol`] — the wire format (framed JSON, versioned handshake).
//! 2. [`transport`] — the platform connection (named pipe on Windows, Unix
//!    domain socket elsewhere).
//! 3. [`server`]/[`client`] — request/response services and the client used by
//!    everything that talks to the daemon.
//!
//! VR applications use two more: [`session`], what they ask of the runtime
//! over the pipe, and [`shared`], the shared memory for everything that
//! happens each frame.
//!
//! ```text
//! openvrx-ui ┐
//! openvrxctl ├─► Client ──► [pipe|socket] ──► Listener ──► Service (daemon)
//! shims ─────┘                                       │
//!                                             Subscribers (event fan-out)
//! ```

pub mod client;
#[cfg(target_os = "linux")]
pub mod descriptors;
pub mod events;
#[cfg(target_os = "linux")]
pub mod finished;
pub mod formats;
pub mod console;
pub mod headset_tracker;
pub mod launch;
pub mod overlay;
pub mod protocol;
pub mod registered;
pub mod requests;
pub mod room;
pub mod server;
pub mod session;
pub mod setting;
pub mod shared;
pub mod status;
pub mod switching;
pub mod tools;
pub mod transport;
pub mod turn_off;

pub use client::{connect_with_timeout, Client, Subscription};
pub use protocol::{
    decode, encode, BenchmarkLine, ClientKind, ClientSummary, Endpoint, Hello, HelloAck,
    IpcMessage, LeftOutDriver, NativeDriverSummary, ProviderSummary, Request, Response, RuntimeInfo,
    TimingSample, HEADER_BYTES, MAX_FRAME_BYTES, PROTOCOL_VERSION,
};
pub use server::{serve, ClientIdentity, Clients, ServerHub, Service, Subscribers};
pub use transport::{connect, Listener, TransportError};
/// Re-export so daemons can implement [`Service`] without naming the dependency.
pub use async_trait;
