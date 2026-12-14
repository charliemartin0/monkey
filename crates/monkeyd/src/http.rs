//! A deliberately small HTTP/1.1 codec over a unix socket: one request per
//! connection, a `Content-Length` body, JSON in and JSON out.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_HEADER: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: String,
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

/// Reads one request. `Ok(None)` when the peer sent nothing at all.
pub fn read_request(stream: &mut UnixStream) -> io::Result<Option<Request>> {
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
    for line in lines {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = value
                .trim()
                .parse()
                .map_err(|_| invalid("bad Content-Length"))?;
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
    }))
}

pub fn write_response(stream: &mut UnixStream, response: &Response) -> io::Result<()> {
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
    let body = body.unwrap_or("");
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: monkeyd\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::thread;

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
    fn errors_are_json() {
        let response = Response::error(404, "no such project");
        assert_eq!(response.body, b"{\"error\":\"no such project\"}");
        assert_eq!(response.reason(), "Not Found");
    }
}
