//! A small HTTP server on this PC, for tests.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What it answers for a path.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u32,
    pub location: Option<String>,
    pub bytes: Vec<u8>,
    /// The connection ends after this many bytes, though it said there are
    /// more.
    pub cut_off_after: Option<usize>,
    /// Bytes are sent in pieces of 64 KB, with this long between them.
    pub pause: Duration,
}

impl Reply {
    pub fn of(bytes: impl Into<Vec<u8>>) -> Reply {
        Reply { status: 200, location: None, bytes: bytes.into(), cut_off_after: None, pause: Duration::ZERO }
    }

    pub fn to(location: &str) -> Reply {
        Reply { status: 302, location: Some(location.into()), ..Reply::of("") }
    }
}

#[derive(Default)]
struct Shared {
    replies: Mutex<HashMap<String, Reply>>,
    questions: Mutex<Vec<String>>,
    ends: AtomicBool,
}

pub struct Server {
    port: u16,
    shared: Arc<Shared>,
}

impl Server {
    pub fn start(replies: impl IntoIterator<Item = (&'static str, Reply)>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Server { port: listener.local_addr().unwrap().port(), shared: Arc::default() };
        for (path, reply) in replies {
            server.answer(path, reply);
        }
        let shared = Arc::clone(&server.shared);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if shared.ends.load(Ordering::SeqCst) {
                    return;
                }
                let shared = Arc::clone(&shared);
                // A test that cancels closes the connection.
                std::thread::spawn(move || drop(stream.and_then(|stream| serve(stream, &shared))));
            }
        });
        server
    }

    /// Answer so from now on.
    pub fn answer(&self, path: &str, reply: Reply) {
        self.shared.replies.lock().unwrap().insert(path.to_owned(), reply);
    }

    pub fn address(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// What it was asked so far, each with its headers.
    pub fn questions(&self) -> Vec<String> {
        self.shared.questions.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.ends.store(true, Ordering::SeqCst);
        // Wakes the thread that listens.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve(mut stream: TcpStream, shared: &Shared) -> std::io::Result<()> {
    let mut question = Vec::new();
    let mut byte = [0];
    while !question.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte)? == 0 {
            return Ok(());
        }
        question.push(byte[0]);
    }
    let question = String::from_utf8_lossy(&question).into_owned();
    let path = question.split(' ').nth(1).unwrap_or_default().to_owned();
    shared.questions.lock().unwrap().push(question);
    let nothing = Reply { status: 404, ..Reply::of("") };
    let reply = shared.replies.lock().unwrap().get(&path).cloned().unwrap_or(nothing);
    let mut head = format!("HTTP/1.1 {} Reply\r\nContent-Length: {}\r\nConnection: close\r\n", reply.status, reply.bytes.len());
    if let Some(location) = &reply.location {
        head += &format!("Location: {location}\r\n");
    }
    stream.write_all(format!("{head}\r\n").as_bytes())?;
    let end = reply.cut_off_after.unwrap_or(reply.bytes.len());
    for piece in reply.bytes[..end].chunks(64 * 1024) {
        stream.write_all(piece)?;
        std::thread::sleep(reply.pause);
    }
    stream.flush()
}
