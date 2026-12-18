// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The routes of the HTTP API and UI on :8467 (the port of WBSHandler in ward-beck-audio-tab.py).
//!
//! Why a separate file: this file decides what each request gets. The socket transport is in server.rs, the site
//! files in site.rs, the panel sockets in panels.rs, the WebSockets in sockets.rs and the SSE streams in stream.rs.
//! main.rs calls `bind`, `serve` and `serve_panels`.
//!
//! The host owns only the transport: the front page, the SSE meter stream and the shutdown. Each other route belongs
//! to a plugged-in application (wbs_plugin::route_get / route_post).
//!
//! - The transport is crate::server: a fixed pool of workers. The long-lived streams (the SSE meters and flow, the
//!   ingest WebSocket) have their own threads, with a limit. When the limit is full, the answer is 503 (XTM #27).
//! - Each request, and each tick of an open stream, is a want (wbs_common::demand, XTM #36). The Tap works only
//!   while something needs it.
//! - The JSON bodies have the format of Python's json.dumps.
//! - A route that stops with an error in the Python (bad JSON body, int("abc"), ...) answers 500 with no body. It
//!   does not drop the socket.

use std::net::{TcpListener, TcpStream};
use std::time::Duration;

use crate::server::{self, Conn, Next, Req, StreamSlot};
use crate::site::{site_dir, site_file};
use crate::sockets::{egress_socket, ingest_socket};
use crate::stream::{stats as stream_stats, stream_flow, stream_meters, want};
use wbs_common::demand;

use wbs_common::{port, shutdown_flag};
use wbs_plugin::services;
use wbs_pyshim as py;

pub use crate::panels::serve_panels;
pub use wbs_plugin::{Reply, RouteResult};

/// The Tap page (crate::tap_page: the XTM's rack or the built-in page). Why: /tap always serves it, and / serves it
/// when there is no site.
pub use crate::tap_page::TAP_HTML;

/// Gives the Origin header of the request, if it has one. Why: the guard and the CORS headers use it.
fn origin_of(rq: &Req) -> Option<String> {
    rq.header("Origin").map(str::to_string)
}

/// Gives the CORS headers for the response to `rq`: its own origin when it is a Ward-Beck page (crate::guard), never
/// `*`. Else only `Vary: Origin`.
///
/// Why: each answer of the Tap, the streams included, gets the same CORS headers.
pub fn cors_for(rq: &Req) -> Vec<(String, String)> {
    let o = origin_of(rq).filter(|o| wbs_common::guard::origin_allowed(o, wbs_common::guard::policy()));
    wbs_common::guard::cors_headers(o.as_deref())
}

/// Binds WBS_BIND:PORT (default 127.0.0.1, loopback only).
///
/// Why: main.rs binds before the applications start, so the port answers first. A container on a bridge network
/// sets WBS_BIND=0.0.0.0 and publishes the port as 127.0.0.1:8467:8467. The Local-only profile always uses
/// 127.0.0.1.
pub fn bind() -> Result<TcpListener, String> {
    // A supervisor that a rolling upgrade ran again keeps its listening socket (roll.rs): the port never closes.
    #[cfg(unix)]
    if let Some(fd) = std::env::var("WBS_LISTEN_FD").ok().and_then(|f| f.parse::<i32>().ok()) {
        std::env::remove_var("WBS_LISTEN_FD");
        use std::os::unix::io::FromRawFd;
        // SAFETY: the old image of this process handed this fd over (a listening TCP socket, close-on-exec off).
        let l = unsafe { TcpListener::from_raw_fd(fd) };
        if l.local_addr().is_ok() {
            crate::racks::roll::keep_listener(fd);
            return Ok(l);
        }
    }
    let host = bind_host();
    let l = TcpListener::bind((host.as_str(), port())).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        crate::racks::roll::keep_listener(l.as_raw_fd());
    }
    Ok(l)
}

/// Gives the address to bind: WBS_BIND, else 127.0.0.1. It is always 127.0.0.1 when the profile is loopback only.
/// Why: the Tap port and the panel sockets bind to the same address.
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

/// Serves the Tap port with the worker pool (crate::server) until the Tap stops. Why: main.rs calls it last.
pub fn serve(listener: TcpListener) {
    server::accept(listener, handle, None);
}

/// Splits a request target into (path, query), as urllib.parse.urlparse does.
/// Why: the routes match the path. An absolute URL and a fragment give the same path.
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

/// Writes `reply` with the CORS headers. Gives Keep when the connection can carry another request.
/// Why: each route answers through it.
pub(crate) fn send(conn: &mut Conn, rq: &Req, reply: Reply) -> Next {
    let (status, mut headers, mut body) = reply_parts(reply);
    // A rack answers only the supervisor, which adds its own CORS headers (crate::racks) and gzips for the page.
    if crate::racks::rack().is_none() {
        headers.extend(cors_for(rq));
        gzip_json(rq, &mut headers, &mut body);
    }
    if server::respond(conn, rq.http11, rq.keep_alive(), status, &headers, &body) {
        Next::Keep
    } else {
        Next::Close
    }
}

/// The smallest JSON body that `gzip_json` compresses. Why: below it the gzip header costs more than it saves.
const GZIP_FROM: usize = 1024;

/// Tells if the client takes gzip (Accept-Encoding lists `gzip` or `*`, without `q=0`). Why: `gzip_json`.
fn accepts_gzip(rq: &Req) -> bool {
    rq.header("Accept-Encoding").is_some_and(|a| {
        a.split(',').any(|part| {
            let mut it = part.split(';').map(str::trim);
            let coding = it.next().unwrap_or("");
            let q0 = it.any(|p| p.strip_prefix("q=").and_then(|q| q.trim().parse::<f32>().ok()) == Some(0.0));
            (coding.eq_ignore_ascii_case("gzip") || coding == "*") && !q0
        })
    })
}

/// Gzips a JSON body of GZIP_FROM bytes or more when the client asks for it (Content-Encoding: gzip, Vary:
/// Accept-Encoding). Not a body that has its own Content-Encoding, and never a stream: the SSE and WebSocket routes
/// do not answer through `send`.
///
/// Why: GET /api/status was 853,736 B as sent, 51,837 B gzipped, and the Tap page polls it every 4 s (Tap #80).
fn gzip_json(rq: &Req, headers: &mut Vec<(String, String)>, body: &mut Vec<u8>) {
    let has = |h: &[(String, String)], name: &str| h.iter().any(|(k, _)| k.eq_ignore_ascii_case(name));
    let json = headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("Content-Type") && v.trim_start().starts_with("application/json"));
    if !json || body.len() < GZIP_FROM || has(headers, "Content-Encoding") || !accepts_gzip(rq) {
        return;
    }
    use std::io::Write;
    let mut z = flate2::write::GzEncoder::new(Vec::with_capacity(body.len() / 8), flate2::Compression::default());
    let Ok(packed) = z.write_all(body).and_then(|_| z.finish()) else { return };
    *body = packed;
    headers.push(("Content-Encoding".into(), "gzip".into()));
    match headers.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("Vary")) {
        Some((_, v)) => v.push_str(", Accept-Encoding"),
        None => headers.push(("Vary".into(), "Accept-Encoding".into())),
    }
}

/// Gives the status, headers and body of a reply. Why: `send` writes them; a rack (crate::racks::child) writes them
/// without CORS.
pub(crate) fn reply_parts(reply: Reply) -> (u16, Vec<(String, String)>, Vec<u8>) {
    match reply {
        Reply::Empty(s) => (s, vec![], Vec::new()),
        Reply::Json(s, b) => (s, vec![("Content-Type".into(), "application/json".into())], b),
        Reply::Html(h) => (200, vec![("Content-Type".into(), "text/html; charset=utf-8".into())], h.as_bytes().to_vec()),
        Reply::Raw(s, h, b) => (s, h, b),
    }
}

/// Moves a long-lived stream from the pool to its own thread (max. WBS_HTTP_STREAMS at a time, then 503).
/// Why: a stream must not hold a worker of the pool.
fn to_stream(conn: &mut Conn, rq: Req, run: fn(Req, TcpStream, Vec<u8>)) -> Next {
    let Some(slot) = StreamSlot::take() else {
        wbs_log::warn("http", &format!("{}: {} streams open, no room for another (503)", rq.url, server::max_streams()));
        return send(conn, &rq, Reply::Raw(503, vec![("Retry-After".into(), "2".into()), ("Connection".into(), "close".into())], Vec::new()));
    };
    let Ok(stream) = conn.stream.try_clone() else { return Next::Close };
    let rest = std::mem::take(&mut conn.buf);
    // The page that holds the stream, for the CM444 list (crate::pages, XTM.WBSps.ca#102).
    let page = crate::pages::open(&rq);
    let spawned = std::thread::Builder::new().name("http-stream".into()).spawn(move || {
        let _slot = slot;
        let _page = page;
        run(rq, stream, rest);
    });
    if spawned.is_err() {
        return Next::Close;
    }
    Next::Gone
}

/// Gives the page of Python's BaseHTTPRequestHandler.send_error(501), for a method without a do_* handler.
/// Why: the answers stay the same as the Python Tap.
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

/// Serves one request on the Tap port (or a panel's /api/…): the guard, the demand, then the GET or POST route.
///
/// Why: this is the serve function of the Tap port. panels.rs also calls it for the API.
pub(crate) fn handle(conn: &mut Conn, rq: Req, _panel: Option<&'static str>) -> Next {
    let mut rq = rq;
    let (path, query) = split_target(&rq.url);
    // One process per rack (crate::racks): a rack answers only the supervisor (the shared secret), and takes the
    // page's address from it. /__rack/ is the processes' own API; without the secret it is not there.
    let rack = crate::racks::rack().is_some();
    if rack {
        if !crate::racks::trusted(&rq) {
            return send(conn, &rq, Reply::Empty(403));
        }
        if path.starts_with("/__rack/") {
            return crate::racks::child::internal(conn, rq, &path, &query);
        }
        if let Some(a) = rq.header(crate::racks::REMOTE).and_then(|a| a.parse().ok()) {
            rq.remote = Some(a);
        }
    } else if path.starts_with("/__rack/") {
        if crate::racks::is_supervisor() {
            return crate::racks::forward::internal(conn, rq, &path, &query);
        }
        return send(conn, &rq, Reply::Empty(404));
    }
    let method = rq.method.clone();
    let ip = rq.remote.map(|a| a.ip().to_string()).unwrap_or_default();
    let sent_origin = origin_of(&rq);
    let origin = sent_origin.clone().unwrap_or_default();
    // The supervisor already logged and guarded a request that it forwards to a rack.
    if !rack {
        wbs_log::client_request(&ip, &origin, &method, &path);
        // Only Ward-Beck pages, scripts on this machine, and the names of this machine (crate::guard).
        let host = rq.header("Host").map(str::to_string);
        match wbs_common::guard::check(&method, sent_origin.as_deref(), host.as_deref(), wbs_common::guard::policy()) {
            wbs_common::guard::Verdict::Allow(_) => {}
            wbs_common::guard::Verdict::Preflight => return send(conn, &rq, Reply::Empty(204)),
            wbs_common::guard::Verdict::Refuse(why) => {
                wbs_common::guard::log_refusal(&why, &method, &path, &ip);
                return send(conn, &rq, Reply::Empty(403));
            }
        }
    }
    // A page needs the Tap (wbs_common::demand). The work that it asks for runs, and runs approx. 20 s after.
    // A page or a site file is not a want. The API calls and the streams of the page are wants.
    let checkin = path == "/api/heartbeat" || rq.has_header("Sec-Fetch-Mode");
    if path.starts_with("/api/") {
        demand::want();
        if crate::racks::is_supervisor() {
            crate::racks::forward::mark_want(checkin);
        }
    }
    if checkin {
        services::patchbay().client_checkin();
    }
    let result = match method.as_str() {
        "OPTIONS" => Ok(Reply::Empty(204)),
        "GET" => {
            // The processes of the Tap, their CPU and memory (crate::racks).
            if path == "/api/processes" {
                return send(conn, &rq, wbs_plugin::json_reply(&crate::racks::forward::processes()));
            }
            if crate::racks::is_supervisor() {
                // The meters come from the rack of the patchbay; the page's audio sockets from the rack that owns them.
                if path == "/api/stream/meters" {
                    return crate::racks::forward::tunnel(conn, rq, crate::racks::table::service_owner("patchbay"));
                }
                let upgrade = rq.header("Upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket"));
                if upgrade && (path.starts_with("/api/ingest/") || path.starts_with("/api/egress/")) {
                    let owner = crate::racks::table::ranked(&path).first().copied().unwrap_or(crate::racks::plan::MASTER);
                    return crate::racks::forward::tunnel(conn, rq, owner);
                }
            }
            if path == "/api/stream/meters" {
                return to_stream(conn, rq, stream_meters);
            }
            if path == "/api/stream/flow" {
                return to_stream(conn, rq, stream_flow);
            }
            // The audio of the page as one WebSocket (binary messages, the same bytes as a POST), not 25 POSTs each
            // second (user, 2026-12-09: a page of browser-tab 204s).
            if path.starts_with("/api/ingest/") && rq.header("Upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket")) {
                return to_stream(conn, rq, ingest_socket);
            }
            // A flow back to the page (the headphone monitor of the BROWSER rack, XTM #83).
            if path.starts_with("/api/egress/") && rq.header("Upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket")) {
                return to_stream(conn, rq, egress_socket);
            }
            // The bytes/s of each target of the flows (XTM #42): what fills them.
            if path == "/api/stream/stats" {
                Ok(wbs_plugin::json_reply(&stream_stats()))
            } else {
                do_get(&path, &query)
            }
        }
        "POST" => {
            // Only this machine can change the profile (docs/INSTALL-PROFILES.md §2) or update the site (Tap #16).
            if LOOPBACK_POSTS.contains(&path.as_str()) && !is_loopback(rq.remote.map(|a| a.ip())) {
                wbs_log::warn("http", &format!("POST {path} from {ip} refused: only from this machine"));
                return send(conn, &rq, wbs_plugin::reply::json_error(403, "only this machine can do this"));
            }
            // A rolling upgrade: the supervisor of a split Tap replaces its processes one at a time (racks/roll.rs).
            if path == "/api/processes/upgrade" {
                if !crate::racks::is_supervisor() {
                    return send(conn, &rq, wbs_plugin::reply::json_error(409, "the Tap runs as one process: restart it"));
                }
                let started = crate::racks::roll::request("POST /api/processes/upgrade");
                return send(conn, &rq, wbs_plugin::json_reply(&serde_json::json!({"started": started, "roll": crate::racks::roll::json()})));
            }
            if path == "/api/abandon" {
                // Who asked: an ABANDON stops the Tap for good, so the journal must name the page that sent it (Tap #40).
                let h = |n: &str| rq.header(n).unwrap_or("-").to_string();
                wbs_log::warn(
                    "stop",
                    &format!(
                        "POST /api/abandon from {ip} (User-Agent {}, Origin {}, Referer {}): stopping, exit {EXIT_ABANDON}",
                        h("user-agent"),
                        h("origin"),
                        h("referer")
                    ),
                );
                send(conn, &rq, Reply::Empty(200));
                shutdown_flag().store(true, std::sync::atomic::Ordering::SeqCst);
                wbs_common::spawn_named("shutdown", shutdown_sequence);
                return Next::Close;
            }
            // The supervisor keeps the wants of its flows; each other POST goes to the rack that owns it (crate::racks).
            if crate::racks::is_supervisor() && path != "/api/stream/want" {
                if let Some(e) = &rq.body_err {
                    wbs_log::error("http", &format!("POST {path} from {ip} failed: {e}"));
                    return send(conn, &rq, Reply::Empty(400));
                }
                let body = std::mem::take(&mut rq.body);
                let r = crate::racks::forward::page(&rq, &path, &query, &body);
                return send(conn, &rq, r.unwrap_or(Reply::Empty(404)));
            }
            // Audio from the page: the browser tab into the router (user, 2026-12-09: "i cant seem to route the browser
            // to the other modules"). The body is binary and comes many times each second. Thus the Tap does not
            // read it as text and does not log it.
            if path.starts_with("/api/ingest/") {
                let r = read_bytes(&rq).and_then(|b| {
                    if rack {
                        crate::racks::child::local_post_bytes(&path, b).unwrap_or_else(|| Ok(crate::racks::child::unrouted()))
                    } else {
                        wbs_plugin::route_post_bytes(&path, b).unwrap_or(Ok(Reply::Empty(404)))
                    }
                });
                if let Err(e) = &r {
                    wbs_log::error("http", &format!("POST {path} from {ip} failed: {e}"));
                }
                return send(conn, &rq, r.unwrap_or(Reply::Empty(400)));
            }
            match read_body(&rq) {
                // The wants of a flow change when views open and close. This changes no setting, so the Tap does not log it.
                Ok(body) if path == "/api/stream/want" => want(&body),
                // A report, not a change (the lamps of the pages as IS-07 tallies). Its plugin tells this (Plugin::quiet_post).
                Ok(body) if wbs_plugin::quiet_post(&path, &body) => do_post(&path, &body, &rq),
                Ok(body) => {
                    // Each POST changes something. The Tap always logs it, with the caller.
                    wbs_log::info("http", &format!("POST {path} from {ip} {origin} {}", body.chars().take(160).collect::<String>()));
                    do_post(&path, &body, &rq)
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

/// The POST routes that only this machine can call: the profile, and the site self-update (Tap #16).
/// Why: a page on another machine must not change the profile or swap the site.
const LOOPBACK_POSTS: [&str; 3] = ["/api/profile", "/api/site/update", "/api/processes/upgrade"];

/// Tells if `ip` is 127.0.0.1, ::1 or ::ffff:127.0.0.1. No address is not loopback.
/// Why: only this machine can POST /api/profile.
fn is_loopback(ip: Option<std::net::IpAddr>) -> bool {
    match ip {
        Some(std::net::IpAddr::V4(a)) => a.is_loopback(),
        Some(std::net::IpAddr::V6(a)) => a.is_loopback() || a.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
        None => false,
    }
}

/// Gives a binary body (Content-Length, max. 4 MiB). Why: the audio of a page comes as POST /api/ingest/<what>.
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

/// Gives the body as text, as Python did: length = int(Content-Length or 0); body = rfile.read(length).decode() if
/// length else "{}". Why: the plugin routes take the POST body as JSON text.
fn read_body(rq: &Req) -> Result<String, String> {
    if let Some(v) = rq.header("Content-Length") {
        py::parse_int(v)?;
    }
    if rq.body.is_empty() {
        return Ok("{}".into());
    }
    String::from_utf8(rq.body.clone()).map_err(|e| e.to_string())
}

/// The exit code of an ABANDON (POST /api/abandon). Why: the systemd unit restarts the Tap on every exit
/// (Restart=always) except this one (RestartPreventExitStatus=75), so a deliberate ABANDON stays stopped (Tap #40).
pub const EXIT_ABANDON: i32 = 75;

/// Removes the WBS sinks and routes (the supervisor: stops each rack, which removes its own), then exits
/// EXIT_ABANDON, 150 ms after POST /api/abandon. Why: the 200 answer must reach the page before the Tap stops.
fn shutdown_sequence() {
    std::thread::sleep(Duration::from_millis(150));
    if crate::racks::is_supervisor() {
        crate::racks::supervisor::stop_all();
    }
    services::patchbay().abandon_ship();
    quit(EXIT_ABANDON);
}

/// Ends this process with `code` at once, without the exit handlers of the libraries on Windows.
///
/// Why: ExitProcess first ends all other threads, then calls each DLL. A thread that held a lock (the loader's, the
/// heap's, WASAPI's) holds it for ever, and the process hangs: an ABANDON while the Tap still started left it there,
/// with port 8467 gone (install-roundtrip, 2026-12-17). All that the Tap must put back is put back before this call.
pub fn quit(code: i32) -> ! {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
            fn TerminateProcess(process: *mut std::ffi::c_void, code: u32) -> i32;
        }
        // Safety: the handle of GetCurrentProcess is always valid and is not closed; nothing runs after the call.
        unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
    }
    std::process::exit(code)
}

/// Answers a GET. The Tap page is at /tap (always) and at / when there is no site. With a site, / and each path
/// that no plugin owns is the site (offline, from disk). /api/… belongs to the plugins.
///
/// Why: handle calls it for each GET, and stream.rs calls it for each want of a flow.
pub(crate) fn do_get(path: &str, query: &str) -> RouteResult {
    // GET /api/computer also lists the pages connected to this process (crate::pages, XTM.WBSps.ca#102).
    crate::pages::with_pages(path, route_get(path, query))
}

/// Gives the answer of a GET: the Tap page, the site, a plugin's route or a rack's. Why: `do_get` calls it.
fn route_get(path: &str, query: &str) -> RouteResult {
    if path == "/tap" || path == "/tap.html" {
        return Ok(Reply::Html(TAP_HTML));
    }
    let site = site_dir();
    if path == "/" {
        return Ok(match site {
            Some(dir) => site_file(&dir, path),
            None => Reply::Html(TAP_HTML),
        });
    }
    // A rack answers with its own plugins only; the supervisor asks the racks (crate::racks).
    if crate::racks::rack().is_some() {
        return crate::racks::child::local_get(path, query).unwrap_or_else(|| Ok(crate::racks::child::unrouted()));
    }
    if crate::racks::is_supervisor() {
        // With a site, a path outside /api/ is asked only of the racks that claim it (a site file is not probed).
        let probe = path.starts_with("/api/") || site.is_none();
        if let Some(r) = crate::racks::forward::get(path, query, probe) {
            return Ok(r);
        }
    } else if let Some(r) = wbs_plugin::route_get(path, query) {
        return r;
    }
    match site {
        Some(dir) if !path.starts_with("/api/") => Ok(site_file(&dir, path)),
        _ => Ok(Reply::Empty(404)),
    }
}

/// Answers a POST through the plugin that owns `path`, else 404, as the client of `rq` (client_of).
/// Why: the host has no POST routes of its own, and the change log (REWINDLE) tags each change with its client.
fn do_post(path: &str, body: &str, rq: &Req) -> RouteResult {
    let who = wbs_plugin::rewindle::Who::named(client_of(rq));
    if crate::racks::rack().is_some() {
        return wbs_plugin::rewindle::as_client(who, || crate::racks::child::local_post(path, body).unwrap_or_else(|| Ok(crate::racks::child::unrouted())));
    }
    wbs_plugin::rewindle::as_client(who, || wbs_plugin::route_post(path, body).unwrap_or(Ok(Reply::Empty(404))))
}

/// Gives the client of a request: its X-WBS-Client header (the XTM window, max. 64 characters), else the peer address.
/// Why: the change log says who made each change, and Ctrl+Z undoes only this client's changes.
fn client_of(rq: &Req) -> String {
    match rq.header("X-WBS-Client").map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => h.chars().filter(|c| !c.is_control()).take(64).collect(),
        None => rq.remote.map(|a| a.ip().to_string()).unwrap_or_else(|| "tap".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_page_at_tap() {
        assert!(matches!(do_get("/tap", ""), Ok(Reply::Html(h)) if h.contains("api/stream/")));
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

    /// A big JSON answer is gzipped when asked, and only then; a small one, another type or `q=0` stays as it is
    /// (Tap #80).
    #[test]
    fn gzips_big_json_when_asked() {
        use std::io::Read;
        let rq = |ae: Option<&str>| Req {
            method: "GET".into(),
            url: "/api/status".into(),
            http11: true,
            headers: ae.map(|a| vec![("Accept-Encoding".to_string(), a.to_string())]).unwrap_or_default(),
            remote: None,
            body: Vec::new(),
            body_err: None,
        };
        let big = serde_json::to_vec(&serde_json::json!({"flows": vec!["a flow id"; 2000]})).unwrap();
        let run = |r: &Req, ct: &str, b: &[u8]| {
            let (mut h, mut body) = (vec![("Content-Type".to_string(), ct.to_string()), ("Vary".to_string(), "Origin".to_string())], b.to_vec());
            gzip_json(r, &mut h, &mut body);
            (h, body)
        };
        let (h, body) = run(&rq(Some("gzip, deflate, br")), "application/json", &big);
        assert!(h.iter().any(|(k, v)| k == "Content-Encoding" && v == "gzip") && body.len() < big.len() / 10, "{h:?}");
        assert!(h.iter().any(|(k, v)| k == "Vary" && v == "Origin, Accept-Encoding"), "{h:?}");
        let mut back = Vec::new();
        flate2::read::GzDecoder::new(body.as_slice()).read_to_end(&mut back).unwrap();
        assert_eq!(back, big);
        for (ae, ct, b) in [(None, "application/json", &big[..]), (Some("gzip;q=0, br"), "application/json", &big[..]), (Some("gzip"), "text/html", &big[..]), (Some("gzip"), "application/json", &b"{}"[..])] {
            let (h, body) = run(&rq(ae), ct, b);
            assert!(!h.iter().any(|(k, _)| k == "Content-Encoding") && body == b, "{ae:?} {ct}");
        }
    }

    #[test]
    fn html_checks() {
        assert!(TAP_HTML.len() > 500);
        assert!(TAP_HTML.contains("api/stream/"));
    }
}
