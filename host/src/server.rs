// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP/1.1 transport under crate::http (XTM #27): a fixed pool of workers, never a thread per request.
//!
//! Each socket (the Tap's port and the intercom panels') has one accept thread. An accepted connection is queued for
//! the pool: `WBS_HTTP_WORKERS` workers (default 4 × cores, 8 … 64), a queue of 4 × that. A worker owns a connection
//! for its requests (keep-alive, 5 s idle) and goes back for the next. When the queue is full the connection is
//! answered 503 at once. A long-lived stream (the meters' and the flow's Server-Sent Events, the ingest WebSocket)
//! leaves the pool for a thread of its own, at most `WBS_HTTP_STREAMS` (64) at a time, 503 beyond. So the threads
//! are at most workers + streams + one per socket, however many connect.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Longest request head (request line + headers).
const MAX_HEAD: usize = 64 << 10;
/// Largest request body read.
pub const MAX_BODY: usize = 16 << 20;
/// A kept-alive connection waits this long for its next request before it is closed.
const KEEP_ALIVE: Duration = Duration::from_secs(5);
/// The first request on a connection, and any write, must not take longer.
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// A request that takes longer than this is logged (a warning with its path and time).
const SLOW: Duration = Duration::from_secs(2);

fn env_usize(name: &str) -> Option<usize> {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).filter(|n| *n > 0)
}

/// Workers in the pool: WBS_HTTP_WORKERS, else 4 × cores (8 … 64).
pub fn workers() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        env_usize("WBS_HTTP_WORKERS").unwrap_or_else(|| (4 * std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2)).clamp(8, 64))
    })
}

/// Long-lived streams at once: WBS_HTTP_STREAMS, else 64.
pub fn max_streams() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| env_usize("WBS_HTTP_STREAMS").unwrap_or(64))
}

static STREAMS: AtomicUsize = AtomicUsize::new(0);

/// A stream's place among the `max_streams()`; freed when dropped.
pub struct StreamSlot(());

impl StreamSlot {
    pub fn take() -> Option<StreamSlot> {
        let max = max_streams();
        STREAMS.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < max).then_some(n + 1)).ok().map(|_| StreamSlot(()))
    }
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        STREAMS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// One parsed request; the body is read whole.
pub struct Req {
    pub method: String,
    pub url: String,
    pub http11: bool,
    pub headers: Vec<(String, String)>,
    pub remote: Option<SocketAddr>,
    pub body: Vec<u8>,
    /// The body could not be read as sent (a bad Content-Length …): the route answers it.
    pub body_err: Option<String>,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    pub fn has_header(&self, name: &str) -> bool {
        self.header(name).is_some()
    }
    /// Whether the client keeps the connection for another request.
    pub fn keep_alive(&self) -> bool {
        let c = self.header("Connection").unwrap_or("").to_ascii_lowercase();
        if self.http11 {
            !c.contains("close")
        } else {
            c.contains("keep-alive")
        }
    }
}

/// A connection: its socket and what was read past the last request.
pub struct Conn {
    pub stream: TcpStream,
    pub buf: Vec<u8>,
}

fn find_head_end(b: &[u8]) -> Option<usize> {
    b.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

impl Conn {
    fn new(stream: TcpStream) -> Conn {
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        Conn { stream, buf: Vec::new() }
    }

    fn fill(&mut self) -> io::Result<usize> {
        let mut chunk = [0u8; 8192];
        let n = self.stream.read(&mut chunk)?;
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(n)
    }

    fn take_exact(&mut self, n: usize) -> io::Result<Vec<u8>> {
        while self.buf.len() < n {
            if self.fill()? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(self.buf.drain(..n).collect())
    }

    fn take_line(&mut self) -> io::Result<String> {
        loop {
            if let Some(i) = self.buf.windows(2).position(|w| w == b"\r\n") {
                let l: Vec<u8> = self.buf.drain(..i + 2).collect();
                return Ok(String::from_utf8_lossy(&l[..i]).into_owned());
            }
            if self.buf.len() > MAX_HEAD || self.fill()? == 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
    }

    /// The next request: None when the client closed, went quiet (keep-alive) or sent no HTTP; Err(status) for a
    /// request to refuse (431, 413, 400) before the connection closes.
    pub fn next_request(&mut self, first: bool) -> Result<Option<Req>, u16> {
        let _ = self.stream.set_read_timeout(Some(if first { IO_TIMEOUT } else { KEEP_ALIVE }));
        let end = loop {
            if let Some(e) = find_head_end(&self.buf) {
                break e;
            }
            if self.buf.len() > MAX_HEAD {
                return Err(431);
            }
            match self.fill() {
                Ok(0) | Err(_) => return Ok(None),
                Ok(_) => {}
            }
        };
        let _ = self.stream.set_read_timeout(Some(IO_TIMEOUT));
        let head: Vec<u8> = self.buf.drain(..end).collect();
        let head = String::from_utf8_lossy(&head[..end - 4]).into_owned();
        let mut lines = head.split("\r\n");
        let mut rl = lines.next().unwrap_or("").split_whitespace();
        let (Some(method), Some(url), Some(version)) = (rl.next(), rl.next(), rl.next()) else { return Err(400) };
        if !version.starts_with("HTTP/1.") {
            return Err(400);
        }
        let headers: Vec<(String, String)> = lines
            .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
            .collect();
        let mut rq = Req {
            method: method.to_string(),
            url: url.to_string(),
            http11: version != "HTTP/1.0",
            headers,
            remote: self.stream.peer_addr().ok(),
            body: Vec::new(),
            body_err: None,
        };
        let chunked = rq.header("Transfer-Encoding").is_some_and(|t| t.to_ascii_lowercase().contains("chunked"));
        let length = rq.header("Content-Length").map(|v| v.trim().parse::<usize>());
        if !chunked && !matches!(length, Some(Ok(n)) if n > 0) {
            if let Some(Err(e)) = length {
                rq.body_err = Some(e.to_string());
            }
            return Ok(Some(rq));
        }
        if rq.header("Expect").is_some_and(|e| e.eq_ignore_ascii_case("100-continue")) {
            let _ = self.stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        }
        if let Some(Ok(n)) = length.filter(|_| !chunked) {
            if n > MAX_BODY {
                return Err(413);
            }
            rq.body = self.take_exact(n).map_err(|_| 400u16)?;
            return Ok(Some(rq));
        }
        loop {
            let size = self.take_line().map_err(|_| 400u16)?;
            let size = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16).map_err(|_| 400u16)?;
            if size == 0 {
                // trailers, up to the blank line
                while !self.take_line().map_err(|_| 400u16)?.is_empty() {}
                break;
            }
            if rq.body.len() + size > MAX_BODY {
                return Err(413);
            }
            let part = self.take_exact(size + 2).map_err(|_| 400u16)?;
            rq.body.extend_from_slice(&part[..size]);
        }
        Ok(Some(rq))
    }
}

pub fn reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

/// Write one response. Returns whether the connection may carry another request.
pub fn respond(conn: &mut Conn, http11: bool, keep: bool, status: u16, headers: &[(String, String)], body: &[u8]) -> bool {
    let mut keep = keep;
    let mut head = format!("HTTP/{} {status} {}\r\n", if http11 { "1.1" } else { "1.0" }, reason(status));
    let mut said_connection = false;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("Content-Length") {
            continue;
        }
        if k.eq_ignore_ascii_case("Connection") {
            said_connection = true;
            if v.eq_ignore_ascii_case("close") {
                keep = false;
            }
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if !said_connection {
        head.push_str(if keep { "Connection: keep-alive\r\n" } else { "Connection: close\r\n" });
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    conn.stream.write_all(&out).and_then(|_| conn.stream.flush()).is_ok() && keep
}

/// What a socket serves: the Tap's API, or a panel (its files, then the API).
pub type Serve = fn(&mut Conn, Req, Option<&'static str>) -> Next;

/// After a request: keep the connection for the next, close it, or it has gone to a stream of its own.
pub enum Next {
    Keep,
    Close,
    Gone,
}

struct Job {
    conn: TcpStream,
    /// When it was accepted: one that waited in the queue past IO_TIMEOUT is answered 503, not run (its client
    /// has given up; running it only keeps the ones behind it waiting longer).
    queued: Instant,
    serve: Serve,
    panel: Option<&'static str>,
}

fn queue() -> &'static SyncSender<Job> {
    static Q: OnceLock<SyncSender<Job>> = OnceLock::new();
    Q.get_or_init(|| {
        let (tx, rx) = sync_channel::<Job>(4 * workers());
        let rx: Arc<Mutex<Receiver<Job>>> = Arc::new(Mutex::new(rx));
        for i in 0..workers() {
            let rx = rx.clone();
            let _ = std::thread::Builder::new().name(format!("http-{i}")).spawn(move || loop {
                let job = match rx.lock().unwrap_or_else(|e| e.into_inner()).recv() {
                    Ok(j) => j,
                    Err(_) => return,
                };
                work(job);
            });
        }
        tx
    })
}

fn work(job: Job) {
    let waited = job.queued.elapsed();
    if waited > IO_TIMEOUT {
        wbs_log::warn("http", &format!("a connection waited {} ms in the queue: answered 503", waited.as_millis()));
        busy(job.conn);
        return;
    }
    let mut conn = Conn::new(job.conn);
    let mut first = true;
    loop {
        match conn.next_request(first) {
            Ok(Some(rq)) => {
                let (what, t0) = (format!("{} {}", rq.method, rq.url.split('?').next().unwrap_or("")), Instant::now());
                let next = (job.serve)(&mut conn, rq, job.panel);
                // a stream (SSE, WebSocket) leaves the pool at once; a slow answer is worth a line in the log
                if t0.elapsed() > SLOW && !matches!(next, Next::Gone) {
                    wbs_log::warn("http", &format!("slow: {what} took {} ms", t0.elapsed().as_millis()));
                }
                match next {
                    Next::Keep => first = false,
                    Next::Close | Next::Gone => return,
                }
            }
            Ok(None) => return,
            Err(status) => {
                respond(&mut conn, true, false, status, &[], b"");
                return;
            }
        }
    }
}

/// Too busy: answered 503 on the accept thread, without waiting on the client.
fn busy(mut s: TcpStream) {
    let _ = s.set_nonblocking(true);
    let mut sink = [0u8; 16384];
    let _ = s.read(&mut sink);
    let _ = s.set_nonblocking(false);
    let _ = s.set_write_timeout(Some(Duration::from_millis(200)));
    let _ = s.write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
    let _ = s.shutdown(std::net::Shutdown::Write);
}

/// Accept forever on `listener`, handing each connection to the pool (503 when its queue is full).
pub fn accept(listener: TcpListener, serve: Serve, panel: Option<&'static str>) {
    let q = queue();
    for s in listener.incoming() {
        let Ok(s) = s else { continue };
        match q.try_send(Job { conn: s, queued: Instant::now(), serve, panel }) {
            Ok(()) => {}
            Err(TrySendError::Full(j)) => busy(j.conn),
            Err(TrySendError::Disconnected(_)) => return,
        }
        if wbs_common::is_shutting_down() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (TcpStream, Conn) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (s, _) = l.accept().unwrap();
        (c, Conn::new(s))
    }

    #[test]
    fn parses_length_chunked_and_keep_alive() {
        let (mut c, mut conn) = pair();
        c.write_all(b"POST /api/x?y=1 HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\n\r\nabcGET / HTTP/1.0\r\n\r\n").unwrap();
        let r = conn.next_request(true).unwrap().unwrap();
        assert_eq!((r.method.as_str(), r.url.as_str(), r.body.as_slice(), r.keep_alive()), ("POST", "/api/x?y=1", &b"abc"[..], true));
        let r = conn.next_request(false).unwrap().unwrap();
        assert_eq!((r.method.as_str(), r.keep_alive(), r.http11), ("GET", false, false));
        c.write_all(b"POST /c HTTP/1.1\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n").unwrap();
        let r = conn.next_request(false).unwrap().unwrap();
        assert_eq!((r.body.as_slice(), r.keep_alive()), (&b"abcde"[..], false));
        c.write_all(b"POST /b HTTP/1.1\r\nContent-Length: x\r\n\r\n").unwrap();
        assert!(conn.next_request(false).unwrap().unwrap().body_err.is_some());
        drop(c);
        assert!(conn.next_request(false).unwrap().is_none());
    }

    #[test]
    fn responds_with_length() {
        let (mut c, mut conn) = pair();
        assert!(respond(&mut conn, true, true, 200, &[("Content-Type".into(), "text/plain".into())], b"hi"));
        assert!(!respond(&mut conn, true, true, 501, &[("Connection".into(), "close".into())], b""));
        drop(conn);
        let mut s = String::new();
        c.read_to_string(&mut s).unwrap();
        assert!(s.starts_with("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: keep-alive\r\nContent-Length: 2\r\n\r\nhi"));
        assert!(s.contains("HTTP/1.1 501 Not Implemented\r\nConnection: close\r\nContent-Length: 0"));
    }

    #[test]
    fn a_connection_stale_in_the_queue_is_answered_503_not_run() {
        fn never(_: &mut Conn, _: Req, _: Option<&'static str>) -> Next {
            panic!("a stale connection must not be served");
        }
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (s, _) = l.accept().unwrap();
        c.write_all(b"GET /api/diagnostics HTTP/1.1\r\n\r\n").unwrap();
        let queued = Instant::now().checked_sub(IO_TIMEOUT + Duration::from_secs(1)).unwrap();
        work(Job { conn: s, queued, serve: never, panel: None });
        let mut r = String::new();
        c.read_to_string(&mut r).unwrap();
        assert!(r.starts_with("HTTP/1.1 503"), "{r}");
    }

    #[test]
    fn stream_slots_are_bounded() {
        let held: Vec<StreamSlot> = std::iter::from_fn(StreamSlot::take).take(max_streams() + 5).collect();
        assert_eq!(held.len(), max_streams());
        assert!(StreamSlot::take().is_none());
        drop(held);
        assert!(StreamSlot::take().is_some());
    }
}
