// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! HTTP between the processes of the Tap: one request with a kept-alive connection, and a raw tunnel for the streams.
//!
//! Why a separate file: the transport between the supervisor and the racks is one job. The server of each process
//! (server.rs) always answers with a Content-Length, so a small client is enough. It keeps up to 16 idle connections
//! for each address (a forwarded request then costs no connect), each for max. 4 s (the server closes at 5 s).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// One answer: the status, the headers and the body. Why: forward.rs and remote.rs read it.
pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Resp {
    /// Gives the value of the header `name` (case is not important). Why: the callers read Content-Type and UNROUTED.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    /// Gives the body as JSON (Null when it is not JSON). Why: the internal routes answer JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

/// The time that an idle connection stays in the pool. Why: under the server's 5 s keep-alive.
const IDLE: Duration = Duration::from_secs(4);
/// The most idle connections for one address. Why: the pool must stay small.
const MAX_IDLE: usize = 16;

/// Gives the pool of idle connections. Why: see the file comment.
fn pool() -> &'static Mutex<HashMap<SocketAddr, Vec<(TcpStream, Instant)>>> {
    static P: OnceLock<Mutex<HashMap<SocketAddr, Vec<(TcpStream, Instant)>>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

/// Takes an idle connection to `addr` that is still young, if there is one. Why: `request` tries it first.
fn pooled(addr: SocketAddr) -> Option<TcpStream> {
    let mut p = pool().lock().unwrap_or_else(|e| e.into_inner());
    let v = p.get_mut(&addr)?;
    while let Some((s, at)) = v.pop() {
        if at.elapsed() < IDLE {
            return Some(s);
        }
    }
    None
}

/// Puts a connection back into the pool. Why: the next request to the same rack reuses it.
fn park(addr: SocketAddr, s: TcpStream) {
    let mut p = pool().lock().unwrap_or_else(|e| e.into_inner());
    let v = p.entry(addr).or_default();
    if v.len() < MAX_IDLE {
        v.push((s, Instant::now()));
    }
}

/// Forgets the idle connections to `addr`. Why: a rack that restarted has a new port; the old ones are dead.
pub fn forget(addr: SocketAddr) {
    pool().lock().unwrap_or_else(|e| e.into_inner()).remove(&addr);
}

/// Sends one request to `addr` and reads the answer, in `timeout`. A kept-alive connection that the server closed
/// meanwhile is tried one time again on a new connection (only when nothing came back on it).
///
/// Why: the supervisor forwards each request of a page, and the racks call each other, through it.
pub fn request(addr: SocketAddr, method: &str, target: &str, headers: &[(String, String)], body: &[u8], timeout: Duration) -> Result<Resp, String> {
    request_with(addr, method, target, headers, body, timeout.min(Duration::from_secs(2)), timeout)
}

/// Sends like `request`, but gives up the connect after `connect` (the answer still has `timeout`).
///
/// Why (#39): on a loopback port a connect waits only when the rack's accept queue is full (a busy start-up). A call
/// that can be asked again (a service call, a birth) fails fast then, instead of holding a supervisor worker 2 s.
pub fn request_with(addr: SocketAddr, method: &str, target: &str, headers: &[(String, String)], body: &[u8], connect: Duration, timeout: Duration) -> Result<Resp, String> {
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n{}: {}\r\n", super::TOKEN, super::token());
    for (k, v) in headers {
        if !(k.eq_ignore_ascii_case("Content-Length") || k.eq_ignore_ascii_case("Host") || k.eq_ignore_ascii_case("Connection") || k.eq_ignore_ascii_case("Transfer-Encoding")) {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    let mut msg = head.into_bytes();
    msg.extend_from_slice(body);
    if let Some(s) = pooled(addr) {
        match exchange(s, &msg, timeout) {
            Ok((r, Some(s))) => {
                park(addr, s);
                return Ok(r);
            }
            Ok((r, None)) => return Ok(r),
            Err((false, _)) => {} // nothing came back: the server had closed it; try a new connection
            Err((true, e)) => return Err(e),
        }
    }
    let s = TcpStream::connect_timeout(&addr, connect.min(timeout)).map_err(|e| format!("{addr}: {e}"))?;
    let _ = s.set_nodelay(true);
    match exchange(s, &msg, timeout) {
        Ok((r, Some(s))) => {
            park(addr, s);
            Ok(r)
        }
        Ok((r, None)) => Ok(r),
        Err((_, e)) => Err(e),
    }
}

/// Writes `msg` on `s` and reads one answer. Gives the answer and the connection when it can carry another request.
/// The error tells if bytes of an answer came (true) or none (false). Why: `request` retries only the second case.
fn exchange(mut s: TcpStream, msg: &[u8], timeout: Duration) -> Result<(Resp, Option<TcpStream>), (bool, String)> {
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    s.write_all(msg).and_then(|_| s.flush()).map_err(|e| (false, e.to_string()))?;
    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    let mut chunk = [0u8; 16384];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        match s.read(&mut chunk) {
            Ok(0) => return Err((!buf.is_empty(), "closed before the answer".into())),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) => return Err((!buf.is_empty(), e.to_string())),
        }
        if buf.len() > 64 << 10 {
            return Err((true, "answer head too long".into()));
        }
    };
    let head = String::from_utf8_lossy(&buf[..end - 4]).into_owned();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or((true, format!("bad status line {status_line:?}")))?;
    let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect();
    let get = |n: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.to_ascii_lowercase());
    let len: usize = get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    // The body in one block of its own size, not grown by doubling (Tap #31: the supervisor's big blocks).
    let mut body = Vec::with_capacity(len.max(buf.len() - end));
    body.extend_from_slice(&buf[end..]);
    drop(buf);
    while body.len() < len {
        match s.read(&mut chunk) {
            Ok(0) => return Err((true, "closed in the body".into())),
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(e) => return Err((true, e.to_string())),
        }
    }
    body.truncate(len);
    let keep = status_line.starts_with("HTTP/1.1") && !get("connection").is_some_and(|c| c.contains("close"));
    Ok((Resp { status, headers, body }, keep.then_some(s)))
}

/// Joins a page's connection to a new connection to `addr`: it writes `head` and `rest` (the bytes of the page that
/// came after the head), then copies both ways until one side closes.
///
/// Why: the streams (the SSE meters, the ingest and egress WebSockets) go to the rack that owns them, byte for byte,
/// without a parse in the supervisor.
pub fn tunnel(addr: SocketAddr, head: &str, rest: &[u8], page: TcpStream) {
    let Ok(mut up) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else {
        let mut p = page;
        let _ = p.write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 2\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let _ = up.set_nodelay(true);
    if up.write_all(head.as_bytes()).and_then(|_| up.write_all(rest)).is_err() {
        return;
    }
    let _ = page.set_read_timeout(None);
    let _ = up.set_read_timeout(None);
    let (Ok(mut up2), Ok(mut page2)) = (up.try_clone(), page.try_clone()) else { return };
    let back = std::thread::Builder::new().name("rack-tunnel".into()).spawn(move || {
        let _ = std::io::copy(&mut up2, &mut page2);
        let _ = page2.shutdown(std::net::Shutdown::Both);
        let _ = up2.shutdown(std::net::Shutdown::Both);
    });
    let mut page = page;
    let _ = std::io::copy(&mut page, &mut up);
    let _ = up.shutdown(std::net::Shutdown::Both);
    let _ = page.shutdown(std::net::Shutdown::Both);
    if let Ok(h) = back {
        let _ = h.join();
    }
}
