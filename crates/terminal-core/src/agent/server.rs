//! A small HTTP/1.1 server for MCP's Streamable HTTP transport, on 127.0.0.1 only.
//!
//! Every request must carry the bearer token. Requests from web pages are refused
//! (an `Origin` header that isn't local, or a `Host` that isn't this server), so a site
//! can't drive the terminal through DNS rebinding.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use super::{Dispatch, mcp};

/// The path the MCP endpoint is served on.
pub const PATH: &str = "/mcp";

const MAX_HEADER_BYTES: usize = 32 * 1024;
const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// A running server; dropping it stops listening.
pub struct Server {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl Server {
    pub fn start(port: u16, token: String, dispatch: Dispatch) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let token = Arc::new(token);
        let stopping = stop.clone();
        thread::Builder::new()
            .name("agent-mcp".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if stopping.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    let (token, dispatch) = (token.clone(), dispatch.clone());
                    let _ = thread::Builder::new()
                        .name("agent-mcp-conn".into())
                        .spawn(move || {
                            let _ = serve_connection(stream, addr.port(), &token, &dispatch);
                        });
                }
            })?;
        Ok(Self { addr, stop })
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}{PATH}", self.port())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop so it sees the flag.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
    }
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct Response {
    status: u16,
    reason: &'static str,
    content_type: Option<&'static str>,
    extra_headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Response {
    fn empty(status: u16, reason: &'static str) -> Self {
        Self {
            status,
            reason,
            content_type: None,
            extra_headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn text(status: u16, reason: &'static str, text: &str) -> Self {
        Self {
            content_type: Some("text/plain; charset=utf-8"),
            body: text.as_bytes().to_vec(),
            ..Self::empty(status, reason)
        }
    }

    fn json(value: &serde_json::Value) -> Self {
        Self {
            content_type: Some("application/json"),
            body: serde_json::to_vec(value).unwrap_or_default(),
            ..Self::empty(200, "OK")
        }
    }
}

fn serve_connection(
    stream: TcpStream,
    port: u16,
    token: &str,
    dispatch: &Dispatch,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    // Keep-alive: serve requests until the client closes or goes quiet.
    loop {
        let request = match read_request(&mut reader) {
            Ok(Some(r)) => r,
            Ok(None) => return Ok(()),
            Err(err) => {
                let _ =
                    write_response(&mut writer, &Response::text(400, "Bad Request", &err), true);
                return Ok(());
            }
        };
        let close = request
            .headers
            .get("connection")
            .is_some_and(|v| v.eq_ignore_ascii_case("close"));
        let response = respond(&request, port, token, dispatch);
        write_response(&mut writer, &response, close)?;
        if close {
            return Ok(());
        }
    }
}

fn read_request(reader: &mut BufReader<TcpStream>) -> Result<Option<Request>, String> {
    let mut line = String::new();
    let mut header_bytes = 0;
    let read_line = |reader: &mut BufReader<TcpStream>,
                     line: &mut String,
                     total: &mut usize|
     -> Result<usize, String> {
        line.clear();
        let n = reader.read_line(line).map_err(|e| e.to_string())?;
        *total += n;
        if *total > MAX_HEADER_BYTES {
            return Err("Headers too large".into());
        }
        Ok(n)
    };
    if read_line(reader, &mut line, &mut header_bytes)? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Err("Malformed request line".into());
    };
    let (method, path) = (
        method.to_string(),
        target.split('?').next().unwrap_or("").to_string(),
    );
    let mut headers = HashMap::new();
    loop {
        if read_line(reader, &mut line, &mut header_bytes)? == 0 {
            return Err("Connection closed in headers".into());
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        return Err("Chunked request bodies are not supported".into());
    }
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if length > MAX_BODY_BYTES {
        return Err("Body too large".into());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    Ok(Some(Request {
        method,
        path,
        headers,
        body,
    }))
}

fn write_response(writer: &mut TcpStream, response: &Response, close: bool) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\n",
        response.status,
        response.reason,
        response.body.len()
    );
    if let Some(ct) = response.content_type {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    for (name, value) in &response.extra_headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(if close {
        "Connection: close\r\n\r\n"
    } else {
        "Connection: keep-alive\r\n\r\n"
    });
    writer.write_all(head.as_bytes())?;
    writer.write_all(&response.body)?;
    writer.flush()
}

fn is_local_host(host: &str) -> bool {
    let host = host.trim_start_matches('[');
    let name = host
        .rsplit_once(':')
        .map_or(host, |(name, _)| name)
        .trim_end_matches(']');
    matches!(name, "127.0.0.1" | "localhost" | "::1")
}

/// Compares in constant time, so the token can't be guessed byte by byte.
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn respond(request: &Request, port: u16, token: &str, dispatch: &Dispatch) -> Response {
    // DNS rebinding: the Host must be this server, and pages (which send Origin) must be local.
    let host_ok = request.headers.get("host").is_some_and(|h| {
        is_local_host(h)
            && h.rsplit_once(':')
                .is_some_and(|(_, p)| p.trim_end_matches(']') == port.to_string())
    });
    if !host_ok {
        return Response::text(403, "Forbidden", "Host not allowed");
    }
    if let Some(origin) = request.headers.get("origin") {
        let host = origin.split("://").nth(1).unwrap_or("");
        if !is_local_host(host) {
            return Response::text(403, "Forbidden", "Origin not allowed");
        }
    }
    if request.path != PATH {
        return Response::text(404, "Not Found", "The MCP endpoint is /mcp");
    }
    let authorized = request
        .headers
        .get("authorization")
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .is_some_and(|given| same_secret(given.trim(), token));
    if !authorized {
        let mut response = Response::text(401, "Unauthorized", "Missing or wrong bearer token");
        response
            .extra_headers
            .push(("WWW-Authenticate", "Bearer realm=\"gpui-terminal\"".into()));
        return response;
    }
    match request.method.as_str() {
        "POST" => match mcp::handle(&request.body, dispatch) {
            Some(reply) => Response::json(&reply),
            None => Response::empty(202, "Accepted"),
        },
        // No server-initiated stream, and no sessions to end.
        "GET" | "DELETE" => {
            let mut response = Response::empty(405, "Method Not Allowed");
            response.extra_headers.push(("Allow", "POST".into()));
            response
        }
        _ => Response::empty(405, "Method Not Allowed"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use serde_json::json;

    use super::*;
    use crate::agent::tools::{Command, ToolOutput};

    fn start() -> Server {
        let dispatch: Dispatch = Arc::new(|command: Command| {
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(ToolOutput::text(format!("{command:?}")));
            rx
        });
        Server::start(0, "s3cret".into(), dispatch).unwrap()
    }

    fn send(port: u16, raw: String) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        out
    }

    fn post(port: u16, host: &str, extra: &str, body: &str) -> String {
        send(
            port,
            format!(
                "POST /mcp HTTP/1.1\r\nHost: {host}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
    }

    #[test]
    fn serves_authorized_requests_only() {
        let server = start();
        let port = server.port();
        let host = format!("127.0.0.1:{port}");
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string();

        let ok = post(port, &host, "Authorization: Bearer s3cret\r\n", &body);
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.contains("\"run_command\""));

        assert!(post(port, &host, "", &body).starts_with("HTTP/1.1 401"));
        assert!(
            post(port, &host, "Authorization: Bearer nope\r\n", &body).starts_with("HTTP/1.1 401")
        );
        // A web page trying to reach the server.
        let page = post(
            port,
            &host,
            "Authorization: Bearer s3cret\r\nOrigin: https://evil.example\r\n",
            &body,
        );
        assert!(page.starts_with("HTTP/1.1 403"));
        // DNS rebinding: right port, wrong host name.
        let rebound = post(
            port,
            &format!("evil.example:{port}"),
            "Authorization: Bearer s3cret\r\n",
            &body,
        );
        assert!(rebound.starts_with("HTTP/1.1 403"));

        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string();
        assert!(
            post(port, &host, "Authorization: Bearer s3cret\r\n", &note)
                .starts_with("HTTP/1.1 202")
        );

        let get = send(
            port,
            format!(
                "GET /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer s3cret\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(get.starts_with("HTTP/1.1 405"));
    }

    #[test]
    fn keeps_connections_alive() {
        let server = start();
        let port = server.port();
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();
        let one = format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost:{port}\r\nAuthorization: Bearer s3cret\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(format!("{one}{one}").as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        assert_eq!(out.matches("HTTP/1.1 200").count(), 2, "{out}");
    }

    #[test]
    fn host_check_accepts_local_names() {
        assert!(is_local_host("127.0.0.1:8778"));
        assert!(is_local_host("localhost:8778"));
        assert!(is_local_host("[::1]:8778"));
        assert!(!is_local_host("example.com:8778"));
        assert!(!is_local_host("127.0.0.1.evil.com:8778"));
    }
}
