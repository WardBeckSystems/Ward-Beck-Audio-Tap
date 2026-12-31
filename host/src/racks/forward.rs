// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The supervisor's routes: each request of a page goes to the rack that owns it, the streams go through as a tunnel,
//! and the racks reach each other through /__rack/.
//!
//! Why a separate file: the forwarding is the one job of the supervisor's port. http.rs keeps the guard, the site
//! files and the flow stream, and calls this file for the rest.
//!
//! - A page request → the owner (table.rs) → if it answers UNROUTED, the next rack, as the registry asks the next
//!   plugin in one process. The answer goes back with the supervisor's CORS (Cross-Origin Resource Sharing) headers.
//! - The meter stream, the ingest and the egress WebSockets → a byte tunnel to the owner (client::tunnel).
//! - /__rack/… (only with the shared secret): a rack asks for a route, a hop, a service or another rack.
//! - The pulse (each 1 second): a page that wants the Tap, or a hold in any rack, wakes all racks (wbs_common::demand).
//! - A POST that changed a module in another rack tells the master rack, so the change log names its client.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::client::{self, Response};
use super::{plan, table, REMOTE, TOKEN, UNROUTED};
use crate::server::{self, Connection, Next, Request, StreamSlot};
use wbs_plugin::Reply;

/// The longest wait for a rack's answer (a STATEBASE long poll holds 30 seconds). Why: a slow route must still answer.
const ANSWER: Duration = Duration::from_secs(65);

/// The time of the last API (Application Programming Interface) request of a page (milliseconds since the start, 0 =
/// none). Why: the pulse wakes the racks.
static LAST_WANT: AtomicU64 = AtomicU64::new(0);
/// True when a page checked in since the last pulse (the patchbay's idle watchdog). Why: the pulse passes it on.
static CHECKIN: AtomicBool = AtomicBool::new(false);

/// Gives the milliseconds since the start of the supervisor. Why: LAST_WANT counts in it.
fn now_milliseconds() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// Notes an API request of a page (and its check-in). Why: http.rs calls it; the pulse reads it.
pub fn mark_want(checkin: bool) {
    LAST_WANT.store(now_milliseconds(), Ordering::Release);
    if checkin {
        CHECKIN.store(true, Ordering::Release);
    }
}

/// Gives the headers of a page request to pass to a rack: all but the transport and the internal ones, plus the
/// page's address. Why: the rack logs and checks the page (Origin, X-WBS-Client, Sec-Fetch-Mode) as in one process.
fn pass_headers(request: &Request) -> Vec<(String, String)> {
    let skip = ["host", "connection", "content-length", "transfer-encoding", "keep-alive", TOKEN, REMOTE];
    let mut headers: Vec<(String, String)> = request.headers.iter().filter(|(key, _)| !skip.iter().any(|skipped| key.eq_ignore_ascii_case(skipped))).cloned().collect();
    if let Some(address) = request.remote {
        headers.push((REMOTE.into(), address.to_string()));
    }
    headers
}

/// Sends one request to the rack `rack`. Err when the rack does not run or does not answer. Why: all forwards.
pub fn send_to(rack: &str, method: &str, target: &str, headers: &[(String, String)], body: &[u8]) -> Result<Response, String> {
    let address = table::address(rack).ok_or_else(|| format!("rack {rack} is not running"))?;
    client::request(address, method, target, headers, body, ANSWER)
}

/// The longest connect for a call that may fail fast (a service call, a birth). Why (#39): see `send_to_quick`.
const QUICK_CONNECT: Duration = Duration::from_millis(250);

/// Sends like `send_to`, but gives up the connect after 250 milliseconds and the answer after `answer`.
///
/// Why (#39): at start-up a rack whose accept queue is full held a supervisor worker for the 2 second connect timeout
/// of each /__rack/svc call (logged as 2006 milliseconds); the callers of a service take a null and ask again.
pub fn send_to_quick(rack: &str, method: &str, target: &str, headers: &[(String, String)], body: &[u8], answer: Duration) -> Result<Response, String> {
    let address = table::address(rack).ok_or_else(|| format!("rack {rack} is not running"))?;
    client::request_with(address, method, target, headers, body, QUICK_CONNECT, answer)
}

/// Sends like `send_to`, but waits for a process that starts for the first time (`starting`). Why: `resolve` (a page's
/// request, a route of another process) uses it; the broadcasts (pulse, hop, birth) do not wait.
fn send_waiting(rack: &str, method: &str, target: &str, headers: &[(String, String)], body: &[u8]) -> Result<Response, String> {
    let address = table::address(rack).or_else(|| starting(rack)).ok_or_else(|| format!("rack {rack} is not running"))?;
    client::request(address, method, target, headers, body, ANSWER)
}

/// Waits up to 20 seconds for the address of `rack` when it starts for the first time (a process id, no port yet, no
/// restart), or
/// while a rolling upgrade stops it and starts its new process (roll.rs).
/// None when it does not come, or when the process is not starting.
///
/// Why: a split Tap starts 75 processes at once; on a busy machine the last is ready many seconds after the port
/// answers. A request in that time waits for its process, as it waited on the state lock in one process, and does
/// not get 503. A process that restarts after a stop still answers 503 at once (the page tries again).
fn starting(rack: &str) -> Option<std::net::SocketAddr> {
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < end {
        let entry = table::all().into_iter().find(|entry| entry.name == rack)?;
        // A first start (or a rack the staggered boot has not started yet, #39), or a rolling upgrade that replaces
        // this process (roll.rs): wait.
        if !entry.rolling && ((entry.process_id.is_none() && !super::supervisor::booting()) || entry.restarts > 0) {
            return None;
        }
        if let Some(address) = table::address(rack) {
            return Some(address);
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
pub fn resolve(method: &str, target: &str, path: &str, headers: &[(String, String)], body: &[u8], exclude: Option<&str>, probe: bool) -> Option<Response> {
    // Only the processes with plugins serve routes (a worker process has none).
    let all = plan::serving();
    let ranked = table::ranked(path);
    let mut order: Vec<&'static str> = match table::learned_owner(path) {
        Some(Some(owner)) => vec![owner],
        Some(None) => Vec::new(),
        None => Vec::new(),
    };
    let known_none = matches!(table::learned_owner(path), Some(None));
    if !known_none {
        let rest: &[&'static str] = if probe { &all } else { &[] };
        for rack in ranked.iter().chain(rest.iter()) {
            if !order.contains(rack) {
                order.push(rack);
            }
        }
    }
    order.retain(|rack| Some(*rack) != exclude);
    let mut silent = false;
    for (position, rack) in order.iter().enumerate() {
        // The first owner may still start; the others are asked only when they run.
        let sent = if position == 0 { send_waiting(rack, method, target, headers, body) } else { send_to(rack, method, target, headers, body) };
        match sent {
            Ok(response) if response.header(UNROUTED).is_some() => continue,
            Ok(response) => {
                table::learn(path, Some(rack));
                return Some(response);
            }
            // The first owner is down: the page tries again soon (the rack restarts).
            Err(send_error) if position == 0 && ranked.first() == Some(rack) => {
                wbs_log::log_limited(wbs_log::Level::Warn, "processes", &format!("down:{rack}"), Duration::from_secs(10), &format!("{method} {path}: {send_error}"));
                return Some(Response { status: 503, headers: vec![("Retry-After".into(), "2".into())], body: Vec::new() });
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
pub fn to_reply(response: Response) -> Reply {
    let drop = ["content-length", "connection", "keep-alive", "vary", UNROUTED, "x-wbs-error"];
    let cors = |key: &str| {
        let key = key.to_ascii_lowercase();
        key.starts_with("access-control-") && key != "access-control-expose-headers"
    };
    let headers = response.headers.into_iter().filter(|(key, _)| !drop.iter().any(|dropped| key.eq_ignore_ascii_case(dropped)) && !cors(key)).collect();
    Reply::Raw(response.status, headers, response.body)
}

/// Answers a page's GET or POST through the rack that owns it. None: no rack owns the path. Why: http.rs calls it
/// for each route that is not the supervisor's own. A POST that changed a module in another rack tells the master.
pub fn page(request: &Request, path: &str, query: &str, body: &[u8]) -> Option<Reply> {
    let target = if query.is_empty() { path.to_string() } else { format!("{path}?{query}") };
    let headers = pass_headers(request);
    let response = resolve(&request.method, &target, path, &headers, body, None, true)?;
    if request.method == "POST" && response.status < 400 {
        after_post(path, &client_of(request), body);
    }
    Some(to_reply(response))
}

/// Answers a GET through the rack that owns it, as a page GET without headers (`probe`: ask every rack when no
/// catalogue names the path). Why: http.rs asks it for each GET that is not the supervisor's own, and the flow
/// stream (stream.rs) for each wanted target: the flow joins the answers of all racks into one stream.
pub fn get(path: &str, query: &str, probe: bool) -> Option<Reply> {
    let target = if query.is_empty() { path.to_string() } else { format!("{path}?{query}") };
    resolve("GET", &target, path, &[], b"", None, probe).map(to_reply)
}

/// Gives the client of a page request: its X-WBS-Client (at most 64 characters), else its address (as http.rs does).
/// Why: the master's change log names the client of each change.
fn client_of(request: &Request) -> String {
    request.header("X-WBS-Client").map(str::trim).filter(|client| !client.is_empty()).map(|client| client.chars().filter(|character| !character.is_control()).take(64).collect()).unwrap_or_else(|| request.remote.map(|address| address.ip().to_string()).unwrap_or_else(|| "tap".into()))
}

/// The work after a page POST that a rack took: the master rack hears of the change (the change log), and a new
/// profile or TEST MODE goes to every rack. Done on one thread, so the page does not wait.
/// Why: in one process the registry heard each POST; the profile was one state for all plugins.
fn after_post(path: &str, client: &str, body: &[u8]) {
    static SENDER: OnceLock<SyncSender<(String, String, Vec<u8>)>> = OnceLock::new();
    let sender = SENDER.get_or_init(|| {
        let (sender, receiver) = sync_channel::<(String, String, Vec<u8>)>(256);
        wbs_common::spawn_named("racks-after-post", move || {
            for (path, client, body) in receiver {
                if path == "/api/profile" {
                    for rack in plan::racks() {
                        let _ = send_to(rack, "POST", "/__rack/profile", &[], &body);
                    }
                    super::child::apply_profile(&body);
                }
                let touched = serde_json::json!({"path": path, "client": client}).to_string();
                let _ = send_to(plan::MASTER, "POST", "/__rack/touched", &[], touched.as_bytes());
            }
        });
        sender
    });
    // only the profile needs its body: the others would wait in memory for nothing
    let body = if path == "/api/profile" { body.to_vec() } else { Vec::new() };
    let _ = sender.try_send((path.to_string(), client.to_string(), body));
}

/// Moves a page's stream (SSE (Server-Sent Events), WebSocket) to its own thread and joins it to the rack `rack`.
/// Why: the streams go byte for byte; the rack answers the head (its own CORS, from the page's Origin, the same guard
/// rules).
pub fn tunnel(connection: &mut Connection, request: Request, rack: &str) -> Next {
    let Some(address) = table::address(rack) else {
        let ok = server::respond(connection, request.http11, false, 503, &[("Retry-After".into(), "2".into())], b"");
        return if ok { Next::Keep } else { Next::Close };
    };
    let Some(slot) = StreamSlot::take() else {
        let _ = server::respond(connection, request.http11, false, 503, &[("Retry-After".into(), "2".into())], b"");
        return Next::Close;
    };
    let mut head = format!("{} {} HTTP/1.1\r\n{TOKEN}: {}\r\n", request.method, request.url, super::token());
    for (key, value) in pass_headers(&request) {
        head.push_str(&format!("{key}: {value}\r\n"));
    }
    head.push_str("Host: 127.0.0.1\r\n");
    if let Some(upgrade) = request.header("Connection") {
        head.push_str(&format!("Connection: {upgrade}\r\n"));
    }
    head.push_str("\r\n");
    let Ok(stream) = connection.stream.try_clone() else { return Next::Close };
    let rest = std::mem::take(&mut connection.buffer);
    // The page that holds the stream, for the CM444 list (crate::pages, XTM.WBSps.ca#102).
    let page = crate::pages::open(&request);
    let spawned = std::thread::Builder::new().name("http-stream".into()).spawn(move || {
        let _slot = slot;
        let _page = page;
        client::tunnel(address, &head, &rest, stream);
    });
    if spawned.is_err() {
        return Next::Close;
    }
    Next::Gone
}

/// Writes a rack's answer, as it is, to a rack that asked through /__rack/. Why: the internal routes relay answers.
fn relay(connection: &mut Connection, request: &Request, response: Response) -> Next {
    let headers: Vec<(String, String)> = response.headers.into_iter().filter(|(key, _)| !["content-length", "connection"].iter().any(|dropped| key.eq_ignore_ascii_case(dropped))).collect();
    if server::respond(connection, request.http11, request.keep_alive(), response.status, &headers, &response.body) {
        Next::Keep
    } else {
        Next::Close
    }
}

/// Writes a JSON (JavaScript Object Notation) answer to a rack. Why: the internal routes of the supervisor answer JSON.
fn json(connection: &mut Connection, request: &Request, status: u16, value: &serde_json::Value) -> Next {
    let headers = [("Content-Type".to_string(), "application/json".to_string())];
    if server::respond(connection, request.http11, request.keep_alive(), status, &headers, value.to_string().as_bytes()) {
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
/// - ANY  /__rack/to/<rack>/<what>         to /__rack/<what> of that rack (a stand-in plugin's call, devices,
///   parameters)
/// - POST /__rack/commands                 the commands that the plugins of a rack made, for the journal (crate::journal)
/// - GET  /__rack/hop?flow=                the hop of a flow that another rack makes
/// - POST /__rack/svc                      a call of a service that another rack provides (`{svc, m, a}`)
/// - GET  /__rack/wake?rack=               a plugin wants its lazy worker process (racks.toml `lazy`) to run: it
///   starts now if it does not run; answers {rack, running, started}
/// - GET  /__rack/sleep?rack=              a plugin no longer wants its lazy worker process: it stops until the next
///   want; answers {rack, stopped}
/// - GET  /__rack/birth?flow=              a reader wants the ring of a flow that another process writes: its writer
///   makes the ring soon (rings on want across the processes); answers {queued} at once, the search runs on the
///   birth lane
pub fn internal(connection: &mut Connection, request: Request, path: &str, query: &str) -> Next {
    if !super::trusted(&request) {
        return if server::respond(connection, request.http11, request.keep_alive(), 404, &[], b"") { Next::Keep } else { Next::Close };
    }
    let from = request.header("X-WBS-Rack-From").map(str::to_string);
    let header = |name: &str| request.header(name).map(str::to_string).unwrap_or_default();
    match path {
        "/__rack/table" => json(connection, &request, 200, &table::json()),
        "/__rack/route" => {
            let (method, target) = (header("X-WBS-Method"), header("X-WBS-Target"));
            let target_path = target.split('?').next().unwrap_or("").to_string();
            let post = method != "GET";
            let headers = vec![("X-WBS-Method".to_string(), method), ("X-WBS-Target".to_string(), target), ("X-WBS-Client".to_string(), header("X-WBS-Client")), (super::remote::WITHIN.to_string(), header(super::remote::WITHIN))];
            match resolve("POST", "/__rack/call", &target_path, &headers, &request.body, from.as_deref(), true) {
                Some(response) => {
                    // A plugin of one rack changed a module of another (LOGIC sets a fader): the master's log hears it.
                    if post && response.status < 400 && response.header("X-WBS-Error").is_none() && from.as_deref() != Some(plan::MASTER) {
                        after_post(&target_path, &header("X-WBS-Client"), &request.body);
                    }
                    relay(connection, &request, response)
                }
                None => relay(connection, &request, Response { status: 404, headers: vec![(UNROUTED.into(), "1".into())], body: Vec::new() }),
            }
        }
        "/__rack/commands" => {
            crate::journal::reported(&request.body);
            json(connection, &request, 200, &serde_json::json!({"ok": true}))
        }
        "/__rack/hop" => {
            let flow = wbs_plugin::reply::query_value(query, "flow").unwrap_or_default();
            json(connection, &request, 200, &hop(&flow, from.as_deref()))
        }
        "/__rack/wake" => {
            let rack = wbs_plugin::reply::query_value(query, "rack").unwrap_or_default();
            match super::supervisor::wake(&rack) {
                Ok(started) => json(connection, &request, 200, &serde_json::json!({"rack": rack, "running": true, "started": started})),
                Err(wake_error) => json(connection, &request, 409, &serde_json::json!({"rack": rack, "running": false, "error": wake_error})),
            }
        }
        "/__rack/sleep" => {
            let rack = wbs_plugin::reply::query_value(query, "rack").unwrap_or_default();
            match super::supervisor::sleep(&rack) {
                Ok(stopped) => json(connection, &request, 200, &serde_json::json!({"rack": rack, "stopped": stopped})),
                Err(sleep_error) => json(connection, &request, 409, &serde_json::json!({"rack": rack, "error": sleep_error})),
            }
        }
        "/__rack/birth" => {
            let flow = wbs_plugin::reply::query_value(query, "flow").unwrap_or_default();
            json(connection, &request, 200, &queue_birth(flow, from))
        }
        "/__rack/svc" => {
            let service_call: serde_json::Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let owner = table::service_owner(service_call["svc"].as_str().unwrap_or(""));
            if Some(owner) == from.as_deref() {
                return json(connection, &request, 200, &serde_json::Value::Null);
            }
            match send_to_quick(owner, "POST", "/__rack/svc", &[], &request.body, ANSWER) {
                Ok(response) => relay(connection, &request, response),
                Err(_) => json(connection, &request, 503, &serde_json::Value::Null),
            }
        }
        _ => match path.strip_prefix("/__rack/to/").and_then(|rest| rest.split_once('/')) {
            Some((rack, what)) => {
                let target = if query.is_empty() { format!("/__rack/{what}") } else { format!("/__rack/{what}?{query}") };
                let headers: Vec<(String, String)> = request.headers.iter().filter(|(key, _)| key.to_ascii_lowercase().starts_with("x-wbs-") && !key.eq_ignore_ascii_case(TOKEN)).cloned().collect();
                match send_to(rack, &request.method, &target, &headers, &request.body) {
                    Ok(response) => relay(connection, &request, response),
                    Err(_) => relay(connection, &request, Response { status: 503, headers: vec![("Retry-After".into(), "2".into())], body: Vec::new() }),
                }
            }
            None => json(connection, &request, 404, &serde_json::Value::Null),
        },
    }
}

/// Gives the hop of `flow` from the first other rack that makes it (the rack that answered last time first).
/// Why: the signal path (wbs_plugin::path) walks through the racks of other processes.
fn hop(flow: &str, from: Option<&str>) -> serde_json::Value {
    static SEEN: OnceLock<std::sync::Mutex<std::collections::HashMap<String, &'static str>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    let first = seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(flow).copied();
    let mut order: Vec<&'static str> = first.into_iter().collect();
    order.extend(plan::serving().into_iter().filter(|rack| Some(*rack) != first));
    let target = format!("/__rack/hop?flow={}", super::percent_encode(flow));
    for rack in order.into_iter().filter(|rack| Some(*rack) != from) {
        if let Ok(response) = send_to(rack, "GET", &target, &[], b"") {
            let hop = response.json();
            if !hop.is_null() {
                let mut seen_racks = seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if seen_racks.len() > 4096 {
                    seen_racks.clear();
                }
                seen_racks.insert(flow.to_string(), rack);
                return hop;
            }
        }
    }
    serde_json::Value::Null
}

/// The threads of the birth lane. Why: a few searches at a time; each one asks many processes at once.
const BIRTH_LANES: usize = 3;
/// The most births waiting in the lane. Why: a full lane drops the want; the reader asks again 2 seconds later
/// (wbs_mxl).
const BIRTH_QUEUE: usize = 256;
/// The longest wait for one process's birth answer. Why: `birth_local` only maps a ring; a slower process is busy.
const BIRTH_ANSWER: Duration = Duration::from_secs(5);

/// The flows whose search is queued or running. Why: a second want of the same flow shares the first search.
fn births_in_flight() -> &'static Mutex<std::collections::HashSet<String>> {
    static SEARCHING: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    SEARCHING.get_or_init(Default::default)
}

/// Gives the birth lane: `BIRTH_LANES` named threads that run `birth` for each queued flow.
fn birth_lane() -> &'static SyncSender<(String, Option<String>)> {
    static LANE: OnceLock<SyncSender<(String, Option<String>)>> = OnceLock::new();
    LANE.get_or_init(|| {
        let (sender, receiver) = sync_channel::<(String, Option<String>)>(BIRTH_QUEUE);
        let receiver = std::sync::Arc::new(std::sync::Mutex::new(receiver));
        for lane_number in 0..BIRTH_LANES {
            let receiver = receiver.clone();
            let _ = std::thread::Builder::new().name(format!("rack-birth-{lane_number}")).spawn(move || loop {
                let job = receiver.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).recv();
                let Ok((flow, from)) = job else { return };
                let search_start = std::time::Instant::now();
                let born = birth(&flow, from.as_deref());
                births_in_flight().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&flow);
                if search_start.elapsed() > Duration::from_secs(1) {
                    wbs_log::information("processes", &format!("birth of {flow}: {} after {} ms", born["born"].as_str().unwrap_or("no writer"), search_start.elapsed().as_millis()));
                }
            });
        }
        sender
    })
}

/// The birth asks since the start: the asks, and for each flow its count, its asks in the current 2 second window
/// (with the window's start), and the processes that asked; the most asks of one flow in one 2 second window, and that
/// flow.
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

/// The window of the ask rate. Why: each reader asks at most once each 2 seconds (wbs_mxl `want_remote`); the goal of #82 is
/// one ask for each flow in it, across every process.
const BIRTH_WINDOW: Duration = Duration::from_secs(2);
/// The time between two tally lines. Why: one line a minute at the most, and only while asks come.
const BIRTH_TALLY: Duration = Duration::from_secs(60);

/// The birth tally of this supervisor. Why: see `BirthTally`.
fn birth_tally() -> std::sync::MutexGuard<'static, BirthTally> {
    static TALLY: OnceLock<std::sync::Mutex<BirthTally>> = OnceLock::new();
    TALLY.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Counts one ask for `flow` from the process `from`; logs the tally at most once a minute while asks come.
///
/// Why: Tap #82: the line (and GET /api/processes `births`) names a flow asked more than once in 2 seconds, by many
/// processes at once or because it never gets its ring.
fn tally_birth_ask(flow: &str, from: Option<&str>) {
    let now = std::time::Instant::now();
    let mut tally = birth_tally();
    tally.asks += 1;
    if tally.flows.len() < 4096 || tally.flows.contains_key(flow) {
        let flow_asks = tally.flows.entry(flow.to_string()).or_default();
        flow_asks.count += 1;
        flow_asks.from.insert(from.unwrap_or("?").to_string());
        let window_asks = match flow_asks.window {
            Some((at, asks)) if now.duration_since(at) < BIRTH_WINDOW => asks + 1,
            _ => 1,
        };
        flow_asks.window = Some((if window_asks == 1 { now } else { flow_asks.window.map_or(now, |window| window.0) }, window_asks));
        if window_asks > tally.worst.0 {
            tally.worst = (window_asks, flow.to_string());
        }
    }
    if tally.logged.is_some_and(|at| now.duration_since(at) < BIRTH_TALLY) {
        return;
    }
    tally.logged = Some(now);
    let line = birth_line(&tally);
    drop(tally);
    wbs_log::information("processes", &line);
}

/// Gives the tally line: the asks, the flows, the most asked flow with its askers, and the worst 2 second window.
fn birth_line(tally: &BirthTally) -> String {
    let top = tally.flows.iter().max_by_key(|(_, flow_asks)| flow_asks.count);
    let top = top.map_or(String::new(), |(id, flow_asks)| {
        format!("; most: {id} ×{} (from {})", flow_asks.count, flow_asks.from.iter().map(String::as_str).collect::<Vec<_>>().join(", "))
    });
    format!("birth asks since start: {} for {} flows{top}; most in 2 s: {} ×{}", tally.asks, tally.flows.len(), tally.worst.1, tally.worst.0)
}

/// Gives the birth tally for GET /api/processes: `{asks, flows, most_in_2s, most_in_2s_flow, top: [[flow, asks] …10]}`.
fn births_json() -> serde_json::Value {
    let tally = birth_tally();
    let mut top: Vec<(&String, u64)> = tally.flows.iter().map(|(flow, flow_asks)| (flow, flow_asks.count)).collect();
    top.sort_by(|first, second| second.1.cmp(&first.1).then(first.0.cmp(second.0)));
    top.truncate(10);
    serde_json::json!({"asks": tally.asks, "flows": tally.flows.len(), "most_in_2s": tally.worst.0, "most_in_2s_flow": tally.worst.1, "top": top})
}

/// Queues the search for the writer of `flow` on the birth lane and answers at once: `{queued: true}`, or `{queued:
/// false}` when the lane is full (the reader asks again in 2 seconds).
///
/// Why (#39): each search held a supervisor worker while it asked ~80 processes, and at start-up the births filled
/// the workers: pages got 503 after 10 seconds in the queue. The reader (remote.rs `birth`) never reads the answer: it finds
/// the ring at its next look.
fn queue_birth(flow: String, from: Option<String>) -> serde_json::Value {
    if flow.is_empty() {
        return serde_json::json!({"queued": false});
    }
    tally_birth_ask(&flow, from.as_deref());
    // One search for each flow each 2 seconds, whatever the number of processes that read it (#82): each reader asks
    // at most once each 2 seconds, and a search asks every process.
    {
        static LAST: OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> = OnceLock::new();
        let mut last = LAST.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if last.get(&flow).is_some_and(|searched_at| searched_at.elapsed() < BIRTH_WINDOW) {
            return serde_json::json!({"queued": true});
        }
        if last.len() > 4096 {
            last.clear();
        }
        last.insert(flow.clone(), std::time::Instant::now());
    }
    {
        let mut in_flight = births_in_flight().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !in_flight.insert(flow.clone()) {
            return serde_json::json!({"queued": true});
        }
    }
    match birth_lane().try_send((flow, from)) {
        Ok(()) => serde_json::json!({"queued": true}),
        Err(std::sync::mpsc::TrySendError::Full((flow, _)) | std::sync::mpsc::TrySendError::Disconnected((flow, _))) => {
            births_in_flight().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&flow);
            serde_json::json!({"queued": false})
        }
    }
}

/// Asks the processes (the one that answered last time first) to give the flow `flow` its ring now; stops at the
/// first that has the flow. Gives `{born: process}` or `{born: null}`.
///
/// Why: a flow is born at its first want (wbs_mxl birth.rs). In a split Tap the want is in the reader's process and the
/// flow in its writer's: the reader sees the flow_def.json of the unborn flow, and asks here (shared_memory.rs, wbs_mxl
/// `provide_remote_birth`). Then the reader finds the ring at its next look.
fn birth(flow: &str, from: Option<&str>) -> serde_json::Value {
    static SEEN: OnceLock<std::sync::Mutex<std::collections::HashMap<String, &'static str>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    let first = seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(flow).copied();
    let mut order: Vec<&'static str> = first.into_iter().collect();
    order.extend(plan::racks().into_iter().filter(|rack| Some(*rack) != first));
    let target = format!("/__rack/birth?flow={}", super::percent_encode(flow));
    let ask = |rack: &str| send_to_quick(rack, "GET", &target, &[], b"", BIRTH_ANSWER).is_ok_and(|response| response.json()["born"] == true);
    // The writer that answered last time first; else all processes at once (one of 75 writes the flow: asked one by
    // one, a busy machine took seconds, and a reader saw silence that long).
    let born = match first.filter(|rack| Some(*rack) != from && ask(rack)) {
        Some(rack) => Some(rack),
        None => std::thread::scope(|scope| {
            let asks: Vec<_> = order
                .into_iter()
                // A process with no port yet (starting) cannot answer: skip it, the reader asks again.
                .filter(|rack| Some(*rack) != from && Some(*rack) != first && table::address(rack).is_some())
                .map(|rack| (rack, scope.spawn(|| ask(rack))))
                .collect();
            asks.into_iter().filter_map(|(rack, asker)| asker.join().unwrap_or(false).then_some(rack)).next()
        }),
    };
    if let Some(rack) = born {
        let mut seen_racks = seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if seen_racks.len() > 4096 {
            seen_racks.clear();
        }
        seen_racks.insert(flow.to_string(), rack);
    }
    serde_json::json!({"born": born})
}

/// Runs the pulse each 1 second: each running rack gets `want` (a page wanted the Tap in the last 1.5 seconds, or a
/// rack holds
/// it awake) and `checkin` (a page checked in), and answers what holds it awake.
///
/// Why: in one process one demand gate served all plugins (wbs_common::demand, XTM (Ward-Beck XTM console) #36). Now each rack has its own:
/// the pulse keeps them as one, so a transmitter in the engine rack keeps the player of the carts rack awake.
pub fn pulse() {
    let mut held: Option<String> = None;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if wbs_common::is_shutting_down() {
            return;
        }
        let paged = now_milliseconds().saturating_sub(LAST_WANT.load(Ordering::Acquire)) < 1500 && LAST_WANT.load(Ordering::Acquire) != 0;
        let want = paged || held.is_some();
        let checkin = CHECKIN.swap(false, Ordering::AcqRel);
        let target = format!("/__rack/pulse?want={}&checkin={}", want as u8, checkin as u8);
        let mut now_held = None;
        for rack in plan::racks() {
            if let Ok(response) = send_to(rack, "GET", &target, &[], b"") {
                if let Some(holder) = response.json()["held"].as_str() {
                    now_held.get_or_insert_with(|| format!("{rack}: {holder}"));
                }
            }
        }
        if now_held != held {
            match &now_held {
                Some(holder) => wbs_log::information("processes", &format!("all buckets awake: held by {holder}")),
                None => wbs_log::information("processes", "no bucket holds the Tap awake"),
            }
        }
        held = now_held;
    }
}

/// Gives GET /api/processes: the mode, the supervisor and each process with its name (`ward-beck-<name>`), command
/// name, process id (and the 444nnn process id it aims for), port, uptime, restarts, last exit, plugins or worker,
/// version, binary (inode, bytes, modified time), CPU (Central Processing Unit) percent, memory and threads. In one
/// process: the one process.
///
/// Why: CM444 COMPUTER and a person see which process is busy, which one grew and which one restarted.
pub fn processes() -> serde_json::Value {
    let me = std::process::id();
    let mut supervisor = super::procstat::of(me);
    supervisor["pid"] = serde_json::json!(me);
    if !super::is_supervisor() {
        let names: Vec<&str> = wbs_plugin::plugins().iter().map(|plugin| plugin.name()).collect();
        return serde_json::json!({"mode": "one", "supervisor": null, "racks": [{"name": "one", "exe": "ward-beck-audio-tap", "pid": me, "plugins": names, "up": true, "stats": supervisor}]});
    }
    supervisor["name"] = serde_json::json!("supervisor");
    supervisor["exe"] = serde_json::json!(plan::executable_name("supervisor"));
    supervisor["comm"] = serde_json::json!(plan::command_name("supervisor"));
    supervisor["pid_slot"] = serde_json::json!(plan::aims_process_ids().then_some(plan::PROCESS_ID_BASE));
    supervisor["version"] = serde_json::json!(env!("CARGO_PKG_VERSION"));
    supervisor["binary"] = serde_json::json!(super::binary_id());
    let file = super::binary_file(super::binary_id());
    supervisor["binary_bytes"] = serde_json::json!(file.map(|(bytes, _)| bytes));
    supervisor["binary_mtime"] = serde_json::json!(file.map(|(_, modified)| modified));
    let racks: Vec<serde_json::Value> = table::all()
        .iter()
        .map(|entry| {
            let slot = plan::slot(entry.name);
            let file = super::binary_file(entry.binary);
            serde_json::json!({
                "name": entry.name, "exe": plan::executable_name(entry.name), "comm": plan::command_name(entry.name),
                "pid": entry.process_id, "pid_slot": slot.filter(|_| plan::aims_process_ids()).map(|slot| plan::process_id_for(slot, super::roll::generation())), "port": entry.port, "up": entry.port.is_some(),
                "version": entry.version, "binary": entry.binary, "binary_bytes": file.map(|(bytes, _)| bytes), "binary_mtime": file.map(|(_, modified)| modified), "rolling": entry.rolling,
                "up_s": entry.started.map(|started| started.elapsed().as_secs()), "restarts": entry.restarts,
                "last_exit": entry.last_exit.as_ref().map(|exit| &exit.0), "last_exit_at": entry.last_exit.as_ref().map(|exit| exit.1),
                "crates": plan::crates_of(entry.name), "plugins": entry.plugins.iter().map(|plugin| &plugin.0).collect::<Vec<_>>(),
                "worker": plan::worker_of(entry.name).map(|(kind, number)| serde_json::json!({"kind": kind, "n": number})),
                "master": plan::is_master(entry.name),
                // A lazy worker that nobody wants: no process, by design (racks.toml `lazy`, #38).
                "asleep": plan::is_lazy(entry.name) && entry.process_id.is_none() && !super::supervisor::woken(entry.name),
                "stats": entry.process_id.map(super::procstat::of),
            })
        })
        .collect();
    serde_json::json!({"mode": "racks", "supervisor": supervisor, "racks": racks, "roll": super::roll::json(), "births": births_json()})
}
