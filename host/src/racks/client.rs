// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! HTTP (HyperText Transfer Protocol) between the processes of the Tap: one request with a kept-alive connection, and a raw tunnel for the streams.
//!
//! Why a separate file: the transport between the supervisor and the racks is one job. The server of each process
//! (server.rs) always answers with a Content-Length, so a small client is enough. It keeps up to 16 idle connections
//! for each address (a forwarded request then costs no connect), each for at most 4 seconds (the server closes at 5 seconds).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// One answer: the status, the headers and the body. Why: forward.rs and remote.rs read it.
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// Gives the value of the header `name` (case is not important). Why: the callers read Content-Type and UNROUTED.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
    /// Gives the body as JSON (JavaScript Object Notation) (Null when it is not JSON). Why: the internal routes answer JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

/// The time that an idle connection stays in the pool. Why: under the server's 5 second keep-alive.
const IDLE: Duration = Duration::from_secs(4);
/// The most idle connections for one address. Why: the pool must stay small.
const MOST_IDLE: usize = 16;

/// Gives the pool of idle connections. Why: see the file comment.
fn pool() -> &'static Mutex<HashMap<SocketAddr, Vec<(TcpStream, Instant)>>> {
    static POOL: OnceLock<Mutex<HashMap<SocketAddr, Vec<(TcpStream, Instant)>>>> = OnceLock::new();
    POOL.get_or_init(Default::default)
}

/// Takes an idle connection to `address` that is still young, if there is one. Why: `request` tries it first.
fn pooled(address: SocketAddr) -> Option<TcpStream> {
    let mut idle_pool = pool().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let connections = idle_pool.get_mut(&address)?;
    while let Some((stream, at)) = connections.pop() {
        if at.elapsed() < IDLE {
            return Some(stream);
        }
    }
    None
}

/// Puts a connection back into the pool. Why: the next request to the same rack reuses it.
fn park(address: SocketAddr, stream: TcpStream) {
    let mut idle_pool = pool().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let connections = idle_pool.entry(address).or_default();
    if connections.len() < MOST_IDLE {
        connections.push((stream, Instant::now()));
    }
}

/// Forgets the idle connections to `address`. Why: a rack that restarted has a new port; the old ones are dead.
pub fn forget(address: SocketAddr) {
    pool().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&address);
}

/// Sends one request to `address` and reads the answer, in `timeout`. A kept-alive connection that the server closed
/// meanwhile is tried one time again on a new connection (only when nothing came back on it).
///
/// Why: the supervisor forwards each request of a page, and the racks call each other, through it.
pub fn request(address: SocketAddr, method: &str, target: &str, headers: &[(String, String)], body: &[u8], timeout: Duration) -> Result<Response, String> {
    request_with(address, method, target, headers, body, timeout.min(Duration::from_secs(2)), timeout)
}

/// Sends like `request`, but gives up the connect after `connect` (the answer still has `timeout`).
///
/// Why (#39): on a loopback port a connect waits only when the rack's accept queue is full (a busy start-up). A call
/// that can be asked again (a service call, a birth) fails fast then, instead of holding a supervisor worker 2 seconds.
pub fn request_with(address: SocketAddr, method: &str, target: &str, headers: &[(String, String)], body: &[u8], connect: Duration, timeout: Duration) -> Result<Response, String> {
    // A line break would end the header early and start a second request, with no Origin, on the same connection. Why:
    // a target can come from a LOGIC program, which a hosted page can write.
    let breaks_a_line = |text: &str| text.contains(['\r', '\n']);
    if breaks_a_line(method) || breaks_a_line(target) || headers.iter().any(|(key, value)| breaks_a_line(key) || breaks_a_line(value)) {
        return Err("a line break in the request line or a header: not sent".into());
    }
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n{}: {}\r\n", super::TOKEN, super::token());
    for (key, value) in headers {
        if !(key.eq_ignore_ascii_case("Content-Length") || key.eq_ignore_ascii_case("Host") || key.eq_ignore_ascii_case("Connection") || key.eq_ignore_ascii_case("Transfer-Encoding")) {
            head.push_str(&format!("{key}: {value}\r\n"));
        }
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    let mut message = head.into_bytes();
    message.extend_from_slice(body);
    if let Some(stream) = pooled(address) {
        match exchange(stream, &message, timeout) {
            Ok((response, Some(stream))) => {
                park(address, stream);
                return Ok(response);
            }
            Ok((response, None)) => return Ok(response),
            Err((false, _)) => {} // nothing came back: the server had closed it; try a new connection
            Err((true, exchange_error)) => return Err(exchange_error),
        }
    }
    let stream = TcpStream::connect_timeout(&address, connect.min(timeout)).map_err(|connect_error| format!("{address}: {connect_error}"))?;
    let _ = stream.set_nodelay(true);
    match exchange(stream, &message, timeout) {
        Ok((response, Some(stream))) => {
            park(address, stream);
            Ok(response)
        }
        Ok((response, None)) => Ok(response),
        Err((_, exchange_error)) => Err(exchange_error),
    }
}

/// Writes `message` on `stream` and reads one answer. Gives the answer and the connection when it can carry another request.
/// The error tells if bytes of an answer came (true) or none (false). Why: `request` retries only the second case.
fn exchange(mut stream: TcpStream, message: &[u8], timeout: Duration) -> Result<(Response, Option<TcpStream>), (bool, String)> {
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    stream.write_all(message).and_then(|_| stream.flush()).map_err(|write_error| (false, write_error.to_string()))?;
    let mut received: Vec<u8> = Vec::with_capacity(8192);
    let mut chunk = [0u8; 16384];
    let end = loop {
        if let Some(head_end) = received.windows(4).position(|window| window == b"\r\n\r\n") {
            break head_end + 4;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Err((!received.is_empty(), "closed before the answer".into())),
            Ok(byte_count) => received.extend_from_slice(&chunk[..byte_count]),
            Err(read_error) => return Err((!received.is_empty(), read_error.to_string())),
        }
        if received.len() > 64 << 10 {
            return Err((true, "answer head too long".into()));
        }
    };
    let head = String::from_utf8_lossy(&received[..end - 4]).into_owned();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line.split_whitespace().nth(1).and_then(|code| code.parse().ok()).ok_or((true, format!("bad status line {status_line:?}")))?;
    let headers: Vec<(String, String)> = lines.filter_map(|line| line.split_once(':').map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))).collect();
    let get = |name: &str| headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.to_ascii_lowercase());
    let length: usize = get("content-length").and_then(|value| value.parse().ok()).unwrap_or(0);
    // The body in one block of its own size, not grown by doubling (Tap #31: the supervisor's big blocks).
    let mut body = Vec::with_capacity(length.max(received.len() - end));
    body.extend_from_slice(&received[end..]);
    drop(received);
    while body.len() < length {
        match stream.read(&mut chunk) {
            Ok(0) => return Err((true, "closed in the body".into())),
            Ok(byte_count) => body.extend_from_slice(&chunk[..byte_count]),
            Err(read_error) => return Err((true, read_error.to_string())),
        }
    }
    body.truncate(length);
    let keep = status_line.starts_with("HTTP/1.1") && !get("connection").is_some_and(|connection| connection.contains("close"));
    Ok((Response { status, headers, body }, keep.then_some(stream)))
}

/// Joins a page's connection to a new connection to `address`: it writes `head` and `rest` (the bytes of the page that
/// came after the head), then copies both ways until one side closes.
///
/// Why: the streams (the SSE (Server-Sent Events) meters, the ingest and egress WebSockets) go to the rack that owns them, byte for byte,
/// without a parse in the supervisor.
pub fn tunnel(address: SocketAddr, head: &str, rest: &[u8], page: TcpStream) {
    let Ok(mut up) = TcpStream::connect_timeout(&address, Duration::from_secs(2)) else {
        let mut page = page;
        let _ = page.write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 2\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let _ = up.set_nodelay(true);
    if up.write_all(head.as_bytes()).and_then(|_| up.write_all(rest)).is_err() {
        return;
    }
    let _ = page.set_read_timeout(None);
    let _ = up.set_read_timeout(None);
    let (Ok(mut up_copy), Ok(mut page_copy)) = (up.try_clone(), page.try_clone()) else { return };
    let back = std::thread::Builder::new().name("rack-tunnel".into()).spawn(move || {
        let _ = std::io::copy(&mut up_copy, &mut page_copy);
        let _ = page_copy.shutdown(std::net::Shutdown::Both);
        let _ = up_copy.shutdown(std::net::Shutdown::Both);
    });
    let mut page = page;
    let _ = std::io::copy(&mut page, &mut up);
    let _ = up.shutdown(std::net::Shutdown::Both);
    let _ = page.shutdown(std::net::Shutdown::Both);
    if let Ok(back_thread) = back {
        let _ = back_thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A target or a header with a line break is not sent: it would start a second request.
    #[test]
    fn a_line_break_is_not_sent() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let timeout = Duration::from_millis(200);
        for (target, headers) in [("/a\r\n\r\nPOST /api/abandon", vec![]), ("/a", vec![("X-WBS-Target".to_string(), "/b\nx: y".to_string())])] {
            assert!(request(address, "POST", target, &headers, b"", timeout).is_err_and(|why| why.starts_with("a line break")), "{target:?}");
        }
    }
}
