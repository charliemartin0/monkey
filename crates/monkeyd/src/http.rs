//! A deliberately small HTTP/1.1 codec over the daemon's transports — the
//! unix socket, and the opt-in TCP listener for a window on another machine:
//! one request per connection, a `Content-Length` body, JSON in and JSON out.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;

const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_HEADER: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: String,
    /// The raw `Authorization` header value, when the request carried one.
    /// Parsed here; enforced by the transport that demands it — the unix
    /// socket ignores it (reaching the state root is the credential), the
    /// TCP listener refuses every request whose bearer token does not match.
    pub authorization: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// Bytes, not text: an avatar is a picture and must arrive unchanged.
    pub body: Vec<u8>,
    pub content_type: &'static str,
}

impl Response {
    pub fn json(status: u16, value: &serde_json::Value) -> Self {
        Response {
            status,
            body: value.to_string().into_bytes(),
            content_type: "application/json; charset=utf-8",
        }
    }

    /// A body that is the thing itself rather than JSON about it: a tool's own
    /// output, read the way the command wrote it.
    pub fn text(status: u16, body: impl Into<String>) -> Self {
        Response {
            status,
            body: body.into().into_bytes(),
            content_type: "text/plain; charset=utf-8",
        }
    }

    /// The thing itself, as bytes: a bot's avatar.
    pub fn bytes(status: u16, body: Vec<u8>, content_type: &'static str) -> Self {
        Response {
            status,
            body,
            content_type,
        }
    }

    /// The body as text, for readers that only want the words.
    pub fn text_of(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    pub fn ok(value: &serde_json::Value) -> Self {
        Response::json(200, value)
    }

    pub fn error(status: u16, message: impl Into<String>) -> Self {
        Response::json(
            status,
            &serde_json::json!({ "error": message.into() }),
        )
    }

    fn reason(&self) -> &'static str {
        match self.status {
            200 => "OK",
            201 => "Created",
            400 => "Bad Request",
            401 => "Unauthorized",
            404 => "Not Found",
            405 => "Method Not Allowed",
            409 => "Conflict",
            410 => "Gone",
            502 => "Bad Gateway",
            503 => "Service Unavailable",
            _ => "Internal Server Error",
        }
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

/// Whether a connected stream has lost its peer outright. A client that
/// half-closes its write side after sending a request is still waiting for the
/// response, so only a full hangup or socket error counts here.
pub fn peer_disconnected(stream: &impl AsRawFd) -> bool {
    socket_hangup(stream, libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)
}

/// The same check for the TCP listener, whose HTTP clients keep the write side
/// open while waiting for the response: a read-side hangup there means the
/// client is gone.
pub fn tcp_peer_disconnected(stream: &impl AsRawFd) -> bool {
    socket_hangup(
        stream,
        libc::POLLHUP | libc::POLLERR | libc::POLLNVAL | libc::POLLRDHUP,
    )
}

fn socket_hangup(stream: &impl AsRawFd, mask: i16) -> bool {
    let mut poll = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: mask,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut poll, 1, 0) };
    ready > 0 && poll.revents & mask != 0
}

/// Reads one request. `Ok(None)` when the peer sent nothing at all.
pub fn read_request<R: Read>(stream: &mut R) -> io::Result<Option<Request>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(end) = header_end(&buf) {
            break end;
        }
        if buf.len() > MAX_HEADER {
            return Err(invalid("request headers too large"));
        }
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(invalid("connection closed inside the request headers"));
        }
        buf.extend_from_slice(&chunk[..read]);
    };

    let head = String::from_utf8_lossy(&buf[..end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    if method.is_empty() || path.is_empty() {
        return Err(invalid(format!("bad request line: {request_line:?}")));
    }

    let mut content_length = 0usize;
    let mut authorization = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            content_length = value
                .trim()
                .parse()
                .map_err(|_| invalid("bad Content-Length"))?;
        } else if name.trim().eq_ignore_ascii_case("authorization") {
            authorization = Some(value.trim().to_string());
        }
    }
    if content_length > MAX_BODY {
        return Err(invalid("request body too large"));
    }

    let mut body = buf[end + 4..].to_vec();
    while body.len() < content_length {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(invalid("connection closed inside the request body"));
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(content_length);

    Ok(Some(Request {
        method,
        path,
        body: String::from_utf8(body).map_err(|_| invalid("request body is not utf-8"))?,
        authorization,
    }))
}

/// The token of an `Authorization: Bearer <token>` header value, when the
/// scheme is a bearer and the token is not empty.
pub fn bearer_token(value: &str) -> Option<&str> {
    let (scheme, token) = value.trim().split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
        .filter(|token| !token.is_empty())
}

pub fn write_response<W: Write>(stream: &mut W, response: &Response) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response.status,
        response.reason(),
        response.content_type,
        response.body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&response.body)?;
    stream.flush()
}

/// Sends one request over a connected stream and reads the whole response:
/// status, content type and body bytes. `token`, when there is one, travels as
/// an `Authorization: Bearer` header and never in the path or body.
fn exchange<S: Read + Write>(
    stream: &mut S,
    method: &str,
    path: &str,
    body: Option<&str>,
    token: Option<&str>,
) -> io::Result<(u16, String, Vec<u8>)> {
    let body = body.unwrap_or("");
    let authorization = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: monkeyd\r\n{authorization}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()?;

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;
    let end = header_end(&raw).ok_or_else(|| invalid("response has no headers"))?;
    let head = String::from_utf8_lossy(&raw[..end]).to_string();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| invalid("response has no status"))?;
    let content_type = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-type")
                .then(|| value.trim().to_string())
        })
        .unwrap_or_default();
    Ok((status, content_type, raw[end + 4..].to_vec()))
}

/// Sends one request to a daemon socket and returns its status and body.
pub fn request(
    socket: &std::path::Path,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> io::Result<(u16, String)> {
    let (status, _, bytes) = request_raw(socket, method, path, body)?;
    Ok((status, String::from_utf8_lossy(&bytes).to_string()))
}

/// The same, keeping the body as the bytes that were sent: a picture, not text.
/// Returns the status, the content type and the body.
pub fn request_raw(
    socket: &std::path::Path,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> io::Result<(u16, String, Vec<u8>)> {
    let mut stream = UnixStream::connect(socket)?;
    exchange(&mut stream, method, path, body, None)
}

/// Sends one request to the daemon's opt-in TCP listener and returns its
/// status and body text.
pub fn request_remote(
    addr: &SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
    token: Option<&str>,
) -> io::Result<(u16, String)> {
    let (status, _, bytes) = request_remote_raw(addr, method, path, body, token)?;
    Ok((status, String::from_utf8_lossy(&bytes).to_string()))
}

/// The same, keeping the body as the bytes that were sent, with the content
/// type: an avatar must survive a remote window unchanged.
pub fn request_remote_raw(
    addr: &SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
    token: Option<&str>,
) -> io::Result<(u16, String, Vec<u8>)> {
    let mut stream = TcpStream::connect(addr)?;
    exchange(&mut stream, method, path, body, token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::os::unix::net::UnixListener;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn a_post_round_trips_with_its_body() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream).unwrap().unwrap();
            assert_eq!(request.method, "POST");
            assert_eq!(request.path, "/projects");
            assert_eq!(request.body, "{\"folder\":\"/tmp/x\"}");
            assert_eq!(request.authorization, None, "the client sent no credential");
            write_response(&mut stream, &Response::ok(&serde_json::json!({ "ok": true }))).unwrap();
        });

        let (status, body) = request(&path, "POST", "/projects", Some("{\"folder\":\"/tmp/x\"}")).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, "{\"ok\":true}");
        server.join().unwrap();
    }

    #[test]
    fn an_empty_connection_is_not_a_request() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("sock");
        let listener = UnixListener::bind(&path).unwrap();
        let client = UnixStream::connect(&path).unwrap();
        let mut server = listener.accept().unwrap().0;
        drop(client);
        assert!(read_request(&mut server).unwrap().is_none());
    }

    #[test]
    fn the_same_round_trip_works_over_tcp_with_a_token() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream).unwrap().unwrap();
            assert_eq!(request.authorization, Some("Bearer a-secret".to_string()));
            let response =
                Response::ok(&serde_json::json!({ "ok": true }));
            write_response(&mut stream, &response).unwrap();
        });

        let (status, body) =
            request_remote(&addr, "GET", "/health", None, Some("a-secret")).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, "{\"ok\":true}");
        server.join().unwrap();
    }

    #[test]
    fn a_bearer_token_is_parsed_and_no_other_scheme_is() {
        assert_eq!(bearer_token("Bearer abc"), Some("abc"));
        assert_eq!(bearer_token("bearer abc"), Some("abc"));
        assert_eq!(bearer_token("  Bearer   abc "), Some("abc"));
        assert_eq!(bearer_token("Bearer "), None, "no token, no bearer");
        assert_eq!(bearer_token("Basic abc"), None);
        assert_eq!(bearer_token("abc"), None);
    }

    #[test]
    fn errors_are_json() {
        let response = Response::error(404, "no such project");
        assert_eq!(response.body, b"{\"error\":\"no such project\"}");
        assert_eq!(response.reason(), "Not Found");

        let refused = Response::error(401, "unauthorized");
        assert_eq!(refused.reason(), "Unauthorized");
    }

    #[test]
    fn a_dropped_tcp_client_is_detected_before_any_write() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(addr).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        client
            .write_all(b"GET /bots/root/inbox/wait HTTP/1.1\r\nHost: monkeyd\r\n\r\n")
            .unwrap();
        let request = read_request(&mut server).unwrap().unwrap();
        assert_eq!(request.path, "/bots/root/inbox/wait");
        assert!(!tcp_peer_disconnected(&server));
        drop(client);
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !tcp_peer_disconnected(&server) {
            assert!(std::time::Instant::now() < deadline, "drop was not detected");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_half_closed_client_is_still_connected_until_it_drops() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("sock");
        let listener = UnixListener::bind(&path).unwrap();
        let mut client = UnixStream::connect(&path).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        client
            .write_all(b"GET /bots/root/inbox/wait HTTP/1.1\r\n\r\n")
            .unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let request = read_request(&mut server).unwrap().unwrap();
        assert_eq!(request.path, "/bots/root/inbox/wait");
        assert!(!peer_disconnected(&server), "half-closing write is not disconnect");
        drop(client);
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !peer_disconnected(&server) {
            assert!(std::time::Instant::now() < deadline, "drop was not detected");
            thread::sleep(Duration::from_millis(5));
        }
    }
}
