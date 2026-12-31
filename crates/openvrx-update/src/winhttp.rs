//! Asking a server with Windows' own HTTP functions (WinHTTP).
//!
//! They use the proxy that is set in Windows, check the server's certificate
//! with Windows' list, and need nothing that Windows doesn't have.

use std::ffi::c_void;

use windows::core::{w, Error, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_NAME_NOT_RESOLVED, ERROR_WINHTTP_SECURE_CERT_CN_INVALID,
    ERROR_WINHTTP_SECURE_CERT_DATE_INVALID, ERROR_WINHTTP_SECURE_CERT_REVOKED, ERROR_WINHTTP_SECURE_CERT_REV_FAILED, ERROR_WINHTTP_SECURE_CERT_WRONG_USAGE,
    ERROR_WINHTTP_SECURE_CHANNEL_ERROR, ERROR_WINHTTP_SECURE_FAILURE, ERROR_WINHTTP_SECURE_INVALID_CA, ERROR_WINHTTP_SECURE_INVALID_CERT,
    ERROR_WINHTTP_TIMEOUT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_COOKIES, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_ESCAPE_DISABLE,
    WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_DISABLE_FEATURE,
    WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
};

use crate::address::Address;
use crate::client::{Answer, Body, Client, Problem};

/// How long finding the server, connecting to it and sending the question may
/// take, each.
const TIME: i32 = 10_000;
/// How long to wait for the next piece of an answer.
const TIME_FOR_ANSWER: i32 = 30_000;

/// Windows' HTTP.
pub struct WinHttp;

/// Something WinHTTP has opened.
struct Handle(*mut c_void);

impl Handle {
    /// What a function returned that opens something.
    fn of(raw: *mut c_void) -> Result<Handle, Problem> {
        if raw.is_null() {
            return Err(problem(Error::from_win32()));
        }
        Ok(Handle(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: opened by WinHTTP, closed only here, and not used by a call
        // any more, as those borrow it.  An error would change nothing.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

// SAFETY: WinHTTP's handles may be used from any thread, and they are only
// used by one at a time.
unsafe impl Send for Handle {}

/// Rest of an answer.  The fields are closed in this order: what was opened
/// last goes first.
struct Rest {
    request: Handle,
    _connection: Handle,
    _session: Handle,
}

impl Client for WinHttp {
    fn get(&self, address: &Address, accept: &str) -> Result<Answer, Problem> {
        // SAFETY: the texts end with a zero and outlive the calls, and `null`
        // stands for things that aren't given.
        let session = Handle::of(unsafe { WinHttpOpen(w!("OpenVRX"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0) })?;
        // SAFETY: an open session.
        unsafe { WinHttpSetTimeouts(session.0, TIME, TIME, TIME, TIME_FOR_ANSWER) }.map_err(problem)?;
        // Windows before 11 doesn't know TLS 1.3 here.
        set(&session, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3)
            .or_else(|_| set(&session, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2))?;

        // SAFETY: an open session, and a text that outlives the call.
        let connection = Handle::of(unsafe { WinHttpConnect(session.0, &HSTRING::from(&address.host), address.port, 0) })?;
        // The path is sent as GitHub gave it.
        let flags = if address.secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) } | WINHTTP_FLAG_ESCAPE_DISABLE;
        // SAFETY: an open connection, texts that outlive the call, and no list
        // of types, for which `null` is allowed.
        let request = Handle::of(unsafe {
            WinHttpOpenRequest(connection.0, w!("GET"), &HSTRING::from(&address.path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags)
        })?;
        // Every address is checked by `Address` first, so none is followed
        // here.
        set(&request, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES)?;
        let headers: Vec<u16> = format!("Accept: {accept}\r\n").encode_utf16().collect();
        // SAFETY: a request that wasn't sent yet, with headers but no data.
        unsafe { WinHttpSendRequest(request.0, Some(&headers), None, 0, 0, 0) }.map_err(problem)?;
        // SAFETY: a request that was sent.
        unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) }.map_err(problem)?;

        let status = header(&request, WINHTTP_QUERY_STATUS_CODE).and_then(|text| text.parse().ok());
        Ok(Answer {
            status: status.ok_or_else(|| Problem::Unreadable("it has no status".into()))?,
            location: header(&request, WINHTTP_QUERY_LOCATION),
            length: header(&request, WINHTTP_QUERY_CONTENT_LENGTH).and_then(|text| text.trim().parse().ok()),
            body: Box::new(Rest { request, _connection: connection, _session: session }),
        })
    }
}

impl Body for Rest {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Problem> {
        let mut read = 0;
        let longest = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        // SAFETY: the request has an answer, and `longest` bytes fit into the
        // buffer.
        unsafe { WinHttpReadData(self.request.0, buffer.as_mut_ptr().cast(), longest, &mut read) }.map_err(problem)?;
        Ok(read as usize)
    }
}

/// Set an option that is a number.
fn set(handle: &Handle, option: u32, value: u32) -> Result<(), Problem> {
    // SAFETY: an open handle, and an option that takes four bytes.
    unsafe { WinHttpSetOption(Some(handle.0.cast_const()), option, Some(&value.to_ne_bytes())) }.map_err(problem)
}

/// A header of the answer.  `None` when it has none.
fn header(request: &Handle, which: u32) -> Option<String> {
    let mut bytes = 0;
    // SAFETY: asks only how long the header is.
    if unsafe { WinHttpQueryHeaders(request.0, which, PCWSTR::null(), None, &mut bytes, std::ptr::null_mut()) }.is_ok() || bytes == 0 {
        return None;
    }
    let mut text = vec![0u16; bytes as usize / 2 + 1];
    // SAFETY: the buffer has room for `bytes` bytes.
    unsafe { WinHttpQueryHeaders(request.0, which, PCWSTR::null(), Some(text.as_mut_ptr().cast()), &mut bytes, std::ptr::null_mut()) }.ok()?;
    // Now without the zero at its end.
    Some(String::from_utf16_lossy(&text[..bytes as usize / 2]))
}

/// What an error of WinHTTP means for the user.
fn problem(error: Error) -> Problem {
    let code = (error.code().0 & 0xffff) as u32;
    tracing::debug!(code, "WinHTTP reports an error");
    match code {
        ERROR_WINHTTP_NAME_NOT_RESOLVED | ERROR_WINHTTP_CANNOT_CONNECT => Problem::Unreachable,
        ERROR_WINHTTP_TIMEOUT => Problem::TooSlow,
        ERROR_WINHTTP_SECURE_FAILURE
        | ERROR_WINHTTP_SECURE_CHANNEL_ERROR
        | ERROR_WINHTTP_SECURE_CERT_CN_INVALID
        | ERROR_WINHTTP_SECURE_CERT_DATE_INVALID
        | ERROR_WINHTTP_SECURE_CERT_REVOKED
        | ERROR_WINHTTP_SECURE_CERT_REV_FAILED
        | ERROR_WINHTTP_SECURE_CERT_WRONG_USAGE
        | ERROR_WINHTTP_SECURE_INVALID_CA
        | ERROR_WINHTTP_SECURE_INVALID_CERT => Problem::NotSecure,
        code => Problem::Connection(code),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::address::Hosts;
    use crate::client::{open, text};
    use crate::release::Release;
    use crate::server::{Reply, Server};
    use crate::version::Version;

    fn ask(server: &Server, path: &str) -> Result<String, Problem> {
        let address = Address::parse(&server.address(path), Hosts::ThisPc).unwrap();
        text(&WinHttp, &address, "text/plain", 1 << 16, Duration::from_secs(20))
    }

    #[test]
    fn a_server_is_asked_without_a_word_about_the_user() {
        let server = Server::start([("/a?b=c%20d", Reply::of("an answer"))]);
        assert_eq!(ask(&server, "/a?b=c%20d").as_deref(), Ok("an answer"));
        let questions = server.questions();
        let lines: Vec<&str> = questions[0].lines().filter(|line| !line.is_empty()).collect();
        assert_eq!(lines[0], "GET /a?b=c%20d HTTP/1.1", "the path is sent as it is");
        let mut names: Vec<String> = lines[1..].iter().map(|line| line.split(':').next().unwrap().to_ascii_lowercase()).collect();
        names.sort();
        assert_eq!(names, ["accept", "connection", "host", "user-agent"], "{lines:?}");
        assert!(lines.contains(&"User-Agent: OpenVRX") && lines.contains(&"Accept: text/plain"), "{lines:?}");
    }

    #[test]
    fn redirects_are_followed_after_a_look_at_them() {
        let server = Server::start([("/start", Reply::to("/end")), ("/end", Reply::of("the end")), ("/away", Reply::to("http://192.0.2.1/x"))]);
        assert_eq!(ask(&server, "/start").as_deref(), Ok("the end"));
        assert_eq!(ask(&server, "/away"), Err(Problem::Elsewhere("http://192.0.2.1/x".into())));
        assert_eq!(server.questions().len(), 3, "nothing was followed by WinHTTP itself");
    }

    #[test]
    fn an_answers_status_and_length_are_known() {
        let server = Server::start([("/gone", Reply { status: 404, ..Reply::of("not here") }), ("/a", Reply::of("12345"))]);
        let address = |path: &str| Address::parse(&server.address(path), Hosts::ThisPc).unwrap();
        assert_eq!(open(&WinHttp, &address("/gone"), "*/*").err(), Some(Problem::Status(404)));
        assert_eq!(open(&WinHttp, &address("/a"), "*/*").unwrap().length, Some(5));
    }

    #[test]
    fn an_answer_that_is_cut_off_is_an_error() {
        let server = Server::start([("/a", Reply { cut_off_after: Some(4), ..Reply::of("a longer answer") })]);
        assert!(ask(&server, "/a").is_err());
    }

    #[test]
    fn nobody_there_is_an_error_soon() {
        // A port that was just free.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let address = Address::parse(&format!("http://127.0.0.1:{port}/"), Hosts::ThisPc).unwrap();
        assert_eq!(WinHttp.get(&address, "*/*").err(), Some(Problem::Unreachable));
    }

    /// Reads what is published, and nothing else.
    #[test]
    #[ignore = "asks GitHub"]
    fn githubs_newest_release_is_found() {
        let release = Release::newest(&WinHttp, &Address::of_newest(None).unwrap()).unwrap();
        println!("{release:?}");
        assert!(release.version >= Version::parse("0.1.2").unwrap());
        let sum = release.installer.sum(&WinHttp).unwrap();
        println!("SHA-256 {}", crate::sha256::write(&sum));
        // Where the file is, without reading it.
        let answer = open(&WinHttp, &release.installer.address, "*/*").unwrap();
        assert_eq!(answer.length, Some(release.installer.size));
    }
}
