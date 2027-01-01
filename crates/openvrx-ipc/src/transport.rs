//! Stream transport: a reliable framed connection to the daemon.
//!
//! On Windows this is a named pipe (`tokio::net::windows::named_pipe`); on
//! Linux/macOS a Unix domain socket.  Both implement `AsyncRead + AsyncWrite`,
//! so the framing code above is identical on every platform.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::{encode, Endpoint, HEADER_BYTES, MAX_FRAME_BYTES};

/// Errors the transport reports.
#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    /// The connection attempt failed.
    #[error("cannot connect to {endpoint}: {source}")]
    Connect {
        /// Where we tried to connect.
        endpoint: Endpoint,
        /// Underlying I/O error.
        source: io::Error,
    },
    /// The server could not listen.
    #[error("cannot listen on {endpoint}: {source}")]
    Listen {
        /// Where we tried to listen.
        endpoint: Endpoint,
        /// Underlying I/O error.
        source: io::Error,
    },
    /// Accepting a connection failed.
    #[error("cannot accept a connection: {0}")]
    Accept(io::Error),
    /// Reading from the connection failed.
    #[error("connection read failed: {0}")]
    Read(io::Error),
    /// Writing to the connection failed.
    #[error("connection write failed: {0}")]
    Write(io::Error),
    /// A whole message arrived, but it makes no sense.  The next one may, so
    /// the connection can go on.
    #[error("a message cannot be understood: {reason}")]
    Undecodable {
        /// Number of the request it was, if that much is clear.
        request: Option<u32>,
        /// It was the request of an application.
        app: bool,
        /// What is wrong with it.
        reason: String,
    },
}

/// A connected client stream (platform specific).
#[derive(Debug)]
pub enum ClientStream {
    /// Unix domain socket client.
    #[cfg(unix)]
    Unix(tokio::net::UnixStream),
    /// Named pipe client (Windows).
    #[cfg(windows)]
    Pipe(tokio::net::windows::named_pipe::NamedPipeClient),
}

/// A connected server stream (platform specific).
#[derive(Debug)]
pub enum ServerStream {
    /// Unix domain socket connection.
    #[cfg(unix)]
    Unix(tokio::net::UnixStream),
    /// Named pipe connection (Windows).
    #[cfg(windows)]
    Pipe(tokio::net::windows::named_pipe::NamedPipeServer),
}

impl ServerStream {
    /// Process id of the client, as the operating system knows it.
    pub fn client_pid(&self) -> Option<u32> {
        match self {
            #[cfg(unix)]
            // 0 is one that this process can't see, such as in a container.
            ServerStream::Unix(stream) => stream.peer_cred().ok()?.pid().and_then(|pid| u32::try_from(pid).ok()).filter(|pid| *pid != 0),
            #[cfg(windows)]
            ServerStream::Pipe(stream) => {
                use std::os::windows::io::AsRawHandle;
                let mut pid = 0;
                // SAFETY: the pipe handle is valid while `stream` lives.
                let ok = unsafe {
                    windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId(stream.as_raw_handle() as _, &mut pid)
                };
                (ok != 0 && pid != 0).then_some(pid)
            }
        }
    }
}

impl AsyncRead for ClientStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            ClientStream::Unix(stream) => Pin::new(stream).poll_read(cx, buf),
            #[cfg(windows)]
            ClientStream::Pipe(stream) => Pin::new(stream).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for ClientStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            #[cfg(unix)]
            ClientStream::Unix(stream) => Pin::new(stream).poll_write(cx, buf),
            #[cfg(windows)]
            ClientStream::Pipe(stream) => Pin::new(stream).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            ClientStream::Unix(stream) => Pin::new(stream).poll_flush(cx),
            #[cfg(windows)]
            ClientStream::Pipe(stream) => Pin::new(stream).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            ClientStream::Unix(stream) => Pin::new(stream).poll_shutdown(cx),
            #[cfg(windows)]
            ClientStream::Pipe(stream) => Pin::new(stream).poll_shutdown(cx),
        }
    }
}

impl AsyncRead for ServerStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            ServerStream::Unix(stream) => Pin::new(stream).poll_read(cx, buf),
            #[cfg(windows)]
            ServerStream::Pipe(stream) => Pin::new(stream).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for ServerStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            #[cfg(unix)]
            ServerStream::Unix(stream) => Pin::new(stream).poll_write(cx, buf),
            #[cfg(windows)]
            ServerStream::Pipe(stream) => Pin::new(stream).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            ServerStream::Unix(stream) => Pin::new(stream).poll_flush(cx),
            #[cfg(windows)]
            ServerStream::Pipe(stream) => Pin::new(stream).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            ServerStream::Unix(stream) => Pin::new(stream).poll_shutdown(cx),
            #[cfg(windows)]
            ServerStream::Pipe(stream) => Pin::new(stream).poll_shutdown(cx),
        }
    }
}

/// Connect to the daemon at `endpoint`.
pub async fn connect(endpoint: &Endpoint) -> Result<ClientStream, TransportError> {
    match endpoint {
        #[cfg(unix)]
        Endpoint::Unix(path) => {
            let stream = tokio::net::UnixStream::connect(path)
                .await
                .map_err(|source| TransportError::Connect {
                    endpoint: endpoint.clone(),
                    source,
                })?;
            Ok(ClientStream::Unix(stream))
        }
        #[cfg(windows)]
        Endpoint::NamedPipe(name) => {
            // "Busy" only means that the server hasn't prepared the pipe for
            // the next client yet, which takes it a moment.
            const ERROR_PIPE_BUSY: i32 = 231;
            let mut attempt = 0;
            loop {
                let opened = tokio::net::windows::named_pipe::ClientOptions::new().read(true).write(true).open(name);
                match opened {
                    Ok(stream) => break Ok(ClientStream::Pipe(stream)),
                    Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempt < 50 => {
                        attempt += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                    Err(source) => break Err(TransportError::Connect { endpoint: endpoint.clone(), source }),
                }
            }
        }
        #[allow(unreachable_patterns)]
        _ => Err(TransportError::Connect {
            endpoint: endpoint.clone(),
            source: io::Error::new(
                io::ErrorKind::Unsupported,
                "endpoint kind not available on this platform",
            ),
        }),
    }
}

/// A listening endpoint.
pub struct Listener {
    endpoint: Endpoint,
    #[cfg(unix)]
    listener: tokio::net::UnixListener,
    /// Where programs fetch textures.  Before the claim, which it needs.
    #[cfg(target_os = "linux")]
    _offers: crate::descriptors::Offers,
    /// Locked as long as this listener is there.
    #[cfg(unix)]
    _claim: std::fs::File,
    #[cfg(windows)]
    listener: std::sync::Arc<std::sync::Mutex<tokio::net::windows::named_pipe::NamedPipeServer>>,
    #[cfg(windows)]
    pipe_name: String,
}

/// Create one named pipe server instance for `name`.
///
/// The first instance is created with `FILE_FLAG_FIRST_PIPE_INSTANCE`: if
/// another daemon already owns the pipe, binding fails instead of two
/// runtimes silently sharing one endpoint.
#[cfg(windows)]
fn create_pipe_server(
    name: &str,
    first: bool,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    tokio::net::windows::named_pipe::ServerOptions::new()
        .first_pipe_instance(first)
        .access_inbound(true)
        .access_outbound(true)
        // Multiple instances so several clients (UI + apps) can connect.
        .max_instances(PIPE_MAX_INSTANCES)
        .create(name)
}

/// Claim the socket `path` for this process, by a lock on a file beside it:
/// if another daemon already owns the socket, binding fails instead of taking
/// it away from that one.  The system lets go of the lock when a process ends,
/// however it ends.
#[cfg(unix)]
fn claim_socket(path: &std::path::Path) -> io::Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    if let Some(parent) = path.parent() {
        // Other users have no business in there.
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?;
    }
    let mut beside = path.as_os_str().to_owned();
    beside.push(".lock");
    let file = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(beside)?;
    // SAFETY: the descriptor is open as long as `file` lives.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(file);
    }
    let error = io::Error::last_os_error();
    match error.kind() {
        io::ErrorKind::WouldBlock => Err(io::Error::new(io::ErrorKind::AddrInUse, "another OpenVRX runtime listens there")),
        _ => Err(error),
    }
}

/// Maximum simultaneous named pipe instances (UI, apps, drivers).
#[cfg(windows)]
const PIPE_MAX_INSTANCES: usize = 64;

impl Listener {
    /// Bind the endpoint, removing a stale socket file first on Unix.
    pub async fn bind(endpoint: &Endpoint) -> Result<Self, TransportError> {
        match endpoint {
            #[cfg(unix)]
            Endpoint::Unix(path) => {
                let failed = |source| TransportError::Listen { endpoint: endpoint.clone(), source };
                let claim = claim_socket(path).map_err(failed)?;
                // Whoever left a socket behind is gone, and it would make
                // binding fail forever.
                match std::fs::remove_file(path) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(failed(error)),
                    _ => {}
                }
                let listener = tokio::net::UnixListener::bind(path).map_err(failed)?;
                std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).map_err(failed)?;
                Ok(Self {
                    endpoint: endpoint.clone(),
                    listener,
                    #[cfg(target_os = "linux")]
                    _offers: crate::descriptors::Offers::open_for_runtime(path).map_err(failed)?,
                    _claim: claim,
                })
            }
            #[cfg(windows)]
            Endpoint::NamedPipe(name) => {
                // Named pipes are instances: every accepted client needs its
                // own server instance, so the first one is created here and
                // `accept` replaces it with the next.
                let listener = create_pipe_server(name, true).map_err(|source| TransportError::Listen {
                    endpoint: endpoint.clone(),
                    source,
                })?;
                Ok(Self {
                    endpoint: endpoint.clone(),
                    listener: std::sync::Arc::new(std::sync::Mutex::new(listener)),
                    pipe_name: name.clone(),
                })
            }
            #[allow(unreachable_patterns)]
            _ => Err(TransportError::Listen {
                endpoint: endpoint.clone(),
                source: io::Error::new(
                    io::ErrorKind::Unsupported,
                    "endpoint kind not available on this platform",
                ),
            }),
        }
    }

    /// The endpoint this listener is bound to.
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Accept one connection (per instance; named pipes need one server
    /// instance per client, so callers spawn a new listener state each time).
    #[cfg(unix)]
    pub async fn accept(&self) -> Result<ServerStream, TransportError> {
        loop {
            let (stream, _addr) = self.listener.accept().await.map_err(TransportError::Accept)?;
            // The runtime starts programs and moves files for this user, so
            // it does that for nobody else.  Root may do everything anyway.
            // SAFETY: the call has no arguments and can't fail.
            let own = unsafe { libc::geteuid() };
            match stream.peer_cred() {
                Ok(peer) if peer.uid() == own || peer.uid() == 0 => return Ok(ServerStream::Unix(stream)),
                Ok(peer) => tracing::warn!(user = peer.uid(), "a program of another user was turned away"),
                Err(error) => tracing::warn!(%error, "a program was turned away, because nobody knows whose it is"),
            }
        }
    }

    /// Accept one pipe connection (Windows: waits for a client to connect to
    /// this pipe instance, then prepares the next instance for the following
    /// client).
    #[cfg(windows)]
    pub async fn accept(&self) -> Result<ServerStream, TransportError> {
        // Take the current instance out, install a fresh one for the next
        // client, then wait for a client to connect to the taken instance.
        let next = create_pipe_server(&self.pipe_name, false).map_err(TransportError::Accept)?;
        let instance = std::mem::replace(&mut *self.listener.lock().unwrap(), next);
        instance.connect().await.map_err(TransportError::Accept)?;
        Ok(ServerStream::Pipe(instance))
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        // Nobody can connect any more, and so nobody should find it.  The
        // claim on it ends after this.
        if let Endpoint::Unix(path) = &self.endpoint {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Read one framed message from any async stream.
pub async fn read_message<S>(stream: &mut S) -> Result<Option<super::IpcMessage>, TransportError>
where
    S: AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut header = [0u8; HEADER_BYTES];
    let read = match stream.read_exact(&mut header).await {
        Ok(_) => header.len(),
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(TransportError::Read(err)),
    };
    debug_assert_eq!(read, header.len());
    let length = u32::from_le_bytes(header) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(TransportError::Read(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame length {length} exceeds the limit"),
        )));
    }
    let mut payload = vec![0u8; length];
    stream
        .read_exact(&mut payload)
        .await
        .map_err(TransportError::Read)?;
    match serde_json::from_slice(&payload) {
        Ok(message) => Ok(Some(message)),
        Err(error) => {
            let envelope: serde_json::Value = serde_json::from_slice(&payload).unwrap_or_default();
            let request = envelope.get("id").and_then(|id| id.as_u64()).and_then(|id| u32::try_from(id).ok());
            Err(TransportError::Undecodable { request, app: envelope.get("app").is_some(), reason: error.to_string() })
        }
    }
}

/// Write one framed message to any async stream.
pub async fn write_message<S>(
    stream: &mut S,
    message: &super::IpcMessage,
) -> Result<(), TransportError>
where
    S: AsyncWrite + Unpin,
{
    use tokio::io::AsyncWriteExt;
    let frame = encode(message).map_err(|e| TransportError::Write(io::Error::other(e)))?;
    stream
        .write_all(&frame)
        .await
        .map_err(TransportError::Write)?;
    stream.flush().await.map_err(TransportError::Write)?;
    Ok(())
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unix_round_trip() {
        let dir = std::env::temp_dir().join("openvrx-ipc-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.sock");
        let _ = std::fs::remove_file(&path);
        let listener = Listener::bind(&Endpoint::Unix(path.clone())).await.unwrap();
        let server = tokio::spawn(async move {
            let stream = listener.accept().await.unwrap();
            (stream, listener)
        });
        let mut client = connect(&Endpoint::Unix(path)).await.unwrap();
        let (mut server_stream, listener) = server.await.unwrap();
        // Drop the listener handle so the socket file is not kept alive.
        drop(listener);
        let message = super::super::IpcMessage::Hello(super::super::Hello {
            protocol_version: super::super::PROTOCOL_VERSION,
            client: super::super::ClientKind::ControlPanel,
            app_key: String::new(),
        });
        write_message(&mut client, &message).await.unwrap();
        let received = read_message(&mut server_stream).await.unwrap().unwrap();
        assert_eq!(received, message);
        let ok = super::super::IpcMessage::Response {
            id: 1,
            response: super::super::Response::Ok,
        };
        write_message(&mut server_stream, &ok).await.unwrap();
        let response = read_message(&mut client).await.unwrap().unwrap();
        assert_eq!(response, ok);
    }
}