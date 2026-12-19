// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The supervisor's routes: each request of a page goes to the rack that owns it, the streams go through as a tunnel,
//! and the racks reach each other through /__rack/.
//!
//! Why a separate file: the forwarding is the one job of the supervisor's port. http.rs keeps the guard, the site
//! files and the flow stream, and calls this file for the rest.
//!
//! - A page request → the owner (table.rs) → if it answers UNROUTED, the next rack, as the registry asks the next
//!   plugin in one process. The answer goes back with the supervisor's CORS headers.
//! - The meter stream, the ingest and the egress WebSockets → a byte tunnel to the owner (client::tunnel).
//! - /__rack/… (only with the shared secret): a rack asks for a route, a hop, a service or another rack.
//! - The pulse (each 1 s): a page that wants the Tap, or a hold in any rack, wakes all racks (wbs_common::demand).
//! - A POST that changed a module in another rack tells the master rack, so the change log names its client.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::OnceLock;
use std::time::Duration;

use super::client::{self, Resp};
use super::{plan, table, REMOTE, TOKEN, UNROUTED};
use crate::server::{self, Conn, Next, Req, StreamSlot};
use wbs_plugin::Reply;

/// The longest wait for a rack's answer (a STATEBASE long poll holds 30 s). Why: a slow route must still answer.
const ANSWER: Duration = Duration::from_secs(65);

/// The time of the last API request of a page (ms since the start, 0 = none). Why: the pulse wakes the racks.
static LAST_WANT: AtomicU64 = AtomicU64::new(0);
/// True when a page checked in since the last pulse (the patchbay's idle watchdog). Why: the pulse passes it on.
static CHECKIN: AtomicBool = AtomicBool::new(false);

/// Gives the ms since the start of the supervisor. Why: LAST_WANT counts in it.
fn now_ms() -> u64 {
    static T0: OnceLock<std::time::Instant> = OnceLock::new();
    T0.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// Notes an API request of a page (and its check-in). Why: http.rs calls it; the pulse reads it.
pub fn mark_want(checkin: bool) {
    LAST_WANT.store(now_ms(), Ordering::Release);
    if checkin {
        CHECKIN.store(true, Ordering::Release);
    }
}

/// Gives the headers of a page request to pass to a rack: all but the transport and the internal ones, plus the
/// page's address. Why: the rack logs and checks the page (Origin, X-WBS-Client, Sec-Fetch-Mode) as in one process.
fn pass_headers(rq: &Req) -> Vec<(String, String)> {
    let skip = ["host", "connection", "content-length", "transfer-encoding", "keep-alive", TOKEN, REMOTE];
    let mut h: Vec<(String, String)> = rq.headers.iter().filter(|(k, _)| !skip.iter().any(|s| k.eq_ignore_ascii_case(s))).cloned().collect();
    if let Some(a) = rq.remote {
        h.push((REMOTE.into(), a.to_string()));
    }
    h
}

/// Sends one request to the rack `rack`. Err when the rack does not run or does not answer. Why: all forwards.
pub fn send_to(rack: &str, method: &str, target: &str, headers: &[(String, String)], body: &[u8]) -> Result<Resp, String> {
    let addr = table::addr(rack).ok_or_else(|| format!("rack {rack} is not running"))?;
    client::request(addr, method, target, headers, body, ANSWER)
}

/// The longest connect for a call that may fail fast (a service call, a birth). Why (#39): see `send_to_quick`.
const QUICK_CONNECT: Duration = Duration::from_millis(250);

/// Sends like `send_to`, but gives up the connect after 250 ms and the answer after `answer`.
///
/// Why (#39): at start-up a rack whose accept queue is full held a supervisor worker for the 2 s connect timeout of
/// each /__rack/svc call (logged as 2006 ms); the callers of a service take a null and ask again.
pub fn send_to_quick(rack: &str, method: &str, target: &str, headers: &[(String, String)], body: &[u8], answer: Duration) -> Result<Resp, String> {
    let addr = table::addr(rack).ok_or_else(|| format!("rack {rack} is not running"))?;
    client::request_with(addr, method, target, headers, body, QUICK_CONNECT, answer)
}

/// Sends like `send_to`, but waits for a process that starts for the first time (`starting`). Why: `resolve` (a page's
/// request, a route of another process) uses it; the broadcasts (pulse, hop, birth) do not wait.
fn send_waiting(rack: &str, method: &str, target: &str, headers: &[(String, String)], body: &[u8]) -> Result<Resp, String> {
    let addr = table::addr(rack).or_else(|| starting(rack)).ok_or_else(|| format!("rack {rack} is not running"))?;
    client::request(addr, method, target, headers, body, ANSWER)
}

/// Waits up to 20 s for the address of `rack` when it starts for the first time (a pid, no port yet, no restart), or
/// while a rolling upgrade stops it and starts its new process (roll.rs).
/// None when it does not come, or when the process is not starting.
///
/// Why: a split Tap starts 75 processes at once; on a busy machine the last is ready many seconds after the port
/// answers. A request in that time waits for its process, as it waited on the state lock in one process, and does
/// not get 503. A process that restarts after a stop still answers 503 at once (the page tries again).
fn starting(rack: &str) -> Option<std::net::SocketAddr> {
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < end {
        let r = table::all().into_iter().find(|r| r.name == rack)?;
        // A first start (or a rack the staggered boot has not started yet, #39), or a rolling upgrade that replaces
        // this process (roll.rs): wait.
        if !r.rolling && ((r.pid.is_none() && !super::supervisor::booting()) || r.restarts > 0) {
            return None;
        }
        if let Some(a) = table::addr(rack) {
            return Some(a);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

/// Gives the answer of the rack that owns `path`: the learned owner, else the racks that claim it (best first), else
/// each other rack in the plan's order; never the rack `exclude`. A rack that answers UNROUTED passes. None: no rack
/// owns it. An owner that is down (restarting) gives 503.
///
/// Why: the catalogues can miss or overclaim a route; the asking order makes the first answer the right one, and the
/// learned owner makes the next request direct.
pub fn resolve(method: &str, target: &str, path: &str, headers: &[(String, String)], body: &[u8], exclude: Option<&str>, probe: bool) -> Option<Resp> {
    // Only the processes with plugins serve routes (a worker process has none).
    let all = plan::serving();
    let ranked = table::ranked(path);
    let mut order: Vec<&'static str> = match table::learned_owner(path) {
        Some(Some(r)) => vec![r],
        Some(None) => Vec::new(),
        None => Vec::new(),
    };
    let known_none = matches!(table::learned_owner(path), Some(None));
    if !known_none {
        let rest: &[&'static str] = if probe { &all } else { &[] };
        for r in ranked.iter().chain(rest.iter()) {
            if !order.contains(r) {
                order.push(r);
            }
        }
    }
    order.retain(|r| Some(*r) != exclude);
    let mut silent = false;
    for (i, rack) in order.iter().enumerate() {
        // The first owner may still start; the others are asked only when they run.
        let sent = if i == 0 { send_waiting(rack, method, target, headers, body) } else { send_to(rack, method, target, headers, body) };
        match sent {
            Ok(r) if r.header(UNROUTED).is_some() => continue,
            Ok(r) => {
                table::learn(path, Some(rack));
                return Some(r);
            }
            // The first owner is down: the page tries again soon (the rack restarts).
            Err(e) if i == 0 && ranked.first() == Some(rack) => {
                wbs_log::log_limited(wbs_log::Level::Warn, "processes", &format!("down:{rack}"), Duration::from_secs(10), &format!("{method} {path}: {e}"));
                return Some(Resp { status: 503, headers: vec![("Retry-After".into(), "2".into())], body: Vec::new() });
            }
            Err(_) => silent = true,
        }
    }
    // Only when each of them said no: a process that did not answer may own it.
    if probe && !silent && order.len() + exclude.iter().count() >= all.len() {
        table::learn(path, None);
    }
    None
}

/// Turns a rack's answer into the supervisor's reply: its status, its Content-Type and other headers, its body; the
/// transport, CORS and internal headers go (http::send adds the supervisor's own CORS). The plugin's
/// Access-Control-Expose-Headers stays: it names the plugin's own headers (X-Cursor, X-Frames of /pcm), which the
/// page must read. Why: the page sees one Tap.
pub fn to_reply(r: Resp) -> Reply {
    let drop = ["content-length", "connection", "keep-alive", "vary", UNROUTED, "x-wbs-error"];
    let cors = |k: &str| {
        let k = k.to_ascii_lowercase();
        k.starts_with("access-control-") && k != "access-control-expose-headers"
    };
    let headers = r.headers.into_iter().filter(|(k, _)| !drop.iter().any(|d| k.eq_ignore_ascii_case(d)) && !cors(k)).collect();
    Reply::Raw(r.status, headers, r.body)
}

/// Answers a page's GET or POST through the rack that owns it. None: no rack owns the path. Why: http.rs calls it
/// for each route that is not the supervisor's own. A POST that changed a module in another rack tells the master.
pub fn page(rq: &Req, path: &str, query: &str, body: &[u8]) -> Option<Reply> {
    let target = if query.is_empty() { path.to_string() } else { format!("{path}?{query}") };
    let headers = pass_headers(rq);
    let r = resolve(&rq.method, &target, path, &headers, body, None, true)?;
    if rq.method == "POST" && r.status < 400 {
        after_post(path, &client_of(rq), body);
    }
    Some(to_reply(r))
}

/// Answers a GET through the rack that owns it, as a page GET without headers (`probe`: ask every rack when no
/// catalogue names the path). Why: http.rs asks it for each GET that is not the supervisor's own, and the flow
/// stream (stream.rs) for each wanted target: the flow joins the answers of all racks into one stream.
pub fn get(path: &str, query: &str, probe: bool) -> Option<Reply> {
    let target = if query.is_empty() { path.to_string() } else { format!("{path}?{query}") };
    resolve("GET", &target, path, &[], b"", None, probe).map(to_reply)
}

/// Gives the client of a page request: its X-WBS-Client (max. 64 characters), else its address (as http.rs does).
/// Why: the master's change log names the client of each change.
fn client_of(rq: &Req) -> String {
    rq.header("X-WBS-Client").map(str::trim).filter(|c| !c.is_empty()).map(|c| c.chars().filter(|x| !x.is_control()).take(64).collect()).unwrap_or_else(|| rq.remote.map(|a| a.ip().to_string()).unwrap_or_else(|| "tap".into()))
}

/// The work after a page POST that a rack took: the master rack hears of the change (the change log), and a new
/// profile or TEST MODE goes to every rack. Done on one thread, so the page does not wait.
/// Why: in one process the registry heard each POST; the profile was one state for all plugins.
fn after_post(path: &str, client: &str, body: &[u8]) {
    static TX: OnceLock<SyncSender<(String, String, Vec<u8>)>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = sync_channel::<(String, String, Vec<u8>)>(256);
        wbs_common::spawn_named("racks-after-post", move || {
            for (path, client, body) in rx {
                if path == "/api/profile" {
                    for rack in plan::racks() {
                        let _ = send_to(rack, "POST", "/__rack/profile", &[], &body);
                    }
                    super::child::apply_profile(&body);
                }
                let b = serde_json::json!({"path": path, "client": client}).to_string();
                let _ = send_to(plan::MASTER, "POST", "/__rack/touched", &[], b.as_bytes());
            }
        });
        tx
    });
    let _ = tx.try_send((path.to_string(), client.to_string(), body.to_vec()));
}

/// Moves a page's stream (SSE, WebSocket) to its own thread and joins it to the rack `rack`. Why: the streams go
/// byte for byte; the rack answers the head (its own CORS, from the page's Origin, the same guard rules).
pub fn tunnel(conn: &mut Conn, rq: Req, rack: &str) -> Next {
    let Some(addr) = table::addr(rack) else {
        let ok = server::respond(conn, rq.http11, false, 503, &[("Retry-After".into(), "2".into())], b"");
        return if ok { Next::Keep } else { Next::Close };
    };
    let Some(slot) = StreamSlot::take() else {
        let _ = server::respond(conn, rq.http11, false, 503, &[("Retry-After".into(), "2".into())], b"");
        return Next::Close;
    };
    let mut head = format!("{} {} HTTP/1.1\r\n{TOKEN}: {}\r\n", rq.method, rq.url, super::token());
    for (k, v) in pass_headers(&rq) {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("Host: 127.0.0.1\r\n");
    if let Some(u) = rq.header("Connection") {
        head.push_str(&format!("Connection: {u}\r\n"));
    }
    head.push_str("\r\n");
    let Ok(stream) = conn.stream.try_clone() else { return Next::Close };
    let rest = std::mem::take(&mut conn.buf);
    // The page that holds the stream, for the CM444 list (crate::pages, XTM.WBSps.ca#102).
    let page = crate::pages::open(&rq);
    let spawned = std::thread::Builder::new().name("http-stream".into()).spawn(move || {
        let _slot = slot;
        let _page = page;
        client::tunnel(addr, &head, &rest, stream);
    });
    if spawned.is_err() {
        return Next::Close;
    }
    Next::Gone
}

/// Writes a rack's answer, as it is, to a rack that asked through /__rack/. Why: the internal routes relay answers.
fn relay(conn: &mut Conn, rq: &Req, r: Resp) -> Next {
    let headers: Vec<(String, String)> = r.headers.into_iter().filter(|(k, _)| !["content-length", "connection"].iter().any(|d| k.eq_ignore_ascii_case(d))).collect();
    if server::respond(conn, rq.http11, rq.keep_alive(), r.status, &headers, &r.body) {
        Next::Keep
    } else {
        Next::Close
    }
}

/// Writes a JSON answer to a rack. Why: the internal routes of the supervisor answer JSON.
fn json(conn: &mut Conn, rq: &Req, status: u16, v: &serde_json::Value) -> Next {
    let h = [("Content-Type".to_string(), "application/json".to_string())];
    if server::respond(conn, rq.http11, rq.keep_alive(), status, &h, v.to_string().as_bytes()) {
        Next::Keep
    } else {
        Next::Close
    }
}

/// Serves /__rack/… on the supervisor's port: only for a request with the shared secret (else 404, as if it were
/// not there). Why: the racks reach the table, the routes, the hops and the services of the other racks here.
///
/// - GET  /__rack/table                    the racks, their plugins, endpoints and services
/// - POST /__rack/route                    a route that no plugin of the asking rack owns (X-WBS-Method, X-WBS-Target)
/// - ANY  /__rack/to/<rack>/<what>         to /__rack/<what> of that rack (a stand-in plugin's call, devices, params)
/// - GET  /__rack/hop?flow=                the hop of a flow that another rack makes
/// - POST /__rack/svc                      a call of a service that another rack provides ({svc, m, a})
/// - GET  /__rack/wake?rack=               a plugin wants its lazy worker process (racks.toml `lazy`) to run: it
///   starts now if it does not run; answers {rack, running, started}
/// - GET  /__rack/sleep?rack=              a plugin no longer wants its lazy worker process: it stops until the next
///   want; answers {rack, stopped}
/// - GET  /__rack/birth?flow=              a reader wants the ring of a flow that another process writes: its writer
///   makes the ring soon (rings on want across the processes); answers {queued} at once, the search runs on the
///   birth lane
pub fn internal(conn: &mut Conn, rq: Req, path: &str, query: &str) -> Next {
    if !super::trusted(&rq) {
        return if server::respond(conn, rq.http11, rq.keep_alive(), 404, &[], b"") { Next::Keep } else { Next::Close };
    }
    let from = rq.header("X-WBS-Rack-From").map(str::to_string);
    let x = |k: &str| rq.header(k).map(str::to_string).unwrap_or_default();
    match path {
        "/__rack/table" => json(conn, &rq, 200, &table::json()),
        "/__rack/route" => {
            let (method, target) = (x("X-WBS-Method"), x("X-WBS-Target"));
            let p = target.split('?').next().unwrap_or("").to_string();
            let post = method != "GET";
            let headers = vec![("X-WBS-Method".to_string(), method), ("X-WBS-Target".to_string(), target), ("X-WBS-Client".to_string(), x("X-WBS-Client"))];
            match resolve("POST", "/__rack/call", &p, &headers, &rq.body, from.as_deref(), true) {
                Some(r) => {
                    // A plugin of one rack changed a module of another (LOGIC sets a fader): the master's log hears it.
                    if post && r.status < 400 && r.header("X-WBS-Error").is_none() && from.as_deref() != Some(plan::MASTER) {
                        after_post(&p, &x("X-WBS-Client"), &rq.body);
                    }
                    relay(conn, &rq, r)
                }
                None => relay(conn, &rq, Resp { status: 404, headers: vec![(UNROUTED.into(), "1".into())], body: Vec::new() }),
            }
        }
        "/__rack/hop" => {
            let flow = wbs_plugin::reply::qs_first(query, "flow").unwrap_or_default();
            json(conn, &rq, 200, &hop(&flow, from.as_deref()))
        }
        "/__rack/wake" => {
            let rack = wbs_plugin::reply::qs_first(query, "rack").unwrap_or_default();
            match super::supervisor::wake(&rack) {
                Ok(started) => json(conn, &rq, 200, &serde_json::json!({"rack": rack, "running": true, "started": started})),
                Err(e) => json(conn, &rq, 409, &serde_json::json!({"rack": rack, "running": false, "error": e})),
            }
        }
        "/__rack/sleep" => {
            let rack = wbs_plugin::reply::qs_first(query, "rack").unwrap_or_default();
            match super::supervisor::sleep(&rack) {
                Ok(stopped) => json(conn, &rq, 200, &serde_json::json!({"rack": rack, "stopped": stopped})),
                Err(e) => json(conn, &rq, 409, &serde_json::json!({"rack": rack, "error": e})),
            }
        }
        "/__rack/birth" => {
            let flow = wbs_plugin::reply::qs_first(query, "flow").unwrap_or_default();
            json(conn, &rq, 200, &queue_birth(flow, from))
        }
        "/__rack/svc" => {
            let v: serde_json::Value = serde_json::from_slice(&rq.body).unwrap_or_default();
            let owner = table::service_owner(v["svc"].as_str().unwrap_or(""));
            if Some(owner) == from.as_deref() {
                return json(conn, &rq, 200, &serde_json::Value::Null);
            }
            match send_to_quick(owner, "POST", "/__rack/svc", &[], &rq.body, ANSWER) {
                Ok(r) => relay(conn, &rq, r),
                Err(_) => json(conn, &rq, 503, &serde_json::Value::Null),
            }
        }
        _ => match path.strip_prefix("/__rack/to/").and_then(|r| r.split_once('/')) {
            Some((rack, what)) => {
                let target = if query.is_empty() { format!("/__rack/{what}") } else { format!("/__rack/{what}?{query}") };
                let headers: Vec<(String, String)> = rq.headers.iter().filter(|(k, _)| k.to_ascii_lowercase().starts_with("x-wbs-") && !k.eq_ignore_ascii_case(TOKEN)).cloned().collect();
                match send_to(rack, &rq.method, &target, &headers, &rq.body) {
                    Ok(r) => relay(conn, &rq, r),
                    Err(_) => relay(conn, &rq, Resp { status: 503, headers: vec![("Retry-After".into(), "2".into())], body: Vec::new() }),
                }
            }
            None => json(conn, &rq, 404, &serde_json::Value::Null),
        },
    }
}

/// Gives the hop of `flow` from the first other rack that makes it (the rack that answered last time first).
/// Why: the signal path (wbs_plugin::path) walks through the racks of other processes.
fn hop(flow: &str, from: Option<&str>) -> serde_json::Value {
    static SEEN: OnceLock<std::sync::Mutex<std::collections::HashMap<String, &'static str>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    let first = seen.lock().unwrap_or_else(|e| e.into_inner()).get(flow).copied();
    let mut order: Vec<&'static str> = first.into_iter().collect();
    order.extend(plan::serving().into_iter().filter(|r| Some(*r) != first));
    let target = format!("/__rack/hop?flow={}", super::enc(flow));
    for rack in order.into_iter().filter(|r| Some(*r) != from) {
        if let Ok(r) = send_to(rack, "GET", &target, &[], b"") {
            let v = r.json();
            if !v.is_null() {
                let mut s = seen.lock().unwrap_or_else(|e| e.into_inner());
                if s.len() > 4096 {
                    s.clear();
                }
                s.insert(flow.to_string(), rack);
                return v;
            }
        }
    }
    serde_json::Value::Null
}

/// The threads of the birth lane. Why: a few searches at a time; each one asks many processes at once.
const BIRTH_LANES: usize = 3;
/// The most births waiting in the lane. Why: a full lane drops the want; the reader asks again 2 s later (wbs_mxl).
const BIRTH_QUEUE: usize = 256;
/// The longest wait for one process's birth answer. Why: `birth_local` only maps a ring; a slower process is busy.
const BIRTH_ANSWER: Duration = Duration::from_secs(5);

/// The flows whose search is queued or running. Why: a second want of the same flow shares the first search.
fn births_in_flight() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static F: OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    F.get_or_init(Default::default)
}

/// Gives the birth lane: `BIRTH_LANES` named threads that run `birth` for each queued flow.
fn birth_lane() -> &'static SyncSender<(String, Option<String>)> {
    static L: OnceLock<SyncSender<(String, Option<String>)>> = OnceLock::new();
    L.get_or_init(|| {
        let (tx, rx) = sync_channel::<(String, Option<String>)>(BIRTH_QUEUE);
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
        for i in 0..BIRTH_LANES {
            let rx = rx.clone();
            let _ = std::thread::Builder::new().name(format!("rack-birth-{i}")).spawn(move || loop {
                let job = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                let Ok((flow, from)) = job else { return };
                let t = std::time::Instant::now();
                let born = birth(&flow, from.as_deref());
                births_in_flight().lock().unwrap_or_else(|e| e.into_inner()).remove(&flow);
                if t.elapsed() > Duration::from_secs(1) {
                    wbs_log::info("processes", &format!("birth of {flow}: {} after {} ms", born["born"].as_str().unwrap_or("no writer"), t.elapsed().as_millis()));
                }
            });
        }
        tx
    })
}

/// The birth asks since the start: the asks, and for each flow its count, its asks in the current 2 s window (with
/// the window's start), and the processes that asked; the most asks of one flow in one 2 s window, and that flow.
/// Why: Tap #82: a flow asked for its ring again and again (thousands in one Self-Test) shows here.
#[derive(Default)]
struct BirthTally {
    asks: u64,
    flows: std::collections::HashMap<String, FlowAsks>,
    worst: (u64, String),
    logged: Option<std::time::Instant>,
}

/// The asks of one flow. Why: see `BirthTally`.
#[derive(Default)]
struct FlowAsks {
    count: u64,
    window: Option<(std::time::Instant, u64)>,
    from: std::collections::BTreeSet<String>,
}

/// The window of the ask rate. Why: each reader asks at most once each 2 s (wbs_mxl `want_remote`); the goal of #82 is
/// one ask for each flow in it, across every process.
const BIRTH_WINDOW: Duration = Duration::from_secs(2);
/// The time between two tally lines. Why: one line a minute at the most, and only while asks come.
const BIRTH_TALLY: Duration = Duration::from_secs(60);

/// The birth tally of this supervisor. Why: see `BirthTally`.
fn birth_tally() -> std::sync::MutexGuard<'static, BirthTally> {
    static T: OnceLock<std::sync::Mutex<BirthTally>> = OnceLock::new();
    T.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Counts one ask for `flow` from the process `from`; logs the tally at most once a minute while asks come.
///
/// Why: Tap #82: the line (and GET /api/processes `births`) names a flow asked more than once in 2 s, by many
/// processes at once or because it never gets its ring.
fn tally_birth_ask(flow: &str, from: Option<&str>) {
    let now = std::time::Instant::now();
    let mut t = birth_tally();
    t.asks += 1;
    if t.flows.len() < 4096 || t.flows.contains_key(flow) {
        let f = t.flows.entry(flow.to_string()).or_default();
        f.count += 1;
        f.from.insert(from.unwrap_or("?").to_string());
        let n = match f.window {
            Some((at, n)) if now.duration_since(at) < BIRTH_WINDOW => n + 1,
            _ => 1,
        };
        f.window = Some((if n == 1 { now } else { f.window.map_or(now, |w| w.0) }, n));
        if n > t.worst.0 {
            t.worst = (n, flow.to_string());
        }
    }
    if t.logged.is_some_and(|at| now.duration_since(at) < BIRTH_TALLY) {
        return;
    }
    t.logged = Some(now);
    let line = birth_line(&t);
    drop(t);
    wbs_log::info("processes", &line);
}

/// Gives the tally line: the asks, the flows, the most asked flow with its askers, and the worst 2 s window.
fn birth_line(t: &BirthTally) -> String {
    let top = t.flows.iter().max_by_key(|(_, f)| f.count);
    let top = top.map_or(String::new(), |(id, f)| {
        format!("; most: {id} ×{} (from {})", f.count, f.from.iter().map(String::as_str).collect::<Vec<_>>().join(", "))
    });
    format!("birth asks since start: {} for {} flows{top}; most in 2 s: {} ×{}", t.asks, t.flows.len(), t.worst.1, t.worst.0)
}

/// Gives the birth tally for GET /api/processes: {asks, flows, most_in_2s, most_in_2s_flow, top: [[flow, asks] …10]}.
fn births_json() -> serde_json::Value {
    let t = birth_tally();
    let mut top: Vec<(&String, u64)> = t.flows.iter().map(|(k, f)| (k, f.count)).collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    top.truncate(10);
    serde_json::json!({"asks": t.asks, "flows": t.flows.len(), "most_in_2s": t.worst.0, "most_in_2s_flow": t.worst.1, "top": top})
}

/// Queues the search for the writer of `flow` on the birth lane and answers at once: {queued: true}, or {queued:
/// false} when the lane is full (the reader asks again in 2 s).
///
/// Why (#39): each search held a supervisor worker while it asked ~80 processes, and at start-up the births filled
/// the workers: pages got 503 after 10 s in the queue. The reader (remote.rs `birth`) never reads the answer: it finds
/// the ring at its next look.
fn queue_birth(flow: String, from: Option<String>) -> serde_json::Value {
    if flow.is_empty() {
        return serde_json::json!({"queued": false});
    }
    tally_birth_ask(&flow, from.as_deref());
    // One search for each flow each 2 s, whatever the number of processes that read it (#82): each reader asks at
    // most once each 2 s, and a search asks every process.
    {
        static LAST: OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> = OnceLock::new();
        let mut last = LAST.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        if last.get(&flow).is_some_and(|t| t.elapsed() < BIRTH_WINDOW) {
            return serde_json::json!({"queued": true});
        }
        if last.len() > 4096 {
            last.clear();
        }
        last.insert(flow.clone(), std::time::Instant::now());
    }
    {
        let mut f = births_in_flight().lock().unwrap_or_else(|e| e.into_inner());
        if !f.insert(flow.clone()) {
            return serde_json::json!({"queued": true});
        }
    }
    match birth_lane().try_send((flow, from)) {
        Ok(()) => serde_json::json!({"queued": true}),
        Err(std::sync::mpsc::TrySendError::Full((flow, _)) | std::sync::mpsc::TrySendError::Disconnected((flow, _))) => {
            births_in_flight().lock().unwrap_or_else(|e| e.into_inner()).remove(&flow);
            serde_json::json!({"queued": false})
        }
    }
}

/// Asks the processes (the one that answered last time first) to give the flow `flow` its ring now; stops at the
/// first that has the flow. Gives {born: process} or {born: null}.
///
/// Why: a flow is born at its first want (wbs_mxl birth.rs). In a split Tap the want is in the reader's process and the
/// flow in its writer's: the reader sees the flow_def.json of the unborn flow, and asks here (shm.rs, wbs_mxl
/// `provide_remote_birth`). Then the reader finds the ring at its next look.
fn birth(flow: &str, from: Option<&str>) -> serde_json::Value {
    static SEEN: OnceLock<std::sync::Mutex<std::collections::HashMap<String, &'static str>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    let first = seen.lock().unwrap_or_else(|e| e.into_inner()).get(flow).copied();
    let mut order: Vec<&'static str> = first.into_iter().collect();
    order.extend(plan::racks().into_iter().filter(|r| Some(*r) != first));
    let target = format!("/__rack/birth?flow={}", super::enc(flow));
    let ask = |rack: &str| send_to_quick(rack, "GET", &target, &[], b"", BIRTH_ANSWER).is_ok_and(|r| r.json()["born"] == true);
    // The writer that answered last time first; else all processes at once (one of 75 writes the flow: asked one by
    // one, a busy machine took seconds, and a reader saw silence that long).
    let born = match first.filter(|r| Some(*r) != from && ask(r)) {
        Some(r) => Some(r),
        None => std::thread::scope(|sc| {
            let asks: Vec<_> = order
                .into_iter()
                // A process with no port yet (starting) cannot answer: skip it, the reader asks again.
                .filter(|r| Some(*r) != from && Some(*r) != first && table::addr(r).is_some())
                .map(|r| (r, sc.spawn(|| ask(r))))
                .collect();
            asks.into_iter().filter_map(|(r, h)| h.join().unwrap_or(false).then_some(r)).next()
        }),
    };
    if let Some(rack) = born {
        let mut s = seen.lock().unwrap_or_else(|e| e.into_inner());
        if s.len() > 4096 {
            s.clear();
        }
        s.insert(flow.to_string(), rack);
    }
    serde_json::json!({"born": born})
}

/// Runs the pulse each 1 s: each running rack gets `want` (a page wanted the Tap in the last 1.5 s, or a rack holds
/// it awake) and `checkin` (a page checked in), and answers what holds it awake.
///
/// Why: in one process one demand gate served all plugins (wbs_common::demand, XTM #36). Now each rack has its own:
/// the pulse keeps them as one, so a transmitter in the engine rack keeps the player of the carts rack awake.
pub fn pulse() {
    let mut held: Option<String> = None;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if wbs_common::is_shutting_down() {
            return;
        }
        let paged = now_ms().saturating_sub(LAST_WANT.load(Ordering::Acquire)) < 1500 && LAST_WANT.load(Ordering::Acquire) != 0;
        let want = paged || held.is_some();
        let checkin = CHECKIN.swap(false, Ordering::AcqRel);
        let target = format!("/__rack/pulse?want={}&checkin={}", want as u8, checkin as u8);
        let mut now_held = None;
        for rack in plan::racks() {
            if let Ok(r) = send_to(rack, "GET", &target, &[], b"") {
                if let Some(h) = r.json()["held"].as_str() {
                    now_held.get_or_insert_with(|| format!("{rack}: {h}"));
                }
            }
        }
        if now_held != held {
            match &now_held {
                Some(h) => wbs_log::info("processes", &format!("all buckets awake: held by {h}")),
                None => wbs_log::info("processes", "no bucket holds the Tap awake"),
            }
        }
        held = now_held;
    }
}

/// Gives GET /api/processes: the mode, the supervisor and each process with its name (`ward-beck-<name>`), comm,
/// PID (and the 444nnn PID it aims for), port, uptime, restarts, last exit, plugins or worker, version, binary (inode,
/// bytes, mtime), CPU %, memory and
/// threads. In one process: the one process.
///
/// Why: CM444 COMPUTER and a person see which process is busy, which one grew and which one restarted.
pub fn processes() -> serde_json::Value {
    let me = std::process::id();
    let mut sup = super::procstat::of(me);
    sup["pid"] = serde_json::json!(me);
    if !super::is_supervisor() {
        let names: Vec<&str> = wbs_plugin::plugins().iter().map(|p| p.name()).collect();
        return serde_json::json!({"mode": "one", "supervisor": null, "racks": [{"name": "one", "exe": "ward-beck-audio-tap", "pid": me, "plugins": names, "up": true, "stats": sup}]});
    }
    sup["name"] = serde_json::json!("supervisor");
    sup["exe"] = serde_json::json!(plan::exe_name("supervisor"));
    sup["comm"] = serde_json::json!(plan::comm_name("supervisor"));
    sup["pid_slot"] = serde_json::json!(plan::aims_pids().then_some(plan::PID_BASE));
    sup["version"] = serde_json::json!(env!("CARGO_PKG_VERSION"));
    sup["binary"] = serde_json::json!(super::binary_id());
    let file = super::binary_file(super::binary_id());
    sup["binary_bytes"] = serde_json::json!(file.map(|f| f.0));
    sup["binary_mtime"] = serde_json::json!(file.map(|f| f.1));
    let racks: Vec<serde_json::Value> = table::all()
        .iter()
        .map(|r| {
            let slot = plan::slot(r.name);
            let file = super::binary_file(r.binary);
            serde_json::json!({
                "name": r.name, "exe": plan::exe_name(r.name), "comm": plan::comm_name(r.name),
                "pid": r.pid, "pid_slot": slot.filter(|_| plan::aims_pids()).map(|s| plan::pid_for(s, super::roll::gen())), "port": r.port, "up": r.port.is_some(),
                "version": r.version, "binary": r.binary, "binary_bytes": file.map(|f| f.0), "binary_mtime": file.map(|f| f.1), "rolling": r.rolling,
                "up_s": r.started.map(|t| t.elapsed().as_secs()), "restarts": r.restarts,
                "last_exit": r.last_exit.as_ref().map(|e| &e.0), "last_exit_at": r.last_exit.as_ref().map(|e| e.1),
                "crates": plan::crates_of(r.name), "plugins": r.plugins.iter().map(|p| &p.0).collect::<Vec<_>>(),
                "worker": plan::worker_of(r.name).map(|(k, n)| serde_json::json!({"kind": k, "n": n})),
                "master": plan::is_master(r.name),
                // A lazy worker that nobody wants: no process, by design (racks.toml `lazy`, #38).
                "asleep": plan::is_lazy(r.name) && r.pid.is_none() && !super::supervisor::woken(r.name),
                "stats": r.pid.map(super::procstat::of),
            })
        })
        .collect();
    serde_json::json!({"mode": "racks", "supervisor": sup, "racks": racks, "roll": super::roll::json(), "births": births_json()})
}
