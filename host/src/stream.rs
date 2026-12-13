// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Server-Sent Events streams: the meter stream and the flow (one connection between a page and the TAP).
//!
//! Why a separate file: the streams and the wants of the flows are one job, apart from the routes (http.rs). http.rs
//! moves GET /api/stream/meters and /api/stream/flow here, and gives POST /api/stream/want to `want`.

use serde_json::{json, Map, Value};
use std::io::Write;
use std::net::TcpStream;
use std::time::Duration;

use crate::http::{cors_for, do_get, split_target};
use crate::server::Req;
use crate::stream_share::{answer, Answer, Shared};
use wbs_common::demand;
use wbs_common::{current_tai_ns, is_shutting_down, now_f64};
use wbs_plugin::services;
use wbs_plugin::{Reply, RouteResult};
use wbs_pyshim as py;

/// Gives the head of a Server-Sent Events stream (HTTP/1.0: the stream ends when the connection ends).
/// Why: the meter stream and the flow start with it.
pub(crate) fn sse_head(rq: &Req) -> String {
    let mut head = String::from("HTTP/1.0 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n");
    for (k, v) in cors_for(rq) {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    head
}

/// The age at which the shared meter line is made again (15 ms, just under one frame of 16 ms).
/// Why: all meter subscribers send the same line; only one of them makes it in each frame.
const METER_LINE_AGE: Duration = Duration::from_millis(15);

/// Sends the live meters as Server-Sent Events at approx. 60 FPS. Why: the Tap page and the XTM meters read this stream.
///
/// All subscribers share one line for each frame (`meter_line`), so N pages take the state lock one time for each
/// frame, not N times (Ward-Beck-Audio-Tap#20).
pub(crate) fn stream_meters(rq: Req, mut w: TcpStream, _rest: Vec<u8>) {
    static LINE: Shared<std::sync::Arc<String>> = Shared::new();
    if w.write_all(sse_head(&rq).as_bytes()).and_then(|_| w.flush()).is_err() {
        return;
    }
    let mut sent: Option<std::sync::Arc<String>> = None;
    while !is_shutting_down() {
        demand::want();
        let line = LINE.get(METER_LINE_AGE, || std::sync::Arc::new(meter_line()));
        // A line that this subscriber sent already: wait a short time for the next frame.
        if sent.as_ref().is_some_and(|s| std::sync::Arc::ptr_eq(s, &line)) {
            std::thread::sleep(Duration::from_millis(4));
            continue;
        }
        if w.write_all(line.as_bytes()).and_then(|_| w.flush()).is_err() {
            return;
        }
        sent = Some(line);
        std::thread::sleep(Duration::from_millis(16)); // Approx. 60 FPS.
    }
}

/// Makes one meter event: the levels, the MXL write head and the clocks, as one SSE `data:` line.
/// Why: stream_meters shares this line between all its subscribers.
fn meter_line() -> String {
    let (meters, (head_pos, seq), tai_ns, ntp) = {
        let _g = wbs_common::state_lock();
        (services::patchbay().meter_levels(), services::mxl().master_head(), current_tai_ns(), now_f64())
    };
    let mut m = Map::new();
    for (k, d) in [("left_db", -60.0), ("right_db", -60.0), ("left_vu", -42.0), ("right_vu", -42.0)] {
        m.insert(k.into(), meters.get(k).cloned().unwrap_or(json!(d)));
    }
    // The 5.1 channels of the meter tap (L R C LFE Ls Rs), after the stereo keys.
    for k in ["layout", "channels", "channels_db"] {
        if let Some(v) = meters.get(k) {
            m.insert(k.into(), v.clone());
        }
    }
    m.insert("mxl_write_head".into(), json!(head_pos));
    m.insert("mxl_write_seq".into(), json!(seq));
    m.insert("tai_ns".into(), json!(tai_ns));
    m.insert("ntp_sec".into(), json!(ntp));
    m.insert("second_of_10".into(), json!(py::round(ntp % 10.0, 4)));
    m.insert("selected_source".into(), json!(services::patchbay().selected_source()));
    format!("data: {}\n\n", py::dumps(&Value::Object(m)))
}

/// The wants of each open flow: its id → (the number of the list, the GETs (path + query) that it gets, each with
/// the time in ms between two asks of the page). Why: stream_flow reads it, and POST /api/stream/want writes it.
type Wants = std::collections::HashMap<String, (u64, Vec<(String, u64)>)>;
/// The limits of the pace of a want. The flow answers a target no more often than the page asks for it (`every`, ms):
/// max. ten times each second, min. one time each 10 s. Without `every` (an older page): ten times each second.
///
/// Why: a view that reads a big answer each 1.5 s must not get it ten times each second.
const EVERY_MIN_MS: u64 = 100;
/// The maximum time between two answers of a want, in ms. Why: see EVERY_MIN_MS.
const EVERY_MAX_MS: u64 = 10_000;
/// Gives the wants of all open flows. Why: the flow threads and POST /api/stream/want share them.
fn wants() -> &'static std::sync::Mutex<Wants> {
    static W: std::sync::OnceLock<std::sync::Mutex<Wants>> = std::sync::OnceLock::new();
    W.get_or_init(Default::default)
}

/// The biggest answer that the flow carries (256 kB). A bigger one goes as its head with `too_big: true` and no body;
/// the page then asks for it the plain way, one time for each change.
///
/// Why: whole-state answers of 0.3-2.5 MB went into each flow at each change and were parsed on the page's main thread
/// (XTM #42: 0.94 MB/s on an idle console).
pub(crate) const FLOW_MAX_BYTES: usize = 256 * 1024;
/// The length of one window of the flow's byte counts (10 s). Why: /api/stream/stats gives bytes/s over the last window.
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
    /// The bytes/s of the last closed window.
    rate: f64,
    /// The number of GETs that a flow made for this target (a shared answer counts one time).
    gets: u64,
    /// The time of these GETs, in µs.
    get_us: u64,
    /// The µs of GET time in the window now open.
    window_us: u64,
    /// The part of one core that the GETs used in the last closed window (1.0 = one core).
    cpu: f64,
}
/// The byte counts of all flows by target, and the start of the open window.
/// Why: the flow threads add to it, GET /api/stream/stats reads it.
fn sent() -> &'static std::sync::Mutex<(std::time::Instant, std::collections::HashMap<String, Sent>)> {
    static S: std::sync::OnceLock<std::sync::Mutex<(std::time::Instant, std::collections::HashMap<String, Sent>)>> = std::sync::OnceLock::new();
    S.get_or_init(|| std::sync::Mutex::new((std::time::Instant::now(), Default::default())))
}
/// Closes the open window when it is 10 s old: each target's rate is its window's bytes/s. A target that sent
/// nothing in two windows leaves the list.
///
/// Why: count() and stats() call it, so that the rates are fresh without a thread of their own.
fn roll(s: &mut (std::time::Instant, std::collections::HashMap<String, Sent>)) {
    let age = s.0.elapsed();
    if age < STATS_WINDOW {
        return;
    }
    let secs = age.as_secs_f64();
    s.1.retain(|_, x| x.window > 0 || x.rate > 0.0 || x.window_us > 0 || x.cpu > 0.0);
    for x in s.1.values_mut() {
        x.rate = x.window as f64 / secs;
        x.window = 0;
        x.cpu = x.window_us as f64 / 1e6 / secs;
        x.window_us = 0;
    }
    s.0 = std::time::Instant::now();
}
/// Adds one answer of `n` bytes on `target` to the counts. Why: stream_flow calls it for each event it writes.
fn count(target: &str, n: usize, too_big: bool) {
    let mut s = sent().lock().unwrap_or_else(|e| e.into_inner());
    roll(&mut s);
    let x = s.1.entry(target.to_string()).or_default();
    x.bytes += n as u64;
    x.answers += 1;
    x.too_big += too_big as u64;
    x.window += n as u64;
}
/// Adds one GET of `target` that took `took` to the counts.
///
/// Why: /api/stream/stats then gives the CPU cost of each target, so the costly wants show without a profiler
/// (Ward-Beck-Audio-Tap#20).
fn count_get(target: &str, took: Duration) {
    let mut s = sent().lock().unwrap_or_else(|e| e.into_inner());
    roll(&mut s);
    let x = s.1.entry(target.to_string()).or_default();
    let us = took.as_micros() as u64;
    x.gets += 1;
    x.get_us += us;
    x.window_us += us;
}
/// Answers GET /api/stream/stats: {flows, bytes_per_s, get_cpu, window_s, targets: [{p, bytes_per_s, bytes, answers,
/// too_big, gets, get_ms, get_cpu}]}, the busiest target first. `get_cpu` is the part of one core that the GETs used.
///
/// Why: a browser trace sees only the flow's total (0.94 MB/s); this names the target that fills it (XTM #42). The
/// goal: under 20 kB/s with the console idle on screen.
pub(crate) fn stats() -> Value {
    let mut s = sent().lock().unwrap_or_else(|e| e.into_inner());
    roll(&mut s);
    let mut list: Vec<(&String, &Sent)> = s.1.iter().collect();
    list.sort_by(|a, b| b.1.rate.total_cmp(&a.1.rate).then(b.1.bytes.cmp(&a.1.bytes)));
    let total: f64 = list.iter().map(|(_, x)| x.rate).sum();
    let cpu: f64 = list.iter().map(|(_, x)| x.cpu).sum();
    let targets: Vec<Value> = list
        .iter()
        .map(|(p, x)| {
            json!({"p": p, "bytes_per_s": x.rate.round(), "bytes": x.bytes, "answers": x.answers, "too_big": x.too_big,
                   "gets": x.gets, "get_ms": x.get_us / 1000, "get_cpu": py::round(x.cpu, 3)})
        })
        .collect();
    let flows = wants().lock().unwrap_or_else(|e| e.into_inner()).len();
    json!({"flows": flows, "bytes_per_s": total.round(), "get_cpu": py::round(cpu, 3), "window_s": STATS_WINDOW.as_secs(), "max_answer_bytes": FLOW_MAX_BYTES, "targets": targets})
}

/// Handles POST /api/stream/want {id, want: [target…], every?: {target: ms}}: what flow `id` gets from now on.
///
/// Why: user, 2026-12-07: "instead of a request getting an answer it just adds that request to the data flow". Each
/// target comes no more often than the page asks for it (2026-12-11 HAR: 436 MB in 63 s; each big answer went 3-10
/// times each second to views that read it each 1.5 s).
pub(crate) fn want(body: &str) -> RouteResult {
    let v: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let id = v["id"].as_str().ok_or("id missing")?.to_string();
    let list: Vec<(String, u64)> = v["want"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter(|t| t.starts_with("/api/") && !t.starts_with("/api/stream"))
                .take(128)
                .map(|t| (t.to_string(), v["every"][t].as_u64().unwrap_or(0).clamp(EVERY_MIN_MS, EVERY_MAX_MS)))
                .collect()
        })
        .unwrap_or_default();
    // The newest list wins, in any order of arrival of the POSTs (the page counts n up).
    let n = v["n"].as_u64().unwrap_or(0);
    let mut w = wants().lock().unwrap_or_else(|e| e.into_inner());
    match w.get_mut(&id) {
        None => return Ok(wbs_plugin::reply::json_error(404, "no such flow (open /api/stream/flow?id= first)")),
        // The same list again (a page that re-POSTs each second, XTM #78): keep the list, take the new number only.
        Some(e) if (n == 0 || n >= e.0) && e.1 == list => e.0 = n.max(e.0),
        Some(e) if n == 0 || n >= e.0 => *e = (n, list),
        Some(_) => {}
    }
    Ok(Reply::Empty(204))
}

/// Serves GET /api/stream/flow?id=<id>[&raw=1]: one Server-Sent Events stream with each GET that the page wants
/// (POST /api/stream/want).
///
/// - The TAP answers each wanted GET here, at its own pace (`every`, max. ten times each second).
/// - It sends an answer only when the answer changed: {p: target, s: status, t: content type, b: body}. It keeps
///   only a 64-bit hash of each answer that it sent.
/// - All flows share one answer for each target (stream_share::answer): N pages cost one GET for each period, not N.
/// - An answer over 256 kB goes as {p, s, t, too_big: true, n} without its body (FLOW_MAX_BYTES).
/// - GET /api/stream/stats gives the bytes/s of each target (stats()).
/// - With raw=1, the first data line is the head without b, and the lines after it are the body. Thus the page
///   parses only the head, and does not escape and parse a 600 kB answer two times.
/// - A comment each 5 s keeps the line open. When the page closes, the flow and its wants end.
///
/// Why: one connection for all the GETs of a page is less load than many polls.
pub(crate) fn stream_flow(rq: Req, mut w: TcpStream, _rest: Vec<u8>) {
    let (_, query) = split_target(&rq.url);
    let id: String = query.split('&').find_map(|kv| kv.strip_prefix("id=")).map(wbs_plugin::reply::unquote_plus).unwrap_or_default();
    let raw = query.split('&').any(|kv| kv == "raw=1");
    if id.is_empty() || id.len() > 64 {
        let _ = w.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
    }
    wants().lock().unwrap_or_else(|e| e.into_inner()).entry(id.clone()).or_default();
    let head = sse_head(&rq);
    let mut last: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    let mut due: std::collections::HashMap<String, std::time::Instant> = std::collections::HashMap::new();
    let mut beat = std::time::Instant::now();
    let mut ok = w.write_all(head.as_bytes()).and_then(|_| w.write_all(b": open\n\n")).and_then(|_| w.flush()).is_ok();
    while ok && !is_shutting_down() {
        demand::want();
        let list = wants().lock().unwrap_or_else(|e| e.into_inner()).get(&id).map(|e| e.1.clone()).unwrap_or_default();
        last.retain(|k, _| list.iter().any(|(t, _)| t == k));
        due.retain(|k, _| list.iter().any(|(t, _)| t == k));
        let now = std::time::Instant::now();
        let mut out = String::new();
        for (t, every) in &list {
            if due.get(t).is_some_and(|d| now < *d) {
                continue;
            }
            due.insert(t.clone(), now + Duration::from_millis(*every));
            let a = answer(t, Duration::from_millis(*every), || get_answer(t));
            if last.get(t) == Some(&a.hash) {
                continue;
            }
            last.insert(t.clone(), a.hash);
            let (s, ty, b) = (a.status, &*a.ty, &a.body[..]);
            let before = out.len();
            let too_big = b.len() > FLOW_MAX_BYTES;
            if too_big {
                out.push_str(&flow_event_too_big(t, s, ty, b.len()));
            } else if raw {
                out.push_str(&flow_event_raw(t, s, ty, b));
            } else {
                out.push_str(&format!("data: {}\n\n", py::dumps(&json!({"p": t, "s": s, "t": ty, "b": String::from_utf8_lossy(b)}))));
            }
            count(t, out.len() - before, too_big);
        }
        if out.is_empty() && beat.elapsed() >= Duration::from_secs(5) {
            out.push_str(": beat\n\n");
        }
        if !out.is_empty() {
            beat = std::time::Instant::now();
            ok = w.write_all(out.as_bytes()).and_then(|_| w.flush()).is_ok();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    wants().lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
}

/// Runs the GET of one wanted target and gives its answer; adds its time to /api/stream/stats.
/// Why: stream_flow calls it through stream_share::answer, so that only one flow runs it for each period.
fn get_answer(t: &str) -> Answer {
    let started = std::time::Instant::now();
    let (p, q) = split_target(t);
    let (s, ty, b) = match do_get(&p, &q) {
        Ok(Reply::Empty(s)) => (s, String::new(), Vec::new()),
        Ok(Reply::Json(s, b)) => (s, "application/json".to_string(), b),
        Ok(Reply::Html(h)) => (200, "text/html; charset=utf-8".to_string(), h.as_bytes().to_vec()),
        Ok(Reply::Raw(s, h, b)) => (s, h.iter().find(|(k, _)| k.eq_ignore_ascii_case("Content-Type")).map(|(_, v)| v.clone()).unwrap_or_default(), b),
        Err(e) => (500, "text/plain".to_string(), e.into_bytes()),
    };
    count_get(t, started.elapsed());
    Answer::new(s, ty, b)
}

/// Gives the event of an answer too big for the flow: its head {p, s, t, too_big: true, n: bytes} alone, on one line.
///
/// Why: the page sees that the answer changed and asks for it the plain way when its view next asks (FLOW_MAX_BYTES).
fn flow_event_too_big(t: &str, s: u16, ty: &str, n: usize) -> String {
    format!("data: {}\n\n", py::dumps(&json!({"p": t, "s": s, "t": ty, "too_big": true, "n": n})))
}

/// Gives one raw flow event: the head {p, s, t} on the first data line, the body on the lines after it. SSE joins the
/// lines with '\n', so the page splits at the first one. A '\r' ends an SSE line, so the function removes it.
///
/// Why: the raw=1 form of stream_flow.
fn flow_event_raw(t: &str, s: u16, ty: &str, b: &[u8]) -> String {
    let body = String::from_utf8_lossy(b);
    let mut ev = format!("data: {}\n", py::dumps(&json!({"p": t, "s": s, "t": ty})));
    for line in body.split('\n') {
        ev.push_str("data: ");
        ev.push_str(line.trim_end_matches('\r'));
        ev.push('\n');
    }
    ev.push('\n');
    ev
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let st = stats();
        let x = st["targets"].as_array().unwrap().iter().find(|x| x["p"] == "/api/test-timed").unwrap().clone();
        assert_eq!((x["gets"].as_u64(), x["get_ms"].as_u64()), (Some(1), Some(3)));
        assert!(st["get_cpu"].is_number());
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
        let ev = flow_event_raw("/api/x?since=1", 200, "application/json", b"{\"a\":1}");
        assert_eq!(ev, "data: {\"p\": \"/api/x?since=1\", \"s\": 200, \"t\": \"application/json\"}\ndata: {\"a\":1}\n\n");
        let ev = flow_event_raw("/", 200, "text/html", b"<p>\r\n</p>");
        assert!(ev.ends_with("\ndata: <p>\ndata: </p>\n\n"), "{ev}");
    }

    #[test]
    fn a_big_answer_is_a_head_alone_and_counted() {
        let ev = flow_event_too_big("/api/status", 200, "application/json", 800_000);
        assert_eq!(ev, "data: {\"p\": \"/api/status\", \"s\": 200, \"t\": \"application/json\", \"too_big\": true, \"n\": 800000}\n\n");
        assert!(ev.len() < 200);
        count("/api/test-stats", 1000, false);
        count("/api/test-stats", ev.len(), true);
        let st = stats();
        let x = st["targets"].as_array().unwrap().iter().find(|x| x["p"] == "/api/test-stats").unwrap().clone();
        assert_eq!((x["answers"].as_u64(), x["too_big"].as_u64(), x["bytes"].as_u64()), (Some(2), Some(1), Some(1000 + ev.len() as u64)));
        assert_eq!(st["max_answer_bytes"], 256 * 1024);
    }
}
