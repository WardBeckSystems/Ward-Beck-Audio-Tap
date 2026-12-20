// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Server-Sent Events streams (SSE (Server-Sent Events)): the meter stream and the flow (one connection between a page and the TAP).
//!
//! Why a separate file: the streams and the wants of the flows are one job, apart from the routes (http.rs). http.rs
//! moves GET /api/stream/meters and /api/stream/flow here, and gives POST /api/stream/want to `want`.

use serde_json::{json, Map, Value};
use std::io::Write;
use std::net::TcpStream;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::http::{cors_for, do_get, split_target};
use crate::server::Request;
use crate::stream_share::{answer, Answer, Shared};
use wbs_common::demand;
use wbs_common::is_shutting_down;
use wbs_plugin::services;
use wbs_plugin::{Reply, RouteResult};
use wbs_pyshim as python;

/// Gives the head of a Server-Sent Events stream (HTTP (HyperText Transfer Protocol) version 1.0: the stream ends when the connection ends).
/// Why: the meter stream and the flow start with it.
pub(crate) fn sse_head(request: &Request) -> String {
    let mut head = String::from("HTTP/1.0 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n");
    for (name, value) in cors_for(request) {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    head
}

/// The age at which the shared meter line is made again (15 milliseconds, just under one frame of 16 milliseconds).
/// Why: all meter subscribers send the same line; only one of them makes it in each frame.
const METER_LINE_AGE: Duration = Duration::from_millis(15);

/// Sends the live meters as Server-Sent Events at approximately 60 FPS (frames per second). Why: the Tap page and the
/// XTM (Ward-Beck XTM console) meters read this stream.
///
/// All subscribers share one frame for each frame (`meter_frame`), so N pages take the state lock one time for each
/// frame, not N times (Ward-Beck-Audio-Tap#20). Each subscriber sends the lean line, and the full line (with `layout`,
/// `channels` and `selected_source`) as its first line and when these change (Ward-Beck-Audio-Tap#25).
pub(crate) fn stream_meters(request: Request, mut stream: TcpStream, _rest: Vec<u8>) {
    static FRAME: Shared<Arc<MeterFrame>> = Shared::new();
    if stream.write_all(sse_head(&request).as_bytes()).and_then(|_| stream.flush()).is_err() {
        return;
    }
    let mut sent: Option<Arc<MeterFrame>> = None;
    while !is_shutting_down() {
        demand::want();
        let frame = FRAME.get(METER_LINE_AGE, || Arc::new(meter_frame()));
        // A frame that this subscriber sent already: wait a short time for the next frame.
        if sent.as_ref().is_some_and(|sent_frame| Arc::ptr_eq(sent_frame, &frame)) {
            std::thread::sleep(Duration::from_millis(4));
            continue;
        }
        let line = frame.line_after(sent.as_deref());
        if stream.write_all(line.as_bytes()).and_then(|_| stream.flush()).is_err() {
            return;
        }
        sent = Some(frame);
        std::thread::sleep(Duration::from_millis(16)); // Approximately 60 frames per second.
    }
}

/// One frame of the meter stream: the lean line, the same line with the slow fields, and the slow fields alone.
///
/// Why: the slow fields (`layout`, `channels`, `selected_source`) seldom change; a subscriber sends them only in its
/// first line and when they change, so each line is half the bytes (Ward-Beck-Audio-Tap#25: 25.7 kilobytes each second per page in
/// silence before).
struct MeterFrame {
    /// The levels, `channels_db` and `mxl_write_head`, as one SSE `data:` line.
    lean: String,
    /// The lean fields and the slow fields, as one SSE `data:` line.
    full: String,
    /// The slow fields as JSON (JavaScript Object Notation). Why: `line_after` compares them with the frame that the subscriber sent last.
    slow: String,
}

impl MeterFrame {
    /// Gives the line to send after `last` (the frame that this subscriber sent last; None for its first line): the
    /// full line when the slow fields changed, else the lean line. Why: stream_meters calls it for each frame.
    fn line_after(&self, last: Option<&MeterFrame>) -> &str {
        match last {
            Some(last_frame) if last_frame.slow == self.slow => &self.lean,
            _ => &self.full,
        }
    }
}

/// Makes one meter frame from the levels and the MXL (Media eXchange Layer) write head (see `frame_of`).
/// Why: stream_meters shares this frame between all its subscribers.
fn meter_frame() -> MeterFrame {
    let (meters, (head_position, _sequence)) = {
        let _state_guard = wbs_common::state_lock();
        (services::patchbay().meter_levels(), services::mxl().master_head())
    };
    frame_of(&meters, head_position, json!(services::patchbay().selected_source()))
}

/// Makes the frame from the meter levels, the MXL write head and the selected source. The lines carry only what a page
/// reads: the four stereo levels, `channels_db` (the 5.1 bars) and `mxl_write_head` (the data-tab ring head). The
/// clocks (`tai_ns`, `ntp_sec`, `second_of_10`) and `mxl_write_seq` are gone: no page read them.
///
/// Why: a pure function, so that the test checks the lines without a running Tap.
fn frame_of(meters: &Value, head_position: usize, selected_source: Value) -> MeterFrame {
    let mut fields = Map::new();
    for (key, default) in [("left_db", -60.0), ("right_db", -60.0), ("left_vu", -42.0), ("right_vu", -42.0)] {
        fields.insert(key.into(), meters.get(key).cloned().unwrap_or(json!(default)));
    }
    // The 5.1 levels of the meter tap (left, right, centre, LFE (Low-Frequency Effects), left surround, right
    // surround), after the stereo keys.
    if let Some(value) = meters.get("channels_db") {
        fields.insert("channels_db".into(), value.clone());
    }
    fields.insert("mxl_write_head".into(), json!(head_position));
    let lean = format!("data: {}\n\n", python::dumps(&Value::Object(fields.clone())));
    let mut slow = Map::new();
    for key in ["layout", "channels"] {
        if let Some(value) = meters.get(key) {
            slow.insert(key.into(), value.clone());
        }
    }
    slow.insert("selected_source".into(), selected_source);
    fields.extend(slow.clone());
    MeterFrame { lean, full: format!("data: {}\n\n", python::dumps(&Value::Object(fields))), slow: python::dumps(&Value::Object(slow)) }
}

/// The wants of each open flow: its id → (the number of the list, the GETs (path + query) that it gets, each with
/// the time in milliseconds between two asks of the page). Why: stream_flow reads it, and POST /api/stream/want writes it.
type Wants = HashMap<String, (u64, Vec<(String, u64)>)>;
/// The limits of the pace of a want. The flow answers a target no more often than the page asks for it (`every`, in
/// milliseconds): at most ten times each second, at least one time each 10 seconds. Without `every` (an older page): ten times each second.
///
/// Why: a view that reads a big answer each 1.5 seconds must not get it ten times each second.
const EVERY_MINIMUM_MILLISECONDS: u64 = 100;
/// The maximum time between two answers of a want, in milliseconds. Why: see EVERY_MINIMUM_MILLISECONDS.
const EVERY_MAXIMUM_MILLISECONDS: u64 = 10_000;
/// Gives the wants of all open flows. Why: the flow threads and POST /api/stream/want share them.
fn wants() -> &'static Mutex<Wants> {
    static WANTS: OnceLock<Mutex<Wants>> = OnceLock::new();
    WANTS.get_or_init(Default::default)
}

/// The biggest answer that the flow carries (256 kilobytes). A bigger one goes as its head with `too_big: true` and no body;
/// the page then asks for it the plain way, one time for each change.
///
/// Why: whole-state answers of 0.3 to 2.5 megabytes went into each flow at each change and were parsed on the page's main thread
/// (XTM #42: 0.94 megabytes each second on an idle console).
pub(crate) const FLOW_MAXIMUM_BYTES: usize = 256 * 1024;
/// The length of one window of the flow's byte counts (10 seconds). Why: /api/stream/stats gives bytes each second over the last window.
const STATS_WINDOW: Duration = Duration::from_secs(10);

/// The bytes that the flows sent for one target. Why: /api/stream/stats names the target that fills the flow.
#[derive(Default)]
struct Sent {
    /// All bytes since the Tap started.
    bytes: u64,
    /// The number of answers sent.
    answers: u64,
    /// The number of answers that were too big for the flow.
    too_big: u64,
    /// The bytes in the window now open.
    window: u64,
    /// The bytes each second of the last closed window.
    rate: f64,
    /// The number of GETs that a flow made for this target (a shared answer counts one time).
    gets: u64,
    /// The time of these GETs, in microseconds.
    get_microseconds: u64,
    /// The microseconds of GET time in the window now open.
    window_microseconds: u64,
    /// The part of one core that the GETs used in the last closed window (1.0 = one core).
    cpu: f64,
}
/// The byte counts of all flows by target, and the start of the open window.
/// Why: the flow threads add to it, GET /api/stream/stats reads it.
fn sent() -> &'static Mutex<(Instant, HashMap<String, Sent>)> {
    static SENT: OnceLock<Mutex<(Instant, HashMap<String, Sent>)>> = OnceLock::new();
    SENT.get_or_init(|| Mutex::new((Instant::now(), Default::default())))
}
/// Closes the open window when it is 10 seconds old: each target's rate is its window's bytes each second. A target that sent
/// nothing in two windows leaves the list.
///
/// Why: count() and stats() call it, so that the rates are fresh without a thread of their own.
fn roll(counts: &mut (Instant, HashMap<String, Sent>)) {
    let age = counts.0.elapsed();
    if age < STATS_WINDOW {
        return;
    }
    let seconds = age.as_secs_f64();
    counts.1.retain(|_, target_counts| target_counts.window > 0 || target_counts.rate > 0.0 || target_counts.window_microseconds > 0 || target_counts.cpu > 0.0);
    for target_counts in counts.1.values_mut() {
        target_counts.rate = target_counts.window as f64 / seconds;
        target_counts.window = 0;
        target_counts.cpu = target_counts.window_microseconds as f64 / 1e6 / seconds;
        target_counts.window_microseconds = 0;
    }
    counts.0 = Instant::now();
}
/// Adds one answer of `byte_count` bytes on `target` to the counts. Why: stream_flow calls it for each event it writes.
fn count(target: &str, byte_count: usize, too_big: bool) {
    let mut counts = sent().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    roll(&mut counts);
    let target_counts = counts.1.entry(target.to_string()).or_default();
    target_counts.bytes += byte_count as u64;
    target_counts.answers += 1;
    target_counts.too_big += too_big as u64;
    target_counts.window += byte_count as u64;
}
/// Adds one GET of `target` that took `took` to the counts.
///
/// Why: /api/stream/stats then gives the CPU (Central Processing Unit) cost of each target, so the costly wants show without a profiler
/// (Ward-Beck-Audio-Tap#20).
fn count_get(target: &str, took: Duration) {
    let mut counts = sent().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    roll(&mut counts);
    let target_counts = counts.1.entry(target.to_string()).or_default();
    let microseconds = took.as_micros() as u64;
    target_counts.gets += 1;
    target_counts.get_microseconds += microseconds;
    target_counts.window_microseconds += microseconds;
}
/// Answers GET /api/stream/stats: {flows, bytes_per_s, get_cpu, window_s, targets: [{p, bytes_per_s, bytes, answers,
/// too_big, gets, get_ms, get_cpu}]}, the busiest target first. `get_cpu` is the part of one core that the GETs used.
///
/// Why: a browser trace sees only the flow's total (0.94 megabytes each second); this names the target that fills it
/// (XTM #42). The goal: under 20 kilobytes each second with the console idle on screen.
pub(crate) fn stats() -> Value {
    let mut counts = sent().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    roll(&mut counts);
    let mut list: Vec<(&String, &Sent)> = counts.1.iter().collect();
    list.sort_by(|first, second| second.1.rate.total_cmp(&first.1.rate).then(second.1.bytes.cmp(&first.1.bytes)));
    let total: f64 = list.iter().map(|(_, target_counts)| target_counts.rate).sum();
    let cpu: f64 = list.iter().map(|(_, target_counts)| target_counts.cpu).sum();
    let targets: Vec<Value> = list
        .iter()
        .map(|(target, target_counts)| {
            json!({"p": target, "bytes_per_s": target_counts.rate.round(), "bytes": target_counts.bytes, "answers": target_counts.answers, "too_big": target_counts.too_big,
                   "gets": target_counts.gets, "get_ms": target_counts.get_microseconds / 1000, "get_cpu": python::round(target_counts.cpu, 3)})
        })
        .collect();
    let flows = wants().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).len();
    json!({"flows": flows, "bytes_per_s": total.round(), "get_cpu": python::round(cpu, 3), "window_s": STATS_WINDOW.as_secs(), "max_answer_bytes": FLOW_MAXIMUM_BYTES, "targets": targets})
}

/// Handles POST /api/stream/want {id, want: [target…], every?: {target: milliseconds}}: what flow `id` gets from now on.
///
/// Why: user, 2026-12-07: "instead of a request getting an answer it just adds that request to the data flow". Each
/// target comes no more often than the page asks for it (2026-12-11 HAR (HTTP Archive): 436 megabytes in 63 seconds; each big
/// answer went 3 to 10 times each second to views that read it each 1.5 seconds).
pub(crate) fn want(body: &str) -> RouteResult {
    let posted: Value = serde_json::from_str(body).map_err(|parse_error| parse_error.to_string())?;
    let id = posted["id"].as_str().ok_or("id missing")?.to_string();
    let list: Vec<(String, u64)> = posted["want"]
        .as_array()
        .map(|targets| {
            targets
                .iter()
                .filter_map(Value::as_str)
                .filter(|target| target.starts_with("/api/") && !target.starts_with("/api/stream"))
                .take(128)
                .map(|target| (target.to_string(), posted["every"][target].as_u64().unwrap_or(0).clamp(EVERY_MINIMUM_MILLISECONDS, EVERY_MAXIMUM_MILLISECONDS)))
                .collect()
        })
        .unwrap_or_default();
    // The newest list wins, in any order of arrival of the POSTs (the page counts the number `n` up).
    let list_number = posted["n"].as_u64().unwrap_or(0);
    let mut all_wants = wants().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match all_wants.get_mut(&id) {
        None => return Ok(wbs_plugin::reply::json_error(404, "no such flow (open /api/stream/flow?id= first)")),
        // The same list again (a page that re-POSTs each second, XTM #78): keep the list, take the new number only.
        Some(entry) if (list_number == 0 || list_number >= entry.0) && entry.1 == list => entry.0 = list_number.max(entry.0),
        Some(entry) if list_number == 0 || list_number >= entry.0 => *entry = (list_number, list),
        Some(_) => {}
    }
    Ok(Reply::Empty(204))
}

/// Serves GET /api/stream/flow?id=<id>[&raw=1]: one Server-Sent Events stream with each GET that the page wants
/// (POST /api/stream/want).
///
/// - The TAP answers each wanted GET here, at its own pace (`every`, at most ten times each second).
/// - It sends an answer only when the answer changed: {p: target, s: status, t: content type, b: body}. It keeps
///   only a 64-bit hash of each answer that it sent.
/// - All flows share one answer for each target (stream_share::answer): N pages cost one GET for each period, not N.
/// - An answer over 256 kilobytes goes as {p, s, t, too_big: true, n} without its body (FLOW_MAXIMUM_BYTES).
/// - GET /api/stream/stats gives the bytes each second of each target (stats()).
/// - With raw=1, the first data line is the head without b, and the lines after it are the body. Thus the page
///   parses only the head, and does not escape and parse a 600 kilobyte answer two times.
/// - A comment each 5 seconds keeps the line open. When the page closes, the flow and its wants end.
///
/// Why: one connection for all the GETs of a page is less load than many polls.
pub(crate) fn stream_flow(request: Request, mut stream: TcpStream, _rest: Vec<u8>) {
    let (_, query) = split_target(&request.url);
    let id: String = query.split('&').find_map(|pair| pair.strip_prefix("id=")).map(wbs_plugin::reply::unquote_plus).unwrap_or_default();
    let raw = query.split('&').any(|pair| pair == "raw=1");
    if id.is_empty() || id.len() > 64 {
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
    }
    wants().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).entry(id.clone()).or_default();
    let head = sse_head(&request);
    let mut last: HashMap<String, u64> = HashMap::new();
    let mut due: HashMap<String, Instant> = HashMap::new();
    let mut beat = Instant::now();
    let mut ok = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(b": open\n\n")).and_then(|_| stream.flush()).is_ok();
    while ok && !is_shutting_down() {
        demand::want();
        let list = wants().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(&id).map(|entry| entry.1.clone()).unwrap_or_default();
        last.retain(|kept, _| list.iter().any(|(wanted, _)| wanted == kept));
        due.retain(|kept, _| list.iter().any(|(wanted, _)| wanted == kept));
        let now = Instant::now();
        let mut out = String::new();
        for (target, every) in &list {
            if due.get(target).is_some_and(|due_at| now < *due_at) {
                continue;
            }
            due.insert(target.clone(), now + Duration::from_millis(*every));
            let shared_answer = answer(target, Duration::from_millis(*every), || get_answer(target));
            if last.get(target) == Some(&shared_answer.hash) {
                continue;
            }
            last.insert(target.clone(), shared_answer.hash);
            let (status, content_type, body) = (shared_answer.status, &*shared_answer.content_type, &shared_answer.body[..]);
            let before = out.len();
            let too_big = body.len() > FLOW_MAXIMUM_BYTES;
            if too_big {
                out.push_str(&flow_event_too_big(target, status, content_type, body.len()));
            } else if raw {
                out.push_str(&flow_event_raw(target, status, content_type, body));
            } else {
                out.push_str(&format!("data: {}\n\n", python::dumps(&json!({"p": target, "s": status, "t": content_type, "b": String::from_utf8_lossy(body)}))));
            }
            count(target, out.len() - before, too_big);
        }
        if out.is_empty() && beat.elapsed() >= Duration::from_secs(5) {
            out.push_str(": beat\n\n");
        }
        if !out.is_empty() {
            beat = Instant::now();
            ok = stream.write_all(out.as_bytes()).and_then(|_| stream.flush()).is_ok();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    wants().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&id);
}

/// Runs the GET of one wanted target and gives its answer; adds its time to /api/stream/stats.
/// Why: stream_flow calls it through stream_share::answer, so that only one flow runs it for each period.
fn get_answer(target: &str) -> Answer {
    let started = Instant::now();
    let (path, query) = split_target(target);
    let (status, content_type, body) = match do_get(&path, &query) {
        Ok(Reply::Empty(status)) => (status, String::new(), Vec::new()),
        Ok(Reply::Json(status, body)) => (status, "application/json".to_string(), body),
        Ok(Reply::Html(html)) => (200, "text/html; charset=utf-8".to_string(), html.as_bytes().to_vec()),
        Ok(Reply::Raw(status, headers, body)) => (status, headers.iter().find(|(key, _)| key.eq_ignore_ascii_case("Content-Type")).map(|(_, value)| value.clone()).unwrap_or_default(), body),
        Err(route_error) => (500, "text/plain".to_string(), route_error.into_bytes()),
    };
    count_get(target, started.elapsed());
    Answer::new(status, content_type, body)
}

/// Gives the event of an answer too big for the flow: its head {p, s, t, too_big: true, n: bytes} alone, on one line.
///
/// Why: the page sees that the answer changed and asks for it the plain way when its view next asks (FLOW_MAXIMUM_BYTES).
fn flow_event_too_big(target: &str, status: u16, content_type: &str, byte_count: usize) -> String {
    format!("data: {}\n\n", python::dumps(&json!({"p": target, "s": status, "t": content_type, "too_big": true, "n": byte_count})))
}

/// Gives one raw flow event: the head {p, s, t} on the first data line, the body on the lines after it. SSE joins the
/// lines with '\n', so the page splits at the first one. A '\r' ends an SSE line, so the function removes it.
///
/// Why: the raw=1 form of stream_flow.
fn flow_event_raw(target: &str, status: u16, content_type: &str, bytes: &[u8]) -> String {
    let body = String::from_utf8_lossy(bytes);
    let mut event = format!("data: {}\n", python::dumps(&json!({"p": target, "s": status, "t": content_type})));
    for line in body.split('\n') {
        event.push_str("data: ");
        event.push_str(line.trim_end_matches('\r'));
        event.push('\n');
    }
    event.push('\n');
    event
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_line_sends_the_slow_fields_only_first_and_on_change() {
        let meters = json!({"left_db": -100.0, "right_db": -100.0, "left_vu": -82.0, "right_vu": -82.0, "layout": "5.1",
                            "channels": ["L", "R", "C", "LFE", "Ls", "Rs"], "channels_db": [-100.0, -100.0, -100.0, -100.0, -100.0, -100.0]});
        let first_frame = frame_of(&meters, 413_699, json!("wbs_input_bus.monitor"));
        let first = first_frame.line_after(None);
        for key in ["left_db", "right_vu", "channels_db", "mxl_write_head", "layout", "channels", "selected_source"] {
            assert!(first.contains(&format!("\"{key}\"")), "first line has {key}: {first}");
        }
        let second_frame = frame_of(&meters, 415_747, json!("wbs_input_bus.monitor"));
        let lean = second_frame.line_after(Some(&first_frame));
        assert!(lean.contains("\"channels_db\"") && lean.contains("415747"), "{lean}");
        for key in ["layout", "\"channels\"", "selected_source", "tai_ns", "ntp_sec", "second_of_10", "mxl_write_seq"] {
            assert!(!lean.contains(key), "lean line has no {key}: {lean}");
        }
        assert!(lean.len() * 2 < 430, "under half the old ~430 B line: {} B", lean.len());
        let third_frame = frame_of(&meters, 0, json!("other.monitor"));
        assert!(third_frame.line_after(Some(&second_frame)).contains("other.monitor"), "a new source goes in the next line");
    }

    #[test]
    fn want_needs_an_open_flow() {
        assert!(matches!(want(r#"{"id":"nope","want":["/api/status"]}"#), Ok(Reply::Json(404, _))));
        wants().lock().unwrap().insert("t1".into(), (0, vec![]));
        assert!(matches!(want(r#"{"id":"t1","want":["/api/status","/api/stream/meters","/x"]}"#), Ok(Reply::Empty(204))));
        assert_eq!(wants().lock().unwrap()["t1"].1, vec![("/api/status".to_string(), 100)], "only /api/ GETs, never a stream");
        assert!(matches!(want(r#"{"id":"t1","n":5,"want":["/api/bpm"]}"#), Ok(Reply::Empty(204))));
        let _ = want(r#"{"id":"t1","n":4,"want":["/api/racks"]}"#);
        assert_eq!(wants().lock().unwrap()["t1"].1, vec![("/api/bpm".to_string(), 100)], "an older list landing late is ignored");
        let _ = want(r#"{"id":"t1","n":9,"want":["/api/bpm"]}"#);
        assert_eq!(wants().lock().unwrap()["t1"], (9, vec![("/api/bpm".to_string(), 100)]), "the same list again: only n moves");
    }

    #[test]
    fn a_get_is_timed_in_the_stats() {
        count_get("/api/test-timed", Duration::from_millis(3));
        let statistics = stats();
        let timed = statistics["targets"].as_array().unwrap().iter().find(|target| target["p"] == "/api/test-timed").unwrap().clone();
        assert_eq!((timed["gets"].as_u64(), timed["get_ms"].as_u64()), (Some(1), Some(3)));
        assert!(statistics["get_cpu"].is_number());
    }

    #[test]
    fn want_keeps_each_targets_pace() {
        wants().lock().unwrap().insert("t2".into(), (0, vec![]));
        let _ = want(r#"{"id":"t2","n":1,"want":["/api/status","/api/mxl","/api/bpm"],"every":{"/api/status":1500,"/api/mxl":5,"/api/bpm":99999}}"#);
        assert_eq!(
            wants().lock().unwrap()["t2"].1,
            vec![("/api/status".to_string(), 1500), ("/api/mxl".to_string(), 100), ("/api/bpm".to_string(), 10_000)],
            "the page's own gap, kept between ten a second and one in 10 s"
        );
    }

    #[test]
    fn raw_flow_event_is_head_then_body() {
        let event = flow_event_raw("/api/x?since=1", 200, "application/json", b"{\"a\":1}");
        assert_eq!(event, "data: {\"p\": \"/api/x?since=1\", \"s\": 200, \"t\": \"application/json\"}\ndata: {\"a\":1}\n\n");
        let event = flow_event_raw("/", 200, "text/html", b"<p>\r\n</p>");
        assert!(event.ends_with("\ndata: <p>\ndata: </p>\n\n"), "{event}");
    }

    #[test]
    fn a_big_answer_is_a_head_alone_and_counted() {
        let event = flow_event_too_big("/api/status", 200, "application/json", 800_000);
        assert_eq!(event, "data: {\"p\": \"/api/status\", \"s\": 200, \"t\": \"application/json\", \"too_big\": true, \"n\": 800000}\n\n");
        assert!(event.len() < 200);
        count("/api/test-stats", 1000, false);
        count("/api/test-stats", event.len(), true);
        let statistics = stats();
        let counted = statistics["targets"].as_array().unwrap().iter().find(|target| target["p"] == "/api/test-stats").unwrap().clone();
        assert_eq!((counted["answers"].as_u64(), counted["too_big"].as_u64(), counted["bytes"].as_u64()), (Some(2), Some(1), Some(1000 + event.len() as u64)));
        assert_eq!(statistics["max_answer_bytes"], 256 * 1024);
    }
}
