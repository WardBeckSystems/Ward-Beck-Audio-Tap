// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP (HyperText Transfer Protocol) version 1.1 transport under crate::http (XTM (Ward-Beck XTM console) #27): a fixed pool of workers, never a thread for each request.
//!
//! Why a separate file: the transport (sockets, parse, pool) is one job. The routes are in http.rs, which uses this file.
//!
//! - Each socket (the Tap's port and the ports of the intercom panels) has one accept thread.
//! - The accept thread puts each connection in the queue of the pool. The pool has `WBS_HTTP_WORKERS` workers
//!   (default 4 × cores, 8 … 64). The queue holds 4 × that number.
//! - A worker keeps a connection for all its requests (keep-alive, 5 seconds idle). Then it takes the next connection.
//!   While another connection waits in the queue, a worker closes its idle connection and takes the waiting one.
//! - When the queue is full, the connection gets 503 at once.
//! - A long-lived stream (the Server-Sent Events of the meters and the flow, the ingest WebSocket) leaves the pool
//!   for its own thread. At most `WBS_HTTP_STREAMS` (64) streams run at a time. More get 503.
//!
//! Thus the number of threads is at most workers + streams + one for each socket, for any number of clients.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The maximum length of a request head (request line + headers). Why: a client must not fill the memory.
const MAXIMUM_HEAD: usize = 64 << 10;
/// The maximum size of a request body that the server reads. Why: a client must not fill the memory.
pub const MAXIMUM_BODY: usize = 16 << 20;
/// The time that a kept-alive connection waits for its next request. Then the server closes it.
/// Why: an idle client must not hold a worker.
const KEEP_ALIVE: Duration = Duration::from_secs(5);
/// How often an idle kept-alive connection looks at the queue. Why: a waiting connection must not wait for KEEP_ALIVE.
const IDLE_SLICE: Duration = Duration::from_millis(20);
/// The connections in the queue that no worker has taken. Why: `wait_for_request` gives up an idle connection for them.
static QUEUED: AtomicUsize = AtomicUsize::new(0);
/// The maximum time for the first request on a connection, and for each write. Why: a slow client must not hold a worker.
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest time for the whole head of a request, and for its whole body. Why: IO_TIMEOUT is the time of one read, so
/// a caller that sends one byte at a time could hold a worker of the pool for hours.
const HEAD_TIME: Duration = Duration::from_secs(10);
const BODY_TIME: Duration = Duration::from_secs(60);
/// The server logs a request that takes longer than this (a warning with its path and time). Why: it shows slow routes.
const SLOW: Duration = Duration::from_secs(2);

/// Reads a positive number from the environment variable `name`. Why: the pool sizes come from the environment.
fn environment_count(name: &str) -> Option<usize> {
    std::env::var(name).ok().and_then(|value| value.trim().parse().ok()).filter(|count| *count > 0)
}

/// Gives the number of workers in the pool: WBS_HTTP_WORKERS, else 4 × cores (8 … 64). The supervisor of a split Tap
/// has at least 2 for each process and 32 more.
/// Why: the pool and its queue are sized from it. Each call between two processes holds one worker of the supervisor
/// while it waits for its answer, and a call can lead to another (a route that reads a service); with 75 processes a
/// pool of 48 filled at the start and pages got 503.
pub fn workers() -> usize {
    static WORKER_COUNT: OnceLock<usize> = OnceLock::new();
    *WORKER_COUNT.get_or_init(|| {
        environment_count("WBS_HTTP_WORKERS").unwrap_or_else(|| {
            let worker_count = (4 * std::thread::available_parallelism().map(|parallelism| parallelism.get()).unwrap_or(2)).clamp(8, 64);
            if crate::racks::is_supervisor() {
                worker_count.max(2 * crate::racks::plan::racks().len() + 32)
            } else {
                worker_count
            }
        })
    })
}

/// Gives the maximum number of long-lived streams at a time: WBS_HTTP_STREAMS, else 64.
/// Why: each stream has its own thread, so the number must have a limit.
pub fn maximum_streams() -> usize {
    static STREAM_LIMIT: OnceLock<usize> = OnceLock::new();
    *STREAM_LIMIT.get_or_init(|| environment_count("WBS_HTTP_STREAMS").unwrap_or(64))
}

/// The number of streams that run now. Why: StreamSlot counts against maximum_streams().
static STREAMS: AtomicUsize = AtomicUsize::new(0);

/// The place of one stream in the `maximum_streams()`. The drop frees the place.
/// Why: http.rs takes a slot before it starts a stream thread, so that the stream count has a limit.
pub struct StreamSlot(());

impl StreamSlot {
    /// Takes a slot, or gives None when all slots are in use. Why: a stream past the limit gets 503.
    pub fn take() -> Option<StreamSlot> {
        let limit = maximum_streams();
        STREAMS.fetch_update(Ordering::AcqRel, Ordering::Acquire, |running| (running < limit).then_some(running + 1)).ok().map(|_| StreamSlot(()))
    }
}

impl Drop for StreamSlot {
    /// Frees the slot. Why: the stream thread ends.
    fn drop(&mut self) {
        STREAMS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// One parsed request. The server reads the full body. Why: the routes in http.rs get each request in this form.
pub struct Request {
    pub method: String,
    pub url: String,
    pub http11: bool,
    pub headers: Vec<(String, String)>,
    pub remote: Option<SocketAddr>,
    pub body: Vec<u8>,
    /// The server could not read the body as sent (for example, a bad Content-Length). The route answers it.
    pub body_error: Option<String>,
}

impl Request {
    /// Gives the value of the header `name` (case is not important). Why: the routes and the guard read headers.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
    /// Tells if the request has the header `name`. Why: a short form for the routes.
    pub fn has_header(&self, name: &str) -> bool {
        self.header(name).is_some()
    }
    /// Tells if the client keeps the connection for another request (the HTTP/1.0 and 1.1 rules).
    /// Why: the worker keeps or closes the connection from it.
    pub fn keep_alive(&self) -> bool {
        let connection_header = self.header("Connection").unwrap_or("").to_ascii_lowercase();
        if self.http11 {
            !connection_header.contains("close")
        } else {
            connection_header.contains("keep-alive")
        }
    }
}

/// A connection: its socket and the bytes that the server read after the last request.
/// Why: a client can send the next request in the same read (pipelining).
pub struct Connection {
    pub stream: TcpStream,
    pub buffer: Vec<u8>,
    /// The number of answers `respond` began on this connection. Why: after a panic in a route the worker answers
    /// 500 only when the route had not begun its own answer (Tap #75).
    answers: usize,
    /// The end of the time for the part of the request that is read now, or None between requests (`fill`).
    ends: Option<Instant>,
    /// The time for a head and for a body: HEAD_TIME and BODY_TIME. Why: a test takes shorter ones.
    head_time: Duration,
    body_time: Duration,
    /// Tells if the caller can use the Tap (http.rs `known_caller`). Why: the body of a caller that will be refused is
    /// not read; a test gives its own rule.
    known_caller: fn(&Request) -> bool,
}

/// Gives the end of the request head (after the blank line), if the buffer holds it. Why: next_request parses up to it.
fn find_head_end(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|window| window == b"\r\n\r\n").map(|position| position + 4)
}

impl Connection {
    /// Wraps an accepted socket: no delay, a write timeout. Why: each worker serves the socket through it.
    pub(crate) fn new(stream: TcpStream) -> Connection {
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        Connection { stream, buffer: Vec::new(), answers: 0, ends: None, head_time: HEAD_TIME, body_time: BODY_TIME, known_caller: crate::http::known_caller }
    }

    /// Reads up to 8 KiB more into the buffer. Gives 0 when the client closed. Why: the parse functions read through it.
    fn fill(&mut self) -> io::Result<usize> {
        if let Some(ends) = self.ends {
            let left = ends.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let _ = self.stream.set_read_timeout(Some(left.min(IO_TIMEOUT)));
        }
        let mut chunk = [0u8; 8192];
        let byte_count = self.stream.read(&mut chunk)?;
        self.buffer.extend_from_slice(&chunk[..byte_count]);
        Ok(byte_count)
    }

    /// Waits for the next request of a kept-alive connection. Gives false when the connection must close: the client
    /// closed it, it stayed idle for KEEP_ALIVE, or it is idle while another connection waits in the queue.
    ///
    /// Why: the clients keep more connections than a pool has workers (racks/client.rs), and a connection that is used
    /// again and again never reaches KEEP_ALIVE. With 8 workers and 9 callers, requests waited 10 seconds, then got 503.
    fn wait_for_request(&mut self, queued: &AtomicUsize) -> bool {
        if !self.buffer.is_empty() {
            return true;
        }
        let _ = self.stream.set_read_timeout(Some(IDLE_SLICE));
        let started = Instant::now();
        while started.elapsed() < KEEP_ALIVE {
            match self.fill() {
                Ok(byte_count) => return byte_count > 0,
                Err(read_error) if matches!(read_error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if queued.load(Ordering::Acquire) > 0 {
                        return false;
                    }
                }
                Err(_) => return false,
            }
        }
        false
    }

    /// Takes exactly `byte_count` bytes from the connection. Why: a body with a Content-Length, and each chunk.
    fn take_exact(&mut self, byte_count: usize) -> io::Result<Vec<u8>> {
        while self.buffer.len() < byte_count {
            if self.fill()? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(self.buffer.drain(..byte_count).collect())
    }

    /// Takes one CRLF (Carriage Return Line Feed) line. Why: the chunk sizes and trailers are lines.
    fn take_line(&mut self) -> io::Result<String> {
        loop {
            if let Some(line_end) = self.buffer.windows(2).position(|window| window == b"\r\n") {
                let line: Vec<u8> = self.buffer.drain(..line_end + 2).collect();
                return Ok(String::from_utf8_lossy(&line[..line_end]).into_owned());
            }
            if self.buffer.len() > MAXIMUM_HEAD || self.fill()? == 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
    }

    /// Reads the next request (`read_request`), each part within its time. Why: the worker loops on it for each request
    /// of a connection.
    pub fn next_request(&mut self) -> Result<Option<Request>, u16> {
        self.ends = Some(Instant::now() + self.head_time);
        let request = self.read_request();
        self.ends = None;
        let _ = self.stream.set_read_timeout(Some(IO_TIMEOUT));
        request
    }

    /// Reads a request. It gives None when the client closed, stopped (keep-alive) or sent no HTTP.
    /// It gives Err(status) for a request to refuse (431, 413, 400) before the connection closes.
    ///
    /// The body of a caller that the Tap refuses stays unread, and the connection closes after the answer. Why: a
    /// caller with no token must not fill the memory (16 MiB for each worker) or hold a worker.
    fn read_request(&mut self) -> Result<Option<Request>, u16> {
        let end = loop {
            if let Some(head_end) = find_head_end(&self.buffer) {
                break head_end;
            }
            if self.buffer.len() > MAXIMUM_HEAD {
                return Err(431);
            }
            match self.fill() {
                Ok(0) | Err(_) => return Ok(None),
                Ok(_) => {}
            }
        };
        let head: Vec<u8> = self.buffer.drain(..end).collect();
        let head = String::from_utf8_lossy(&head[..end - 4]).into_owned();
        let mut lines = head.split("\r\n");
        let mut request_line = lines.next().unwrap_or("").split_whitespace();
        let (Some(method), Some(url), Some(version)) = (request_line.next(), request_line.next(), request_line.next()) else { return Err(400) };
        if !version.starts_with("HTTP/1.") {
            return Err(400);
        }
        let headers: Vec<(String, String)> = lines
            .filter_map(|line| line.split_once(':').map(|(name, value)| (name.trim().to_string(), value.trim().to_string())))
            .collect();
        let mut request = Request {
            method: method.to_string(),
            url: url.to_string(),
            http11: version != "HTTP/1.0",
            headers,
            remote: self.stream.peer_addr().ok(),
            body: Vec::new(),
            body_error: None,
        };
        let chunked = request.header("Transfer-Encoding").is_some_and(|encoding| encoding.to_ascii_lowercase().contains("chunked"));
        let length = request.header("Content-Length").map(|value| value.trim().parse::<usize>());
        if !chunked && !matches!(length, Some(Ok(byte_count)) if byte_count > 0) {
            if let Some(Err(parse_error)) = length {
                request.body_error = Some(parse_error.to_string());
            }
            return Ok(Some(request));
        }
        if !(self.known_caller)(&request) {
            request.headers.retain(|(name, _)| !name.eq_ignore_ascii_case("Connection"));
            request.headers.push(("Connection".into(), "close".into()));
            request.body_error = Some("the body was not read".into());
            return Ok(Some(request));
        }
        self.ends = Some(Instant::now() + self.body_time);
        if request.header("Expect").is_some_and(|expectation| expectation.eq_ignore_ascii_case("100-continue")) {
            let _ = self.stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        }
        if let Some(Ok(byte_count)) = length.filter(|_| !chunked) {
            if byte_count > MAXIMUM_BODY {
                return Err(413);
            }
            request.body = self.take_exact(byte_count).map_err(|_| 400u16)?;
            return Ok(Some(request));
        }
        loop {
            let size = self.take_line().map_err(|_| 400u16)?;
            let size = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16).map_err(|_| 400u16)?;
            if size == 0 {
                // The trailers, up to the blank line.
                let mut trailer_bytes = 0;
                loop {
                    let trailer = self.take_line().map_err(|_| 400u16)?;
                    trailer_bytes += trailer.len() + 2;
                    if trailer_bytes > MAXIMUM_HEAD {
                        return Err(431);
                    }
                    if trailer.is_empty() {
                        break;
                    }
                }
                break;
            }
            // Compare with the room that is left: a sum with the client's number can overflow.
            if size > MAXIMUM_BODY - request.body.len() {
                return Err(413);
            }
            let part = self.take_exact(size + 2).map_err(|_| 400u16)?;
            request.body.extend_from_slice(&part[..size]);
        }
        Ok(Some(request))
    }
}

/// Gives the reason phrase of an HTTP status. Why: the status line and the stream answers need it.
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
        401 => "Unauthorized",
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

/// Writes one response with its Content-Length. Gives true when the connection can carry another request.
/// Why: all routes answer through it, so the Connection and Content-Length headers are always correct.
pub fn respond(connection: &mut Connection, http11: bool, keep: bool, status: u16, headers: &[(String, String)], body: &[u8]) -> bool {
    let mut keep = keep;
    connection.answers += 1;
    let mut head = format!("HTTP/{} {status} {}\r\n", if http11 { "1.1" } else { "1.0" }, reason(status));
    let mut said_connection = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("Content-Length") {
            continue;
        }
        if name.eq_ignore_ascii_case("Connection") {
            said_connection = true;
            if value.eq_ignore_ascii_case("close") {
                keep = false;
            }
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if !said_connection {
        head.push_str(if keep { "Connection: keep-alive\r\n" } else { "Connection: close\r\n" });
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    // A small answer in one write (one packet); a big one without a copy of its body (Tap #31: each copy of a 0.6 megabyte
    // body was one more big block in the supervisor's heap).
    let sent = if body.len() <= SMALL_ANSWER {
        let mut out = head.into_bytes();
        out.extend_from_slice(body);
        connection.stream.write_all(&out)
    } else {
        connection.stream.write_all(head.as_bytes()).and_then(|_| connection.stream.write_all(body))
    };
    sent.and_then(|_| connection.stream.flush()).is_ok() && keep
}

/// The biggest answer that `respond` copies behind its head to send both in one write. Why: see `respond`.
const SMALL_ANSWER: usize = 16 << 10;

/// The serve function of a socket: the Tap's API (Application Programming Interface), or a panel (its files, then the API).
/// Why: the pool serves the Tap's port and the panel ports with the same workers.
pub type Serve = fn(&mut Connection, Request, Option<&'static str>) -> Next;

/// The state after a request: keep the connection for the next, close it, or it went to its own stream thread.
/// Why: the worker must know if it still owns the connection.
pub enum Next {
    Keep,
    Close,
    Gone,
}

/// One accepted connection in the queue of the pool. Why: the accept thread gives it to a worker.
struct Job {
    stream: TcpStream,
    /// The time of the accept. A job that waited in the queue for more than IO_TIMEOUT gets 503 and does not run.
    /// (Its client has stopped. To run it only makes the jobs behind it wait longer.)
    queued: Instant,
    serve: Serve,
    panel: Option<&'static str>,
}

/// Gives the queue of the pool. The first call starts the workers. Why: all sockets share one pool.
fn queue() -> &'static SyncSender<Job> {
    static QUEUE: OnceLock<SyncSender<Job>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (sender, receiver) = sync_channel::<Job>(4 * workers());
        let receiver: Arc<Mutex<Receiver<Job>>> = Arc::new(Mutex::new(receiver));
        for worker_index in 0..workers() {
            let receiver = receiver.clone();
            let _ = std::thread::Builder::new().name(format!("http-{worker_index}")).spawn(move || loop {
                let job = match receiver.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).recv() {
                    Ok(job) => job,
                    Err(_) => return,
                };
                QUEUED.fetch_sub(1, Ordering::AcqRel);
                contain_panic(|| work(job));
            });
        }
        sender
    })
}

/// Gives the text of a panic. Why: the log line of a caught panic says why.
fn panic_text(panic_payload: &(dyn std::any::Any + Send)) -> String {
    panic_payload.downcast_ref::<&str>().map(|message| message.to_string()).or_else(|| panic_payload.downcast_ref::<String>().cloned()).unwrap_or_default()
}

/// Runs the whole work of one connection and catches a panic outside a route (the read of a request, the answer).
/// The connection closes and the worker lives on. Why: the pool does not start a new worker for one that died.
fn contain_panic(connection_work: impl FnOnce()) {
    if let Err(panic_payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(connection_work)) {
        wbs_log::error("http", &format!("panic in a connection: {} (closed, the worker goes on)", panic_text(&*panic_payload)));
    }
}

/// Serves one connection: each request until the client closes or the connection goes to a stream.
/// Why: this is the loop of each worker. A job that waited too long gets 503.
fn work(job: Job) {
    // The connection counts as busy from its accept to the end of its first answer, then for each answer; not while it
    // waits idle for the next request on a kept-alive connection (`drain`).
    let mut busy_now = Busy(true);
    let waited = job.queued.elapsed();
    if waited > IO_TIMEOUT {
        wbs_log::warn("http", &format!("a connection waited {} ms in the queue: answered 503", waited.as_millis()));
        busy(job.stream);
        return;
    }
    let mut connection = Connection::new(job.stream);
    let mut first = true;
    loop {
        if !first && busy_now.0 {
            busy_now.0 = false;
            ACTIVE.fetch_sub(1, Ordering::AcqRel);
        }
        if !first && !connection.wait_for_request(&QUEUED) {
            return;
        }
        match connection.next_request() {
            Ok(Some(request)) => {
                if !busy_now.0 {
                    busy_now.0 = true;
                    ACTIVE.fetch_add(1, Ordering::AcqRel);
                }
                // A call between the processes of a split Tap names its route and its caller.
                let inner = match (request.header("X-WBS-Target"), request.header("X-WBS-Rack-From")) {
                    (Some(target), from) => format!(" ({}{})", target.split('?').next().unwrap_or(""), from.map(|caller| format!(" from {caller}")).unwrap_or_default()),
                    (None, Some(caller)) => format!(" (from {caller})"),
                    _ => String::new(),
                };
                let (what, started) = (format!("{} {}{inner}", request.method, request.url.split('?').next().unwrap_or("")), Instant::now());
                let _page = PageAnswer::of(&request);
                let next = match serve_caught(job.serve, &mut connection, request, job.panel, &what) {
                    Some(next) => next,
                    None => return,
                };
                // A stream (SSE (Server-Sent Events), WebSocket) leaves the pool at once. A slow answer gets a line in the log.
                if started.elapsed() > SLOW && !matches!(next, Next::Gone) {
                    wbs_log::warn("http", &format!("slow: {what} took {} ms", started.elapsed().as_millis()));
                }
                match next {
                    // While the port drains (a rolling upgrade, roll.rs) a kept-alive connection closes after its
                    // answer: its next request goes to the new supervisor.
                    Next::Keep if !DRAIN.load(Ordering::Acquire) => first = false,
                    Next::Keep | Next::Close | Next::Gone => return,
                }
            }
            Ok(None) => return,
            Err(status) => {
                respond(&mut connection, true, false, status, &[], b"");
                return;
            }
        }
    }
}

/// Runs one route and catches its panic: the worker lives on (Tap #75: each panic took one worker of the pool for
/// good; at none left every request waited, then got 503). After a panic it logs the route and the panic once, answers
/// 500 when the route had not begun an answer, and gives None: the connection closes (its state is not known).
///
/// Why: a bug in one route must cost one answer, not the pool.
fn serve_caught(serve: Serve, connection: &mut Connection, request: Request, panel: Option<&'static str>, what: &str) -> Option<Next> {
    let (before, http11) = (connection.answers, request.http11);
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| serve(connection, request, panel))) {
        Ok(next) => Some(next),
        Err(panic_payload) => {
            let why = panic_text(&*panic_payload);
            wbs_log::error("http", &format!("panic in {what}: {why} (answered 500, the worker goes on)"));
            if connection.answers == before {
                respond(connection, http11, false, 500, &[("Connection".into(), "close".into())], b"");
            }
            None
        }
    }
}

/// The number of connections that are queued or being answered (not idle kept-alive ones). Why: `drain` waits for 0.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
/// True while the main port drains before the supervisor runs its new binary (roll.rs). Why: the accept thread stops
/// taking connections, so they wait in the socket's queue for the new supervisor.
static DRAIN: AtomicBool = AtomicBool::new(false);

/// True while a connection counts in ACTIVE; its drop takes the count off (also on a panic). Why: `drain` must not
/// wait forever.
struct Busy(bool);
impl Drop for Busy {
    fn drop(&mut self) {
        if self.0 {
            ACTIVE.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// The requests of pages that are being answered, without the long polls (`?wait=`). Why: `drain` gives them more time.
static PAGES: AtomicUsize = AtomicUsize::new(0);
/// The longest wait of `drain` for the answers in PAGES. Why: on a slow machine an answer took more than 3 seconds, and the
/// execution of the new binary cut it: the page got no answer at all (Tap #49).
const PAGE_WAIT: Duration = Duration::from_secs(20);

/// One request that counts in PAGES; its drop takes the count off. Why: also on a panic, as `Busy`.
struct PageAnswer;
impl PageAnswer {
    /// Counts `request` when a page waits for it. None for a call between the processes and for a long poll: both can hold
    /// 30 seconds, and their callers ask again.
    fn of(request: &Request) -> Option<PageAnswer> {
        let long_poll = request.url.split_once('?').is_some_and(|(_, query)| query.split('&').any(|pair| pair.starts_with("wait=")));
        if long_poll || request.has_header(crate::racks::TOKEN) {
            return None;
        }
        PAGES.fetch_add(1, Ordering::AcqRel);
        Some(PageAnswer)
    }
}
impl Drop for PageAnswer {
    fn drop(&mut self) {
        PAGES.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Stops the accept thread of the main port and waits (at most `wait`) until no connection is queued or answered,
/// and up to PAGE_WAIT for the answers to pages.
/// Gives true when it drained in time. `address` is the port: a connection to it wakes the accept thread.
///
/// Why: a rolling upgrade (roll.rs) runs the supervisor's new binary in place with the same listening socket; the
/// connections that arrive meanwhile wait in the socket's queue, and none is cut in the middle of its answer (user,
/// 2026-12-13: "each process should be replaced one at a time"; the port must answer throughout).
pub fn drain(address: std::net::SocketAddr, wait: Duration) -> bool {
    DRAIN.store(true, Ordering::Release);
    // The accept thread waits in accept(): one connection wakes it, and it parks after it queued that one.
    let _ = TcpStream::connect_timeout(&address, Duration::from_millis(500));
    let started = Instant::now();
    while started.elapsed() < wait || (started.elapsed() < PAGE_WAIT && PAGES.load(Ordering::Acquire) > 0) {
        if PARKED.load(Ordering::Acquire) && ACTIVE.load(Ordering::Acquire) == 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// Takes connections again after a `drain` whose execution of the new binary failed. Why: the port must not stay deaf.
pub fn undrain() {
    DRAIN.store(false, Ordering::Release);
}

/// True when the accept thread of the main port has parked (`drain`). Why: `drain` waits for it.
static PARKED: AtomicBool = AtomicBool::new(false);

/// Answers 503 on the accept thread, and does not wait for the client.
/// Why: when the queue is full, the client must know at once, and the accept thread must not stop.
fn busy(mut stream: TcpStream) {
    let _ = stream.set_nonblocking(true);
    let mut sink = [0u8; 16384];
    let _ = stream.read(&mut sink);
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    let _ = stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
    let _ = stream.shutdown(std::net::Shutdown::Write);
}

/// Accepts connections on `listener` until the Tap stops, and gives each one to the pool (503 when the queue is full).
/// Why: http.rs starts one accept thread for each socket.
pub fn accept(listener: TcpListener, serve: Serve, panel: Option<&'static str>) {
    let queue_sender = queue();
    for incoming in listener.incoming() {
        let Ok(stream) = incoming else { continue };
        ACTIVE.fetch_add(1, Ordering::AcqRel);
        // Counted before the send: a worker can take the job at once.
        QUEUED.fetch_add(1, Ordering::AcqRel);
        match queue_sender.try_send(Job { stream, queued: Instant::now(), serve, panel }) {
            Ok(()) => {}
            Err(TrySendError::Full(job)) => {
                ACTIVE.fetch_sub(1, Ordering::AcqRel);
                QUEUED.fetch_sub(1, Ordering::AcqRel);
                busy(job.stream)
            }
            Err(TrySendError::Disconnected(_)) => return,
        }
        // The main port drains (`drain`): take no more connections; they wait for the new supervisor.
        if panel.is_none() && DRAIN.load(Ordering::Acquire) {
            PARKED.store(true, Ordering::Release);
            while DRAIN.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(20));
            }
            PARKED.store(false, Ordering::Release);
        }
        if wbs_common::is_shutting_down() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A connected client socket and its server connection.
    fn pair() -> (TcpStream, Connection) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server_side, _) = listener.accept().unwrap();
        (client, Connection::new(server_side))
    }

    #[test]
    fn an_idle_connection_is_given_up_for_a_waiting_one() {
        let (_client, mut connection) = pair();
        let started = Instant::now();
        assert!(!connection.wait_for_request(&AtomicUsize::new(1)));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_request_that_came_is_served_while_another_waits() {
        let (mut client, mut connection) = pair();
        client.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        assert!(connection.wait_for_request(&AtomicUsize::new(1)));
        assert!(connection.next_request().unwrap().is_some());
    }

    #[test]
    fn parses_length_chunked_and_keep_alive() {
        let (mut client, mut connection) = pair();
        client.write_all(b"POST /api/x?y=1 HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\n\r\nabcGET / HTTP/1.0\r\n\r\n").unwrap();
        let request = connection.next_request().unwrap().unwrap();
        assert_eq!((request.method.as_str(), request.url.as_str(), request.body.as_slice(), request.keep_alive()), ("POST", "/api/x?y=1", &b"abc"[..], true));
        let request = connection.next_request().unwrap().unwrap();
        assert_eq!((request.method.as_str(), request.keep_alive(), request.http11), ("GET", false, false));
        client.write_all(b"POST /c HTTP/1.1\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n").unwrap();
        let request = connection.next_request().unwrap().unwrap();
        assert_eq!((request.body.as_slice(), request.keep_alive()), (&b"abcde"[..], false));
        client.write_all(b"POST /b HTTP/1.1\r\nContent-Length: x\r\n\r\n").unwrap();
        assert!(connection.next_request().unwrap().unwrap().body_error.is_some());
        drop(client);
        assert!(connection.next_request().unwrap().is_none());
    }

    /// A caller that sends a byte now and then holds the worker for the time of the head, or of the body, not longer.
    #[test]
    fn a_slow_request_ends_at_its_time() {
        for (start, status) in [("GET / HTTP/1.1\r\nHost: ", None), ("POST / HTTP/1.1\r\nContent-Length: 9000\r\n\r\n", Some(400)), ("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n", Some(400))] {
            let (mut client, mut connection) = pair();
            (connection.head_time, connection.body_time) = (Duration::from_millis(300), Duration::from_millis(300));
            client.write_all(start.as_bytes()).unwrap();
            let sender = std::thread::spawn(move || {
                let end = Instant::now() + Duration::from_secs(3);
                while Instant::now() < end && client.write_all(b"x: y\r\n").is_ok() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
            let started = Instant::now();
            assert_eq!(connection.next_request().err(), status, "{start}");
            assert!(started.elapsed() < Duration::from_secs(2), "{start}: {:?}", started.elapsed());
            drop(connection);
            sender.join().unwrap();
        }
    }

    /// The lines after the last chunk have a limit.
    #[test]
    fn endless_trailers_are_refused() {
        let (mut client, mut connection) = pair();
        let sender = std::thread::spawn(move || {
            let _ = client.write_all(b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n");
            let _ = client.write_all("a: b\r\n".repeat(20_000).as_bytes());
            let _ = client.write_all(b"\r\n");
        });
        assert_eq!(connection.next_request().err(), Some(431));
        drop(connection);
        sender.join().unwrap();
    }

    /// The body of a caller that will be refused is not read: the request comes at once, and the connection closes.
    #[test]
    fn the_body_of_an_unknown_caller_stays_unread() {
        let (mut client, mut connection) = pair();
        connection.known_caller = |_| false;
        client.write_all(b"POST / HTTP/1.1\r\nConnection: keep-alive\r\nContent-Length: 9000000\r\n\r\nabc").unwrap();
        let started = Instant::now();
        let request = connection.next_request().unwrap().unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(request.body.is_empty() && request.body_error.is_some() && !request.keep_alive());
    }

    #[test]
    fn responds_with_length() {
        let (mut client, mut connection) = pair();
        assert!(respond(&mut connection, true, true, 200, &[("Content-Type".into(), "text/plain".into())], b"hi"));
        assert!(!respond(&mut connection, true, true, 501, &[("Connection".into(), "close".into())], b""));
        drop(connection);
        let mut text = String::new();
        client.read_to_string(&mut text).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: keep-alive\r\nContent-Length: 2\r\n\r\nhi"));
        assert!(text.contains("HTTP/1.1 501 Not Implemented\r\nConnection: close\r\nContent-Length: 0"));
    }

    #[test]
    fn a_connection_stale_in_the_queue_is_answered_503_not_run() {
        fn never(_: &mut Connection, _: Request, _: Option<&'static str>) -> Next {
            panic!("a stale connection must not be served");
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server_side, _) = listener.accept().unwrap();
        client.write_all(b"GET /api/diagnostics HTTP/1.1\r\n\r\n").unwrap();
        let queued = Instant::now().checked_sub(IO_TIMEOUT + Duration::from_secs(1)).unwrap();
        work(Job { stream: server_side, queued, serve: never, panel: None });
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
    }

    /// The drain waits for a page's answer past its normal limit, but not for a long poll or a call between processes
    /// (Tap #49: a page lost its answer when the supervisor ran its new binary).
    #[test]
    fn a_drain_waits_for_a_page_not_for_a_long_poll() {
        let request_of = |url: &str, headers: Vec<(String, String)>| Request { method: "GET".into(), url: url.into(), http11: true, headers, remote: None, body: Vec::new(), body_error: None };
        assert!(PageAnswer::of(&request_of("/api/statebase?since=4&wait=30000", vec![])).is_none());
        assert!(PageAnswer::of(&request_of("/__rack/svc", vec![(crate::racks::TOKEN.into(), "x".into())])).is_none());
        let page = PageAnswer::of(&request_of("/api/timer", vec![])).expect("a page's request counts");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (address, started) = (listener.local_addr().unwrap(), Instant::now());
        let page_thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            drop(page);
        });
        drain(address, Duration::from_millis(50));
        undrain();
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(600) && took < Duration::from_secs(5), "{took:?}");
        page_thread.join().unwrap();
    }

    /// A route that panics 100 times (more than the workers of the pool) leaves the server answering: each panic gets
    /// 500, and the next request 200 (Tap #75).
    #[test]
    fn a_panic_in_a_route_keeps_the_worker() {
        fn route(connection: &mut Connection, request: Request, _: Option<&'static str>) -> Next {
            if request.url == "/panic" {
                panic!("test route panics");
            }
            respond(connection, request.http11, false, 200, &[], b"ok");
            Next::Close
        }
        let ask = |address: SocketAddr, path: &str| {
            let mut client = TcpStream::connect(address).unwrap();
            client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            write!(client, "GET {path} HTTP/1.1\r\nHost: h\r\n\r\n").unwrap();
            let mut answer = String::new();
            let _ = client.read_to_string(&mut answer);
            answer
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || accept(listener, route, Some("panic-test")));
        assert!(100 > workers(), "the test must panic more times than there are workers");
        for panic_index in 0..100 {
            let answer = ask(address, "/panic");
            assert!(answer.starts_with("HTTP/1.1 500"), "panic {panic_index}: {answer}");
        }
        let answer = ask(address, "/ok");
        assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("ok"), "{answer}");
    }

    /// A chunk that would take the body past MAXIMUM_BODY gets 413, also when its size is the largest number. After
    /// more such requests than the pool has workers, the server still answers.
    #[test]
    fn a_chunk_past_the_body_limit_is_refused() {
        fn route(connection: &mut Connection, request: Request, _: Option<&'static str>) -> Next {
            respond(connection, request.http11, false, 200, &[], b"ok");
            Next::Close
        }
        let ask = |address: SocketAddr, sent: &str| {
            let mut client = TcpStream::connect(address).unwrap();
            client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            client.write_all(sent.as_bytes()).unwrap();
            let mut answer = String::new();
            let _ = client.read_to_string(&mut answer);
            answer
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || accept(listener, route, Some("chunk-test")));
        let head = "POST /c HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n";
        for size in [usize::MAX, usize::MAX - 1, MAXIMUM_BODY] {
            let refused = format!("{head}1\r\na\r\n{size:x}\r\n");
            for request_index in 0..workers() + 1 {
                let answer = ask(address, &refused);
                assert!(answer.starts_with("HTTP/1.1 413"), "size {size:x}, request {request_index}: {answer}");
            }
        }
        let answer = ask(address, "GET /ok HTTP/1.1\r\nHost: h\r\n\r\n");
        assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("ok"), "{answer}");
    }

    #[test]
    fn a_panic_outside_a_route_is_contained() {
        contain_panic(|| panic!("test connection panics"));
    }

    #[test]
    fn stream_slots_are_bounded() {
        let held: Vec<StreamSlot> = std::iter::from_fn(StreamSlot::take).take(maximum_streams() + 5).collect();
        assert_eq!(held.len(), maximum_streams());
        assert!(StreamSlot::take().is_none());
        drop(held);
        assert!(StreamSlot::take().is_some());
    }
}
