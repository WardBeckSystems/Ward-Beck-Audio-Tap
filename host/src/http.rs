// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Port of WBSHandler in ward-beck-audio-tab.py: the HTTP API and UI on :8467.
//!
//! The host owns only the transport: the front page, the SSE meter stream and shutdown. Every
//! other route belongs to a plugged-in application (wbs_plugin::route_get / route_post).
//!
//! The transport is crate::server: a fixed pool of workers, long-lived streams (the SSE meters and flow, the ingest
//! WebSocket) on a bounded set of their own, 503 when full (XTM #27). Every request served, and every tick of an open
//! stream, is a want (wbs_common::demand, XTM #36): the Tap works only while something wants it. JSON bodies are written
//! with Python's json.dumps formatting. A route that would have raised in the Python
//! (bad JSON body, int("abc"), ...) answers 500 with no body instead of dropping the socket.

use serde_json::{json, Map, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

use crate::server::{self, Conn, Next, Req, StreamSlot};
use wbs_common::demand;

use wbs_common::{current_tai_ns, is_shutting_down, now_f64, port, shutdown_flag};
use wbs_plugin::services;
use wbs_pyshim as py;

pub use wbs_plugin::{Reply, RouteResult};

/// The TAP front page (Python HTML_UI).
pub const TAP_HTML: &str = include_str!("../web/tap.html");

/// The request's Origin header, if it sent one.
fn origin_of(rq: &Req) -> Option<String> {
    rq.header("Origin").map(str::to_string)
}

/// The CORS headers a response to `rq` gets: its own origin echoed when it is a Ward-Beck page (crate::guard), never
/// `*`; only `Vary: Origin` otherwise.
pub fn cors_for(rq: &Req) -> Vec<(String, String)> {
    let o = origin_of(rq).filter(|o| crate::guard::origin_allowed(o, crate::guard::policy()));
    crate::guard::cors_headers(o.as_deref())
}

/// Bind WBS_BIND:PORT (default 127.0.0.1, loopback only). A container on a bridge
/// network sets WBS_BIND=0.0.0.0 and publishes the port as 127.0.0.1:8467:8467. The Local-only profile forces
/// 127.0.0.1 whatever WBS_BIND says.
pub fn bind() -> Result<TcpListener, String> {
    let host = bind_host();
    TcpListener::bind((host.as_str(), port())).map_err(|e| e.to_string())
}

/// The address to bind: WBS_BIND, else 127.0.0.1; always 127.0.0.1 when the profile is loopback only.
pub fn bind_host() -> String {
    let asked = std::env::var("WBS_BIND").ok().map(|h| h.trim().to_string()).filter(|h| !h.is_empty());
    if wbs_common::profile::gates().loopback_only {
        if asked.as_deref().is_some_and(|h| h != "127.0.0.1") {
            wbs_log::warn("http", &format!("profile {}: bound to 127.0.0.1, WBS_BIND={} ignored", wbs_common::profile::current().name(), asked.as_deref().unwrap_or("")));
        }
        return "127.0.0.1".into();
    }
    asked.unwrap_or_else(|| "127.0.0.1".into())
}

/// Serve forever: the worker pool (crate::server).
pub fn serve(listener: TcpListener) {
    server::accept(listener, handle, None);
}

/// The intercom panels, each served as a URL on a socket of its own (user, 2026-12-06: "should be a local port per
/// panel actually", "like each is served as a URL with a socket"): M7880 coms line n on 7880+n (7881 … 7888), M7886
/// announcer turret n on 7890+n (7891 … 7898). Each serves the full HTML ("Full HTML as well": the XTM's own
/// files, see site_file / fetched_file; the page knows its panel by its port) and /api/… is this Tap's own API, so the panel's socket
/// is the whole panel. Only the real Tap (:8467)
/// opens them, so a side-by-side test Tap (WBS_PORT) never takes them unless WBS_PANEL_PORTS=1; =0 turns them off.
pub const PANEL_SOCKETS: [(&str, u16); 2] = [("M7880", 7880), ("M7886", 7890)];

pub fn panel_port(model: &str, n: u8) -> Option<u16> {
    PANEL_SOCKETS.iter().find(|(m, _)| *m == model).map(|(_, base)| base + n as u16)
}

fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "webmanifest" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

/// The site's folder (wbs_common::site: `--site`, `WBS_SITE`, `site/` beside the binary …), if there is one.
pub fn site_dir() -> Option<&'static std::path::Path> {
    wbs_common::site::current()
}

/// A first path segment that names a locale (`fr-CA`, `en`, `zh-Hans`): the XTM's locale URLs.
fn is_locale(seg: &str) -> bool {
    let mut parts = seg.split('-');
    let lang = parts.next().unwrap_or("");
    (2..=3).contains(&lang.len())
        && lang.chars().all(|c| c.is_ascii_lowercase())
        && parts.all(|p| (2..=4).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// How long a browser may keep a site file: the hashed `assets/*` for a year, everything else asked again each time
/// (index.html, *.html, sw.js, manifest.json …), so a new site is picked up at once.
fn cache_control(rel: &str) -> &'static str {
    if rel.starts_with("assets/") || rel.contains("/assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    }
}

/// A site file, read from disk each time (no cache: a swapped site shows at once): (status, headers, body).
/// `/` and an app route with no extension (`/fr-CA`, `/routing`) are index.html; `/fr-CA/assets/x.js` is
/// `assets/x.js` (the build's relative base); a missing file with an extension is 404, never the page.
pub fn site_file(dir: &std::path::Path, path: &str) -> Reply {
    let rel = path.trim_start_matches('/');
    if rel.split('/').any(|s| s == "..") || rel.contains('\\') {
        return Reply::Empty(404);
    }
    let found = |r: &str| -> Option<String> {
        let r = if r.is_empty() || r.ends_with('/') { format!("{r}index.html") } else { r.to_string() };
        dir.join(&r).is_file().then_some(r)
    };
    let rel = found(rel)
        .or_else(|| rel.split_once('/').filter(|(first, _)| is_locale(first)).and_then(|(_, rest)| found(rest)))
        .or_else(|| (!rel.rsplit('/').next().unwrap_or("").contains('.')).then(|| "index.html".to_string()).filter(|r| dir.join(r).is_file()));
    let Some(rel) = rel else { return Reply::Empty(404) };
    match std::fs::read(dir.join(&rel)) {
        Ok(body) => Reply::Raw(200, vec![("Content-Type".into(), mime(&rel).into()), ("Cache-Control".into(), cache_control(&rel).into())], body),
        Err(_) => Reply::Empty(404),
    }
}

/// With no site: the XTM fetched from WBS_LAUNCH_URL (https://ward-beck.ca) for the panel ports, its assets kept.
/// An app route (no extension) is the page; a missing file is missing. Never on :8467 (that is offline or the Tap page).
fn fetched_file(path: &str) -> Option<(Vec<u8>, &'static str)> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, (Vec<u8>, &'static str)>>> = OnceLock::new();
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() || rel.contains("..") { "index.html" } else { rel };
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.lock().ok()?.get(rel) {
        return Some(hit.clone());
    }
    let base = std::env::var("WBS_LAUNCH_URL").unwrap_or_else(|_| "https://ward-beck.ca".into());
    let get = |r: &str| -> Option<Vec<u8>> {
        let resp = ureq::get(&format!("{}/{r}", base.trim_end_matches('/'))).timeout(Duration::from_secs(15)).call().ok()?;
        let mut b = Vec::new();
        resp.into_reader().read_to_end(&mut b).ok()?;
        Some(b)
    };
    match get(rel) {
        Some(b) => {
            let hit = (b, mime(rel));
            // the page itself is fetched fresh each time (a new deploy names new assets); its assets are kept
            if rel != "index.html" {
                cache.lock().ok()?.insert(rel.to_string(), hit.clone());
            }
            Some(hit)
        }
        None if !rel.rsplit('/').next().unwrap_or("").contains('.') => get("index.html").map(|b| (b, mime("index.html"))),
        None => None,
    }
}

/// Open the sixteen panel sockets (a port already taken is logged and skipped).
pub fn serve_panels() {
    let want = std::env::var("WBS_PANEL_PORTS").unwrap_or_default();
    if want.trim() == "0" || (port() != 8467 && want.trim() != "1") {
        return;
    }
    let host = bind_host();
    for (model, _) in PANEL_SOCKETS {
        for n in 1..=8u8 {
            let p = panel_port(model, n).unwrap_or(0);
            let panel = format!("{model}.{n}");
            match TcpListener::bind((host.trim(), p)) {
                Ok(listener) => {
                    std::thread::Builder::new().name(format!("panel-{p}")).spawn(move || server::accept(listener, panel_request, None)).ok();
                }
                Err(e) => wbs_log::error("http", &format!("{panel} panel socket :{p} not opened: {e}")),
            }
        }
    }
    println!("[WARD BECK TAP] Intercom panels: M7880 line n on http://127.0.0.1:788n, M7886 announcer n on http://127.0.0.1:789n");
}

/// A panel socket's request: the XTM's own files, else the Tap's API.
fn panel_request(conn: &mut Conn, rq: Req, panel: Option<&'static str>) -> Next {
    let (path, _) = split_target(&rq.url);
    if rq.method != "GET" || path.starts_with("/api/") {
        return handle(conn, rq, panel);
    }
    demand::want();
    if let Some(dir) = site_dir() {
        return send(conn, &rq, site_file(dir, &path));
    }
    // no site: fetched from the web, unless the profile keeps the Tap off it (Local only)
    if !wbs_common::profile::gates().panel_fetch {
        return send(conn, &rq, Reply::Empty(404));
    }
    match fetched_file(&path) {
        Some((body, ct)) => send(conn, &rq, Reply::Raw(200, vec![("Content-Type".into(), ct.into()), ("Cache-Control".into(), "no-cache".into())], body)),
        None => send(conn, &rq, Reply::Empty(404)),
    }
}

/// Split a request target into (path, query) like urllib.parse.urlparse.
pub fn split_target(target: &str) -> (String, String) {
    let mut t = target;
    for scheme in ["http://", "https://"] {
        if let Some(rest) = t.strip_prefix(scheme) {
            t = rest.find('/').map(|i| &rest[i..]).unwrap_or("");
        }
    }
    let t = t.split('#').next().unwrap_or("");
    match t.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (t.to_string(), String::new()),
    }
}

fn send(conn: &mut Conn, rq: &Req, reply: Reply) -> Next {
    let (status, mut headers, body): (u16, Vec<(String, String)>, Vec<u8>) = match reply {
        Reply::Empty(s) => (s, vec![], Vec::new()),
        Reply::Json(s, b) => (s, vec![("Content-Type".into(), "application/json".into())], b),
        Reply::Html(h) => (200, vec![("Content-Type".into(), "text/html; charset=utf-8".into())], h.as_bytes().to_vec()),
        Reply::Raw(s, h, b) => (s, h, b),
    };
    headers.extend(cors_for(rq));
    if server::respond(conn, rq.http11, rq.keep_alive(), status, &headers, &body) {
        Next::Keep
    } else {
        Next::Close
    }
}

/// A long-lived stream leaves the pool for a thread of its own (at most WBS_HTTP_STREAMS at once, 503 beyond).
fn to_stream(conn: &mut Conn, rq: Req, run: fn(Req, TcpStream, Vec<u8>)) -> Next {
    let Some(slot) = StreamSlot::take() else {
        wbs_log::warn("http", &format!("{}: {} streams open, no room for another (503)", rq.url, server::max_streams()));
        return send(conn, &rq, Reply::Raw(503, vec![("Retry-After".into(), "2".into()), ("Connection".into(), "close".into())], Vec::new()));
    };
    let Ok(stream) = conn.stream.try_clone() else { return Next::Close };
    let rest = std::mem::take(&mut conn.buf);
    let spawned = std::thread::Builder::new().name("http-stream".into()).spawn(move || {
        let _slot = slot;
        run(rq, stream, rest);
    });
    if spawned.is_err() {
        return Next::Close;
    }
    Next::Gone
}

/// Python BaseHTTPRequestHandler.send_error(501) page for methods without a do_* handler.
fn unsupported(method: &str) -> Reply {
    let body = format!(
        "<!DOCTYPE HTML>\n<html lang=\"en\">\n    <head>\n        <meta charset=\"utf-8\">\n        \
         <title>Error response</title>\n    </head>\n    <body>\n        <h1>Error response</h1>\n        \
         <p>Error code: 501</p>\n        <p>Message: Unsupported method ('{method}').</p>\n        \
         <p>Error code explanation: 501 - Server does not support this operation.</p>\n    </body>\n</html>\n"
    );
    let body = if method == "HEAD" { Vec::new() } else { body.into_bytes() };
    Reply::Raw(501, vec![("Content-Type".into(), "text/html;charset=utf-8".into()), ("Connection".into(), "close".into())], body)
}

/// GET /api/ingest/<what> upgraded to a WebSocket: each binary message is one chunk, as POSTed.
fn ingest_socket(rq: Req, mut io: TcpStream, rest: Vec<u8>) {
    let (path, _) = split_target(&rq.url);
    let Some(key) = rq.header("Sec-WebSocket-Key").map(str::to_string) else {
        let _ = io.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
    let head = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
    if io.write_all(head.as_bytes()).and_then(|_| io.flush()).is_err() {
        return;
    }
    // the page may pause its audio: the socket waits (the pool's read timeout is not for it)
    let _ = io.set_read_timeout(None);
    let mut ws = tungstenite::WebSocket::from_partially_read(io, rest, tungstenite::protocol::Role::Server, None);
    wbs_log::info("http", &format!("{path}: the page sends over a WebSocket"));
    loop {
        demand::want();
        match ws.read() {
            Ok(tungstenite::Message::Binary(b)) => {
                if let Some(Err(e)) = wbs_plugin::route_post_bytes(&path, &b) {
                    wbs_log::error("http", &format!("{path} (WebSocket): {e}"));
                }
            }
            Ok(tungstenite::Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
        if shutdown_flag().load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
    }
}

/// GET /api/egress/<what> upgraded to a WebSocket the Tap sends on (the BROWSER rack's headphone monitor, XTM #83;
/// user, 2026-12-12: "web browser microphone and heahone monitor"): the owning plugin's messages, text and binary,
/// until the page closes it. What the page sends is read only to see it go.
fn egress_socket(rq: Req, mut io: TcpStream, rest: Vec<u8>) {
    let (path, query) = split_target(&rq.url);
    let Some(key) = rq.header("Sec-WebSocket-Key").map(str::to_string) else {
        let _ = io.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let mut src = match wbs_plugin::route_egress(&path, &query) {
        Some(Ok(src)) => src,
        Some(Err(e)) => {
            wbs_log::warn("http", &format!("{path}: {e}"));
            let _ = io.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
            return;
        }
        None => {
            let _ = io.write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
            return;
        }
    };
    let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
    let head = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
    if io.write_all(head.as_bytes()).and_then(|_| io.flush()).is_err() {
        return;
    }
    // a read waits 1 ms at most: the page's close is seen between messages, never holds one up
    let _ = io.set_read_timeout(Some(Duration::from_millis(1)));
    let _ = io.set_write_timeout(Some(Duration::from_secs(5)));
    let mut ws = tungstenite::WebSocket::from_partially_read(io, rest, tungstenite::protocol::Role::Server, None);
    wbs_log::info("http", &format!("{path}: the page listens over a WebSocket"));
    loop {
        demand::want();
        let sent = match src.next() {
            Some(wbs_plugin::EgressMsg::Binary(b)) => ws.send(tungstenite::Message::Binary(b.into())),
            Some(wbs_plugin::EgressMsg::Text(t)) => ws.send(tungstenite::Message::Text(t.into())),
            Some(wbs_plugin::EgressMsg::Idle) => ws.flush(),
            None => break,
        };
        if sent.is_err() {
            break;
        }
        match ws.read() {
            Ok(tungstenite::Message::Close(_)) => break,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => break,
            Ok(_) => {}
        }
        if shutdown_flag().load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
    }
    let _ = ws.close(None);
    let _ = ws.flush();
}

fn handle(conn: &mut Conn, rq: Req, _panel: Option<&'static str>) -> Next {
    let (path, query) = split_target(&rq.url);
    let method = rq.method.clone();
    let ip = rq.remote.map(|a| a.ip().to_string()).unwrap_or_default();
    let sent_origin = origin_of(&rq);
    let origin = sent_origin.clone().unwrap_or_default();
    wbs_log::client_request(&ip, &origin, &method, &path);
    // only Ward-Beck pages, scripts on this machine, and this machine's own names (crate::guard)
    let host = rq.header("Host").map(str::to_string);
    match crate::guard::check(&method, sent_origin.as_deref(), host.as_deref(), crate::guard::policy()) {
        crate::guard::Verdict::Allow(_) => {}
        crate::guard::Verdict::Preflight => return send(conn, &rq, Reply::Empty(204)),
        crate::guard::Verdict::Refuse(why) => {
            crate::guard::log_refusal(&why, &method, &path, &ip);
            return send(conn, &rq, Reply::Empty(403));
        }
    }
    // a page wants the Tap (wbs_common::demand): what it asks for runs, and keeps running ~20 s after (a page or a
    // site file is no want: the page's API calls and streams are)
    if path.starts_with("/api/") {
        demand::want();
    }
    if path == "/api/heartbeat" || rq.has_header("Sec-Fetch-Mode") {
        services::patchbay().client_checkin();
    }
    let result = match method.as_str() {
        "OPTIONS" => Ok(Reply::Empty(204)),
        "GET" => {
            if path == "/api/stream/meters" {
                return to_stream(conn, rq, stream_meters);
            }
            if path == "/api/stream/flow" {
                return to_stream(conn, rq, stream_flow);
            }
            // the page's audio as one WebSocket (binary messages, the same bytes a POST carries) instead of 25 POSTs a
            // second (user, 2026-12-09: a page of browser-tab 204s)
            if path.starts_with("/api/ingest/") && rq.header("Upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket")) {
                return to_stream(conn, rq, ingest_socket);
            }
            // a flow back to the page (the BROWSER rack's headphone monitor, XTM #83)
            if path.starts_with("/api/egress/") && rq.header("Upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket")) {
                return to_stream(conn, rq, egress_socket);
            }
            do_get(&path, &query)
        }
        "POST" => {
            // the profile is changed only from this machine (docs/INSTALL-PROFILES.md §2)
            if path == "/api/profile" && !is_loopback(rq.remote.map(|a| a.ip())) {
                wbs_log::warn("http", &format!("POST /api/profile from {ip} refused: only from this machine"));
                return send(conn, &rq, wbs_plugin::reply::json_error(403, "the profile is set only from this machine"));
            }
            if path == "/api/abandon" {
                send(conn, &rq, Reply::Empty(200));
                shutdown_flag().store(true, std::sync::atomic::Ordering::SeqCst);
                std::thread::spawn(shutdown_sequence);
                return Next::Close;
            }
            // audio from the page (the browser tab into the router, user, 2026-12-09: "i cant seem to route the browser
            // to the other modules"): a binary body, many a second, so neither read as text nor logged
            if path.starts_with("/api/ingest/") {
                let r = read_bytes(&rq).and_then(|b| wbs_plugin::route_post_bytes(&path, b).unwrap_or(Ok(Reply::Empty(404))));
                if let Err(e) = &r {
                    wbs_log::error("http", &format!("POST {path} from {ip} failed: {e}"));
                }
                return send(conn, &rq, r.unwrap_or(Reply::Empty(400)));
            }
            match read_body(&rq) {
                // the flow's wants change as views come and go: not a change to anything, not logged
                Ok(body) if path == "/api/stream/want" => want(&body),
                // a report, not a change (the pages' lamps as IS-07 tallies): its plugin says so (Plugin::quiet_post)
                Ok(body) if wbs_plugin::quiet_post(&path, &body) => do_post(&path, &body),
                Ok(body) => {
                    // Every POST changes something: always logged, with who asked.
                    wbs_log::info("http", &format!("POST {path} from {ip} {origin} {}", body.chars().take(160).collect::<String>()));
                    do_post(&path, &body)
                }
                Err(e) => Err(e),
            }
        }
        m => Ok(unsupported(m)),
    };
    match result {
        Ok(reply) => send(conn, &rq, reply),
        Err(e) => {
            wbs_log::error("http", &format!("{method} {path} from {ip} failed: {e}"));
            send(conn, &rq, Reply::Empty(500))
        }
    }
}

/// 127.0.0.1, ::1 or ::ffff:127.0.0.1 (no address: not loopback).
fn is_loopback(ip: Option<std::net::IpAddr>) -> bool {
    match ip {
        Some(std::net::IpAddr::V4(a)) => a.is_loopback(),
        Some(std::net::IpAddr::V6(a)) => a.is_loopback() || a.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
        None => false,
    }
}

/// A binary body (Content-Length, at most 4 MiB).
fn read_bytes(rq: &Req) -> Result<&[u8], String> {
    const MAX: usize = 4 << 20;
    if let Some(e) = &rq.body_err {
        return Err(e.clone());
    }
    if rq.body.len() > MAX {
        return Err(format!("{} bytes: at most {MAX}", rq.body.len()));
    }
    Ok(&rq.body)
}

/// Python: length = int(Content-Length or 0); body = rfile.read(length).decode() if length else "{}".
fn read_body(rq: &Req) -> Result<String, String> {
    if let Some(v) = rq.header("Content-Length") {
        py::parse_int(v)?;
    }
    if rq.body.is_empty() {
        return Ok("{}".into());
    }
    String::from_utf8(rq.body.clone()).map_err(|e| e.to_string())
}

/// The head of a Server-Sent Events stream (HTTP/1.0: the stream ends when the connection does).
fn sse_head(rq: &Req) -> String {
    let mut head = String::from("HTTP/1.0 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n");
    for (k, v) in cors_for(rq) {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    head
}

/// The 60 FPS Server-Sent Events (SSE) live metering stream.
fn stream_meters(rq: Req, mut w: TcpStream, _rest: Vec<u8>) {
    if w.write_all(sse_head(&rq).as_bytes()).and_then(|_| w.flush()).is_err() {
        return;
    }
    while !is_shutting_down() {
        demand::want();
        let (meters, (head_pos, seq), tai_ns, ntp) = {
            let _g = wbs_common::state_lock();
            (services::patchbay().meter_levels(), services::mxl().master_head(), current_tai_ns(), now_f64())
        };
        let mut m = Map::new();
        for (k, d) in [("left_db", -60.0), ("right_db", -60.0), ("left_vu", -42.0), ("right_vu", -42.0)] {
            m.insert(k.into(), meters.get(k).cloned().unwrap_or(json!(d)));
        }
        // the meter tap's 5.1 channels (L R C LFE Ls Rs), after the stereo keys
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
        let line = format!("data: {}\n\n", py::dumps(&Value::Object(m)));
        if w.write_all(line.as_bytes()).and_then(|_| w.flush()).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(16)); // ~60 FPS
    }
}

// ── the flow: one connection between a page and the TAP ──────────────────────────────────────────────────────────

/// What each open flow wants: its id → (the list's number, the GETs (path + query) it is fed, each with how often the
/// page asks for it in ms).
type Wants = std::collections::HashMap<String, (u64, Vec<(String, u64)>)>;
/// A want's pace: the flow answers a target no more often than the page asks for it (`every`, ms), at most ten times
/// a second and at least every 10 s. Without `every` (an older page): ten times a second, as before.
const EVERY_MIN_MS: u64 = 100;
const EVERY_MAX_MS: u64 = 10_000;
fn wants() -> &'static std::sync::Mutex<Wants> {
    static W: std::sync::OnceLock<std::sync::Mutex<Wants>> = std::sync::OnceLock::new();
    W.get_or_init(Default::default)
}

/// POST /api/stream/want {id, want: [target…], every?: {target: ms}}: what flow `id` is fed from now on (user,
/// 2026-12-07: "instead of a request getting an answer it just adds that request to the data flow"), each target no
/// more often than the page asks for it (2026-12-11 HAR: 436 MB in 63 s, every big answer sent 3-10 times a second
/// to views that read it every 1.5 s).
fn want(body: &str) -> RouteResult {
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
    // the newest list wins, whatever order the POSTs land in (n counts up on the page)
    let n = v["n"].as_u64().unwrap_or(0);
    let mut w = wants().lock().unwrap_or_else(|e| e.into_inner());
    match w.get_mut(&id) {
        None => return Ok(wbs_plugin::reply::json_error(404, "no such flow (open /api/stream/flow?id= first)")),
        Some(e) if n == 0 || n >= e.0 => *e = (n, list),
        Some(_) => {}
    }
    Ok(Reply::Empty(204))
}

/// GET /api/stream/flow?id=<id>[&raw=1]: one Server-Sent Events stream carrying every GET the page wants (POST
/// /api/stream/want). Each wanted GET is answered here, inside the TAP, at its own pace (`every`, at most ten times a
/// second), and sent only when its answer changed: {p: target, s: status, t: content type, b: body}. With raw=1 the
/// event is that head without b on its first data line and the body itself on the lines after, so the page parses
/// only the head and a 600 kB answer is not escaped into a string and parsed twice. A comment every 5 s keeps the
/// line open; when the page goes the flow ends and its wants with it.
fn stream_flow(rq: Req, mut w: TcpStream, _rest: Vec<u8>) {
    let (_, query) = split_target(&rq.url);
    let id: String = query.split('&').find_map(|kv| kv.strip_prefix("id=")).map(wbs_plugin::reply::unquote_plus).unwrap_or_default();
    let raw = query.split('&').any(|kv| kv == "raw=1");
    if id.is_empty() || id.len() > 64 {
        let _ = w.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
    }
    wants().lock().unwrap_or_else(|e| e.into_inner()).entry(id.clone()).or_default();
    let head = sse_head(&rq);
    let mut last: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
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
            let (p, q) = split_target(t);
            let (s, ty, b) = match do_get(&p, &q) {
                Ok(Reply::Empty(s)) => (s, String::new(), Vec::new()),
                Ok(Reply::Json(s, b)) => (s, "application/json".to_string(), b),
                Ok(Reply::Html(h)) => (200, "text/html; charset=utf-8".to_string(), h.as_bytes().to_vec()),
                Ok(Reply::Raw(s, h, b)) => (s, h.iter().find(|(k, _)| k.eq_ignore_ascii_case("Content-Type")).map(|(_, v)| v.clone()).unwrap_or_default(), b),
                Err(e) => (500, "text/plain".to_string(), e.into_bytes()),
            };
            let mut key = s.to_be_bytes().to_vec();
            key.extend_from_slice(&b);
            if last.get(t) == Some(&key) {
                continue;
            }
            last.insert(t.clone(), key);
            if raw {
                out.push_str(&flow_event_raw(t, s, &ty, &b));
            } else {
                out.push_str(&format!("data: {}\n\n", py::dumps(&json!({"p": t, "s": s, "t": ty, "b": String::from_utf8_lossy(&b)}))));
            }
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

/// One raw flow event: the head {p, s, t} on the first data line, the body on the lines after (SSE joins them with
/// '\n', so the page splits at the first one). A '\r' would end an SSE line: each line's own is dropped.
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

fn shutdown_sequence() {
    std::thread::sleep(Duration::from_millis(150));
    services::patchbay().abandon_ship();
    std::process::exit(0);
}

/// GET: the Tap page at /tap (always) and at / when there is no site; with a site, / and every path no plugin owns is
/// the site (offline, from disk); /api/… is the plugins'.
fn do_get(path: &str, query: &str) -> RouteResult {
    if path == "/tap" || path == "/tap.html" {
        return Ok(Reply::Html(TAP_HTML));
    }
    let site = site_dir();
    if path == "/" {
        return Ok(match site {
            Some(dir) => site_file(dir, path),
            None => Reply::Html(TAP_HTML),
        });
    }
    if let Some(r) = wbs_plugin::route_get(path, query) {
        return r;
    }
    match site {
        Some(dir) if !path.starts_with("/api/") => Ok(site_file(dir, path)),
        _ => Ok(Reply::Empty(404)),
    }
}

fn do_post(path: &str, body: &str) -> RouteResult {
    wbs_plugin::route_post(path, body).unwrap_or(Ok(Reply::Empty(404)))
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

    fn served(dir: &std::path::Path, path: &str) -> (u16, String, String, Vec<u8>) {
        match site_file(dir, path) {
            Reply::Raw(s, h, b) => {
                let get = |k: &str| h.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
                (s, get("Content-Type"), get("Cache-Control"), b)
            }
            Reply::Empty(s) => (s, String::new(), String::new(), Vec::new()),
            _ => panic!("site_file answers Raw or Empty"),
        }
    }

    #[test]
    fn site_is_served_offline_with_cache_headers() {
        let d = std::env::temp_dir().join(format!("wbs-http-site-{}", std::process::id()));
        std::fs::create_dir_all(d.join("assets")).unwrap();
        std::fs::write(d.join("index.html"), "<div id=\"app\"></div>").unwrap();
        std::fs::write(d.join("assets/a-123.js"), "export {}").unwrap();
        std::fs::write(d.join("sw.js"), "self").unwrap();
        for p in ["/", "/fr-CA", "/routing", "/fr-CA/"] {
            let (s, ct, cc, b) = served(&d, p);
            assert_eq!((s, ct.as_str(), cc.as_str()), (200, "text/html; charset=utf-8", "no-cache"), "{p}");
            assert_eq!(b, b"<div id=\"app\"></div>", "{p}");
        }
        // "/#routing": the browser never sends the fragment, and split_target drops it
        assert_eq!(split_target("/#routing").0, "/");
        for p in ["/assets/a-123.js", "/fr-CA/assets/a-123.js"] {
            let (s, ct, cc, _) = served(&d, p);
            assert_eq!((s, ct.as_str(), cc.as_str()), (200, "text/javascript; charset=utf-8", "public, max-age=31536000, immutable"), "{p}");
        }
        assert_eq!(served(&d, "/sw.js").2, "no-cache");
        assert_eq!(served(&d, "/assets/x.js").0, 404, "a missing file with an extension is missing, not the page");
        assert_eq!(served(&d, "/../etc/passwd").0, 404);
        assert_eq!(served(&d, "/fr-CA/nothing.css").0, 404);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn locales() {
        for l in ["fr-CA", "en", "zh-Hans", "es-419"] {
            assert!(is_locale(l), "{l}");
        }
        for l in ["assets", "API", "f", "routing"] {
            assert!(!is_locale(l), "{l}");
        }
    }

    #[test]
    fn tap_page_at_tap() {
        assert!(matches!(do_get("/tap", ""), Ok(Reply::Html(h)) if h.contains("api/stream/meters")));
        assert!(matches!(do_get("/tap.html", ""), Ok(Reply::Html(_))));
    }

    #[test]
    fn profile_posts_only_from_loopback() {
        assert!(is_loopback(Some("127.0.0.1".parse().unwrap())));
        assert!(is_loopback(Some("::1".parse().unwrap())));
        assert!(is_loopback(Some("::ffff:127.0.0.1".parse().unwrap())));
        assert!(!is_loopback(Some("192.168.1.20".parse().unwrap())));
        assert!(!is_loopback(None));
    }

    #[test]
    fn targets() {
        assert_eq!(split_target("/api/mxl/rings?bins=60"), ("/api/mxl/rings".into(), "bins=60".into()));
        assert_eq!(split_target("/"), ("/".into(), "".into()));
        assert_eq!(split_target("http://h:1/x?y=1"), ("/x".into(), "y=1".into()));
    }

    #[test]
    fn html_checks() {
        assert!(TAP_HTML.len() > 500);
        assert!(TAP_HTML.contains("api/stream/meters"));
    }
}
