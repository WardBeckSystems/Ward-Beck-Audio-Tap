// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The routes of the HTTP (HyperText Transfer Protocol) API (Application Programming Interface) and UI (User Interface) on :8467 (the port of WBSHandler in ward-beck-audio-tab.py).
//!
//! Why a separate file: this file decides what each request gets. The socket transport is in server.rs, the site
//! files in site.rs, the panel sockets in panels.rs, the WebSockets in sockets.rs and the SSE (Server-Sent Events) streams in stream.rs.
//! main.rs calls `bind`, `serve` and `serve_panels`.
//!
//! The host owns only the transport: the front page, the SSE meter stream and the shutdown. Each other route belongs
//! to a plugged-in application (wbs_plugin::route_get / route_post).
//!
//! - The transport is crate::server: a fixed pool of workers. The long-lived streams (the SSE meters and flow, the
//!   ingest WebSocket) have their own threads, with a limit. When the limit is full, the answer is 503 (XTM (Ward-Beck XTM console) #27).
//! - Each request, and each tick of an open stream, is a want (wbs_common::demand, XTM #36). The Tap works only
//!   while something needs it.
//! - The JSON (JavaScript Object Notation) bodies have the format of Python's json.dumps.
//! - A route that stops with an error in the Python (a bad JSON body, a Content-Length that is not a whole number, and so on) answers 500 with no body. It
//!   does not drop the socket.

use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use crate::confirm;
use crate::server::{self, Connection, Next, Request, StreamSlot};
use crate::site::{site_folder, site_file};
use crate::sockets::{egress_socket, ingest_socket};
use crate::stream::{stats as stream_stats, stream_flow, stream_meters, want};
use wbs_common::demand;
use wbs_common::guard::is_loopback;

use wbs_common::{port, shutdown_flag};
use wbs_plugin::services;

pub use crate::panels::serve_panels;
pub use wbs_plugin::{Reply, RouteResult};

/// The Tap page (crate::tap_page: the XTM's rack or the built-in page). Why: /tap always serves it, and / serves it
/// when there is no site.
pub use crate::tap_page::TAP_HTML;

/// Gives the Origin header of the request, if it has one. Why: the guard and the CORS (Cross-Origin Resource Sharing) headers use it.
fn origin_of(request: &Request) -> Option<String> {
    request.header("Origin").map(str::to_string)
}

/// Gives the CORS headers for the response to `request`: its own origin when it is a Ward-Beck page (crate::guard), never
/// `*`. Else only `Vary: Origin`.
///
/// Why: each answer of the Tap, the streams included, gets the same CORS headers.
pub fn cors_for(request: &Request) -> Vec<(String, String)> {
    let allowed_origin = origin_of(request).filter(|origin| wbs_common::guard::origin_allowed(origin, wbs_common::guard::policy()));
    wbs_common::guard::cors_headers(allowed_origin.as_deref())
}

/// Binds WBS_BIND:PORT (default 127.0.0.1, loopback only).
///
/// Why: main.rs binds before the applications start, so the port answers first. A container on a bridge network
/// sets WBS_BIND=0.0.0.0 and publishes the port as 127.0.0.1:8467:8467. The Local-only profile always uses
/// 127.0.0.1. A caller from another address needs WBS_API_TOKEN (`refuse_peer`).
pub fn bind() -> Result<TcpListener, String> {
    // A supervisor that a rolling upgrade ran again keeps its listening socket (roll.rs): the port never closes.
    #[cfg(unix)]
    if let Some(file_descriptor) = std::env::var("WBS_LISTEN_FD").ok().and_then(|text| text.parse::<i32>().ok()) {
        std::env::remove_var("WBS_LISTEN_FD");
        use std::os::unix::io::FromRawFd;
        // SAFETY: the old image of this process handed this file descriptor over (a listening TCP (Transmission Control
        // Protocol) socket, close-on-exec off).
        let listener = unsafe { TcpListener::from_raw_fd(file_descriptor) };
        if listener.local_addr().is_ok() {
            // No program that a process starts may inherit the port: it would keep it taken after the Tap is gone.
            crate::racks::roll::close_on_execute(file_descriptor);
            crate::racks::roll::keep_listener(file_descriptor);
            return Ok(listener);
        }
    }
    let host = bind_host();
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        let others = if wbs_common::guard::policy().token.is_some() { "must give WBS_API_TOKEN" } else { "are refused, because WBS_API_TOKEN is not set" };
        wbs_log::warn("http", &format!("bound to {host}: callers from other addresses {others}"));
    }
    let listener = TcpListener::bind((host.as_str(), port())).map_err(|bind_error| bind_error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        crate::racks::roll::keep_listener(listener.as_raw_fd());
    }
    Ok(listener)
}

/// Gives the address to bind: WBS_BIND, else 127.0.0.1. It is always 127.0.0.1 when the profile is loopback only.
/// Why: the Tap port and the panel sockets bind to the same address.
pub fn bind_host() -> String {
    let asked = std::env::var("WBS_BIND").ok().map(|host| host.trim().to_string()).filter(|host| !host.is_empty());
    if wbs_common::profile::gates().loopback_only {
        if asked.as_deref().is_some_and(|host| host != "127.0.0.1") {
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
/// Why: the routes match the path. An absolute URL (Uniform Resource Locator) and a fragment give the same path.
pub fn split_target(target: &str) -> (String, String) {
    let mut remaining = target;
    for scheme in ["http://", "https://"] {
        if let Some(rest) = remaining.strip_prefix(scheme) {
            remaining = rest.find('/').map(|slash| &rest[slash..]).unwrap_or("");
        }
    }
    let remaining = remaining.split('#').next().unwrap_or("");
    match remaining.split_once('?') {
        Some((path, query)) => (path.to_string(), query.to_string()),
        None => (remaining.to_string(), String::new()),
    }
}

/// Writes `reply` with the CORS headers. Gives Keep when the connection can carry another request.
/// Why: each route answers through it.
pub(crate) fn send(connection: &mut Connection, request: &Request, reply: Reply) -> Next {
    let (status, mut headers, mut body) = reply_parts(reply);
    // A rack answers only the supervisor, which adds its own CORS headers (crate::racks) and gzips for the page.
    if crate::racks::rack().is_none() {
        headers.extend(cors_for(request));
        gzip_json(request, &mut headers, &mut body);
    }
    if server::respond(connection, request.http11, request.keep_alive(), status, &headers, &body) {
        Next::Keep
    } else {
        Next::Close
    }
}

/// The smallest JSON body that `gzip_json` compresses. Why: below it the gzip header costs more than it saves.
const GZIP_FROM: usize = 1024;

/// Tells if the client takes gzip (Accept-Encoding lists `gzip` or `*`, without `q=0`). Why: `gzip_json`.
fn accepts_gzip(request: &Request) -> bool {
    request.header("Accept-Encoding").is_some_and(|accepted| {
        accepted.split(',').any(|part| {
            let mut pieces = part.split(';').map(str::trim);
            let coding = pieces.next().unwrap_or("");
            let quality_zero = pieces.any(|piece| piece.strip_prefix("q=").and_then(|quality| quality.trim().parse::<f32>().ok()) == Some(0.0));
            (coding.eq_ignore_ascii_case("gzip") || coding == "*") && !quality_zero
        })
    })
}

/// Gzips a JSON body of GZIP_FROM bytes or more when the client asks for it (Content-Encoding: gzip, Vary:
/// Accept-Encoding). Not a body that has its own Content-Encoding, and never a stream: the SSE and WebSocket routes
/// do not answer through `send`.
///
/// Why: GET /api/status was 853,736 bytes as sent, 51,837 bytes gzipped, and the Tap page polls it every 4 seconds (Tap #80).
fn gzip_json(request: &Request, headers: &mut Vec<(String, String)>, body: &mut Vec<u8>) {
    let has = |list: &[(String, String)], name: &str| list.iter().any(|(key, _)| key.eq_ignore_ascii_case(name));
    let json = headers.iter().any(|(key, value)| key.eq_ignore_ascii_case("Content-Type") && value.trim_start().starts_with("application/json"));
    if !json || body.len() < GZIP_FROM || has(headers, "Content-Encoding") || !accepts_gzip(request) {
        return;
    }
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::with_capacity(body.len() / 8), flate2::Compression::default());
    let Ok(packed) = encoder.write_all(body).and_then(|_| encoder.finish()) else { return };
    *body = packed;
    headers.push(("Content-Encoding".into(), "gzip".into()));
    match headers.iter_mut().find(|(key, _)| key.eq_ignore_ascii_case("Vary")) {
        Some((_, value)) => value.push_str(", Accept-Encoding"),
        None => headers.push(("Vary".into(), "Accept-Encoding".into())),
    }
}

/// Gives the status, headers and body of a reply. Why: `send` writes them; a rack (crate::racks::child) writes them
/// without CORS.
pub(crate) fn reply_parts(reply: Reply) -> (u16, Vec<(String, String)>, Vec<u8>) {
    match reply {
        Reply::Empty(status) => (status, vec![], Vec::new()),
        Reply::Json(status, body) => (status, vec![("Content-Type".into(), "application/json".into())], body),
        Reply::Html(html) => (200, vec![("Content-Type".into(), "text/html; charset=utf-8".into())], html.as_bytes().to_vec()),
        Reply::Raw(status, headers, body) => (status, headers, body),
    }
}

/// Moves a long-lived stream from the pool to its own thread (at most WBS_HTTP_STREAMS at a time, then 503).
/// Why: a stream must not hold a worker of the pool.
fn to_stream(connection: &mut Connection, request: Request, run: fn(Request, TcpStream, Vec<u8>)) -> Next {
    let Some(slot) = StreamSlot::take() else {
        wbs_log::warn("http", &format!("{}: {} streams open, no room for another (503)", request.url, server::maximum_streams()));
        return send(connection, &request, Reply::Raw(503, vec![("Retry-After".into(), "2".into()), ("Connection".into(), "close".into())], Vec::new()));
    };
    let Ok(stream) = connection.stream.try_clone() else { return Next::Close };
    let rest = std::mem::take(&mut connection.buffer);
    // The page that holds the stream, for the CM444 list (crate::pages, XTM.WBSps.ca#102).
    let page = crate::pages::open(&request);
    let spawned = std::thread::Builder::new().name("http-stream".into()).spawn(move || {
        let _slot = slot;
        let _page = page;
        run(request, stream, rest);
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

/// Tells if `refuse_peer` lets the caller of a request go on: a process of this Tap, this machine, or the token.
///
/// Why: the server asks it before it reads the body (server.rs `read_request`).
pub(crate) fn known_caller(request: &Request) -> bool {
    let peer = request.remote.map(|address| address.ip());
    let policy = wbs_common::guard::policy();
    crate::racks::trusted(request)
        || (!wbs_common::guard::borrowed_loopback_name(peer, request.header("Host"), policy) && wbs_common::guard::peer_allowed(peer, request.header("Authorization"), policy))
}

/// Answers 403 to a GET that a page of another site sends to set a rack (crate::rack_link). None: the caller can go on.
fn refuse_rack_link(connection: &mut Connection, request: &Request, path: &str) -> Option<Next> {
    if !crate::rack_link::comes_from_another_site(request, path) {
        return None;
    }
    let peer = request.remote.map(|address| address.ip().to_string()).unwrap_or_default();
    wbs_common::guard::log_refusal("a page of another site, which cannot set a rack with a link", &request.method, path, &peer);
    Some(send(connection, request, Reply::Empty(403)))
}

/// Answers a caller that is not on this machine and names it by a loopback name (403), or gives no token (wbs_common::guard::peer_allowed): 401, and the
/// browser then asks for the token. None: the caller can go on. The racks call the supervisor with their own secret,
/// from the bind address. A preflight carries no token by design; it gets an empty 204 and does nothing else.
/// A known caller is refused only for a rack link of another site (`refuse_rack_link`).
///
/// Why: the Tap port and the panel ports listen on WBS_BIND (security audit 2026-12-24, H7).
pub(crate) fn refuse_peer(connection: &mut Connection, request: &Request, path: &str) -> Option<Next> {
    if known_caller(request) {
        return refuse_rack_link(connection, request, path);
    }
    let peer = request.remote.map(|address| address.ip());
    if wbs_common::guard::borrowed_loopback_name(peer, request.header("Host"), wbs_common::guard::policy()) {
        wbs_common::guard::log_refusal(&format!("host {} from another machine", request.header("Host").unwrap_or("")), &request.method, path, &peer.map(|address| address.to_string()).unwrap_or_default());
        return Some(send(connection, request, Reply::Empty(403)));
    }
    if request.method == "OPTIONS" {
        return Some(send(connection, request, Reply::Empty(204)));
    }
    wbs_common::guard::log_peer_refusal(&request.method, path, &peer.map(|address| address.to_string()).unwrap_or_default());
    let challenge = ("WWW-Authenticate".into(), "Basic realm=\"Ward-Beck Audio Tap\", charset=\"UTF-8\"".into());
    Some(send(connection, request, Reply::Raw(401, vec![challenge], Vec::new())))
}

/// Serves one request on the Tap port (or a panel's /api/…): the guard, the demand, then the GET or POST route.
///
/// Why: this is the serve function of the Tap port. panels.rs also calls it for the API.
pub(crate) fn handle(connection: &mut Connection, request: Request, _panel: Option<&'static str>) -> Next {
    let mut request = request;
    let (path, query) = split_target(&request.url);
    // One process per rack (crate::racks): a rack answers only the supervisor (the shared secret), and takes the
    // page's address from it. /__rack/ is the processes' own API; without the secret it is not there.
    let rack = crate::racks::rack().is_some();
    if rack {
        if !crate::racks::trusted(&request) {
            return send(connection, &request, Reply::Empty(403));
        }
        if path.starts_with("/__rack/") {
            return crate::racks::child::internal(connection, request, &path, &query);
        }
        if let Some(page_address) = request.header(crate::racks::REMOTE).and_then(|text| text.parse().ok()) {
            request.remote = Some(page_address);
        }
    } else if path.starts_with("/__rack/") {
        if crate::racks::is_supervisor() {
            return crate::racks::forward::internal(connection, request, &path, &query);
        }
        return send(connection, &request, Reply::Empty(404));
    }
    let method = request.method.clone();
    let ip = request.remote.map(|address| address.ip().to_string()).unwrap_or_default();
    let sent_origin = origin_of(&request);
    let origin = sent_origin.clone().unwrap_or_default();
    // The supervisor already logged and guarded a request that it forwards to a rack.
    if !rack {
        // Only Ward-Beck pages, scripts on this machine, and the names of this machine (crate::guard).
        let host = request.header("Host").map(str::to_string);
        match wbs_common::guard::check(&method, sent_origin.as_deref(), host.as_deref(), wbs_common::guard::policy()) {
            wbs_common::guard::Verdict::Allow(_) => {}
            wbs_common::guard::Verdict::Preflight => return send(connection, &request, Reply::Empty(204)),
            wbs_common::guard::Verdict::Refuse(why) => {
                wbs_common::guard::log_refusal(&why, &method, &path, &ip);
                return send(connection, &request, Reply::Empty(403));
            }
        }
        if let Some(next) = refuse_peer(connection, &request, &path) {
            return next;
        }
        // After the guard: a caller that is refused must not fill the table of the clients.
        wbs_log::client_request(&ip, &origin, &method, &path);
    }
    // Who runs here, for a second start of the Tap on this port (crate::instance): from this computer, not from a page.
    // It is no want: it must not wake the audio.
    if method == "GET" && path == "/api/instance" && !rack {
        if sent_origin.is_some() || !is_loopback(request.remote.map(|address| address.ip())) {
            return send(connection, &request, Reply::Empty(403));
        }
        return send(connection, &request, wbs_plugin::json_reply(&crate::instance::identity()));
    }
    // A start that joins this Tap: only this user knows the secret of the lock file.
    if method == "POST" && path == "/api/instance/join" && !rack {
        if sent_origin.is_some() || !is_loopback(request.remote.map(|address| address.ip())) || !request.header(crate::instance::SECRET_HEADER).is_some_and(crate::instance::trusted) {
            return send(connection, &request, Reply::Empty(403));
        }
        let body = String::from_utf8_lossy(&request.body).into_owned();
        return send(connection, &request, wbs_plugin::json_reply(&crate::instance::merge(&body)));
    }
    // Confirm on the Tap (crate::confirm): the page, the list and the decision. No want: it must not wake the audio.
    if !rack && (path == "/tap/confirm" || path == "/api/confirm" || path.starts_with("/api/confirm/")) && method != "OPTIONS" {
        return confirm_route(connection, request, &path);
    }
    // A page needs the Tap (wbs_common::demand). The work that it asks for runs, and runs approximately 20 seconds after.
    // A page or a site file is not a want. The API calls and the streams of the page are wants.
    let checkin = path == "/api/heartbeat" || request.has_header("Sec-Fetch-Mode");
    if path.starts_with("/api/") {
        demand::want();
        if crate::racks::is_supervisor() {
            crate::racks::forward::mark_want(checkin);
        }
    }
    if checkin {
        services::patchbay().client_checkin();
    }
    // A page that asks for the sound server's state is a connected page (GET /api/sound?clients=1 counts them).
    crate::pages::asked(&request);
    let result = match method.as_str() {
        "OPTIONS" => Ok(Reply::Empty(204)),
        "GET" => {
            // The processes of the Tap, their CPU (Central Processing Unit) and memory (crate::racks).
            if path == "/api/processes" {
                return send(connection, &request, wbs_plugin::json_reply(&crate::racks::forward::processes()));
            }
            // Each row of the port table and the sockets open for it (crate::ports_api).
            if path == "/api/ports" {
                return send(connection, &request, wbs_plugin::json_reply(&crate::ports_api::get()));
            }
            // The install choice and its catalogue (crate::modules_api).
            if path == "/api/modules" {
                return send(connection, &request, crate::modules_api::get());
            }
            // The commands of the take that SPROCKETS records, or of the last one (crate::journal).
            if path == "/api/journal" && !rack {
                return send(connection, &request, crate::journal::get(&query));
            }
            if crate::racks::is_supervisor() {
                // The meters come from the rack of the patchbay; the page's audio sockets from the rack that owns them.
                if path == "/api/stream/meters" {
                    return crate::racks::forward::tunnel(connection, request, crate::racks::table::service_owner("patchbay"));
                }
                let upgrade = request.header("Upgrade").is_some_and(|upgrade_to| upgrade_to.eq_ignore_ascii_case("websocket"));
                if upgrade && (path.starts_with("/api/ingest/") || path.starts_with("/api/egress/")) {
                    let owner = crate::racks::table::ranked(&path).first().copied().unwrap_or(crate::racks::plan::MASTER);
                    return crate::racks::forward::tunnel(connection, request, owner);
                }
            }
            if path == "/api/stream/meters" {
                return to_stream(connection, request, stream_meters);
            }
            if path == "/api/stream/flow" {
                return to_stream(connection, request, stream_flow);
            }
            // The audio of the page as one WebSocket (binary messages, the same bytes as a POST), not 25 POSTs each
            // second (user, 2026-12-09: a page of browser-tab 204s).
            if path.starts_with("/api/ingest/") && request.header("Upgrade").is_some_and(|upgrade_to| upgrade_to.eq_ignore_ascii_case("websocket")) {
                return to_stream(connection, request, ingest_socket);
            }
            // A flow back to the page (the headphone monitor of the BROWSER rack, XTM #83).
            if path.starts_with("/api/egress/") && request.header("Upgrade").is_some_and(|upgrade_to| upgrade_to.eq_ignore_ascii_case("websocket")) {
                return to_stream(connection, request, egress_socket);
            }
            // The bytes/s of each target of the flows (XTM #42): what fills them.
            if path == "/api/stream/stats" {
                Ok(wbs_plugin::json_reply(&stream_stats()))
            } else {
                let at = std::time::SystemTime::now();
                let reply = do_get(&path, &query);
                // A GET can set a rack (crate::journal). In a split Tap the supervisor alone writes the journal.
                if !rack {
                    crate::journal::heard_get(&path, &query, &client_of(&request), at, reply.as_ref().map_or(500, crate::journal::status_of));
                }
                reply
            }
        }
        "POST" => {
            // Only this machine can change the profile (docs/INSTALL-PROFILES.md §2) or update the site (Tap #16).
            if LOOPBACK_POSTS.contains(&path.as_str()) && !is_loopback(request.remote.map(|address| address.ip())) {
                wbs_log::warn("http", &format!("POST {path} from {ip} refused: only from this machine"));
                return send(connection, &request, wbs_plugin::reply::json_error(403, "only this machine can do this"));
            }
            // A destructive request of a hosted page waits for a person (crate::confirm). The supervisor holds it.
            if let Some(origin) = sent_origin.as_deref().filter(|origin| !rack && !confirm::page_of_this_computer(origin)) {
                if let Some(what) = confirm::description_of(&path, &request.body) {
                    let reply = hold_for_confirmation(&request, &path, &query, origin, what);
                    return send(connection, &request, reply);
                }
            }
            let result = run_post(&mut request, &path, &query);
            // Only a POST /api/abandon that answered 200 stops the Tap, after the answer is on its way.
            if path == "/api/abandon" && matches!(result, Ok(Reply::Empty(200))) {
                send(connection, &request, Reply::Empty(200));
                stop_tap();
                return Next::Close;
            }
            result
        }
        other_method => Ok(unsupported(other_method)),
    };
    match result {
        Ok(reply) => send(connection, &request, reply),
        Err(route_error) => {
            wbs_log::error("http", &format!("{method} {path} from {ip} failed: {route_error}"));
            send(connection, &request, Reply::Empty(500))
        }
    }
}

/// Runs a POST that may run now: the host's own routes, else the plugin (or the rack) that owns the path. A confirmed
/// request (crate::confirm) runs through here too. For /api/abandon the caller must call `stop_tap` after a 200.
fn run_post(request: &mut Request, path: &str, query: &str) -> RouteResult {
    let rack = crate::racks::rack().is_some();
    let ip = request.remote.map(|address| address.ip().to_string()).unwrap_or_default();
    let origin = origin_of(request).unwrap_or_default();
    // A rolling upgrade: the supervisor of a split Tap replaces its processes one at a time (racks/roll.rs).
    if path == "/api/processes/upgrade" {
        if !crate::racks::is_supervisor() {
            return Ok(wbs_plugin::reply::json_error(409, "the Tap runs as one process: restart it"));
        }
        let started = crate::racks::roll::request("POST /api/processes/upgrade");
        return Ok(wbs_plugin::json_reply(&serde_json::json!({"started": started, "roll": crate::racks::roll::json()})));
    }
    if path == "/api/modules" {
        return Ok(match read_body(request) {
            Ok(body) => crate::modules_api::post(&body),
            Err(body_error) => wbs_plugin::reply::json_error(400, &body_error),
        });
    }
    if path == "/api/abandon" {
        // Who asked: an ABANDON stops the Tap for good, so the journal must name the page that sent it (Tap #40).
        let header_text = |name: &str| request.header(name).unwrap_or("-").to_string();
        wbs_log::warn(
            "stop",
            &format!(
                "POST /api/abandon from {ip} (User-Agent {}, Origin {}, Referer {}): stopping, exit {EXIT_ABANDON}",
                header_text("user-agent"),
                header_text("origin"),
                header_text("referer")
            ),
        );
        return Ok(Reply::Empty(200));
    }
    // The supervisor keeps the wants of its flows; each other POST goes to the rack that owns it (crate::racks).
    if crate::racks::is_supervisor() && path != "/api/stream/want" {
        if let Some(body_error) = &request.body_error {
            wbs_log::error("http", &format!("POST {path} from {ip} failed: {body_error}"));
            return Ok(Reply::Empty(400));
        }
        let body = std::mem::take(&mut request.body);
        let at = std::time::SystemTime::now();
        let reply = crate::racks::forward::page(request, path, query, &body);
        crate::journal::heard(path, &body, &client_of(request), at, reply.as_ref().map_or(404, crate::journal::status_of));
        return Ok(reply.unwrap_or(Reply::Empty(404)));
    }
    // Audio from the page: the browser tab into the router (user, 2026-12-09: "i cant seem to route the browser
    // to the other modules"). The body is binary and comes many times each second. Thus the Tap does not
    // read it as text and does not log it.
    if path.starts_with("/api/ingest/") {
        let result = read_bytes(request).and_then(|bytes| {
            if rack {
                crate::racks::child::local_post_bytes(path, bytes).unwrap_or_else(|| Ok(crate::racks::child::unrouted()))
            } else {
                wbs_plugin::route_post_bytes(path, bytes).unwrap_or(Ok(Reply::Empty(404)))
            }
        });
        if let Err(post_error) = &result {
            wbs_log::error("http", &format!("POST {path} from {ip} failed: {post_error}"));
        }
        return Ok(result.unwrap_or(Reply::Empty(400)));
    }
    match read_body(request) {
        // The wants of a flow change when views open and close. This changes no setting, so the Tap does not log it.
        Ok(body) if path == "/api/stream/want" => want(&body),
        // A report, not a change (the lamps of the pages as IS-07 tallies). Its plugin tells this (Plugin::quiet_post).
        Ok(body) if wbs_plugin::quiet_post(path, &body) => do_post(path, &body, request),
        Ok(body) => {
            // Each POST changes something. The Tap always logs it, with the caller.
            wbs_log::information("http", &format!("POST {path} from {ip} {origin} {}", for_the_log(&body)));
            do_post(path, &body, request)
        }
        Err(read_error) => Err(read_error),
    }
}

/// Stops the Tap for good (ABANDON), in its own thread. Why: the caller has just sent its answer.
fn stop_tap() {
    wbs_common::spawn_named("shutdown", shutdown_sequence);
}

/// Holds a request for the Tap's own page and gives the 428 (Precondition Required) that says where to confirm it.
///
/// Why 428: not a 2xx, so a page that does not know of confirmation does not show it as done; it shows `error`.
fn hold_for_confirmation(request: &Request, path: &str, query: &str, origin: &str, what: &'static str) -> Reply {
    let held = confirm::DESK.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).hold(request, path, query, origin, what, Instant::now());
    let identifier = match held {
        Ok(identifier) => identifier,
        Err((status, why)) => return wbs_plugin::reply::json_error(status, why),
    };
    let page = format!("http://127.0.0.1:{}/tap/confirm", port());
    wbs_log::information("confirm", &format!("POST {path} from {origin} waits to be confirmed on {page}"));
    let body = serde_json::json!({"error": format!("confirm on the Audio Tap: open {page}"), "confirm": {"identifier": identifier, "page": page, "expires_seconds": 300}});
    Reply::Json(428, body.to_string().into_bytes())
}

/// Answers /tap/confirm and /api/confirm (crate::confirm). The list and the decision are for the Tap port only.
fn confirm_route(connection: &mut Connection, request: Request, path: &str) -> Next {
    // A panel port serves other pages (crate::panels), whose Origin also equals the Host that they ask.
    let on_panel = !connection.stream.local_addr().is_ok_and(|address| address.port() == port());
    let mut stop = false;
    let now = Instant::now();
    let desk = || confirm::DESK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let forbidden = || wbs_plugin::reply::json_error(403, "only the Audio Tap's own page, on its computer, can do this");
    let reply = match (request.method.as_str(), path) {
        ("GET", "/tap/confirm") => Reply::Raw(200, confirm::PAGE_HEADERS.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect(), confirm::PAGE.as_bytes().to_vec()),
        ("GET", "/api/confirm") if !on_panel && confirm::from_own_page(&request, false) => wbs_plugin::json_reply(&desk().waiting(now)),
        ("GET", _) if path.starts_with("/api/confirm/") => {
            // The page that asked names its Origin on a request to another address; the Tap's own page need not.
            let asker = if confirm::from_own_page(&request, false) { None } else { Some(request.header("Origin").unwrap_or("")) };
            match desk().outcome(&path["/api/confirm/".len()..], asker, now) {
                Some(outcome) => wbs_plugin::json_reply(&outcome),
                None => wbs_plugin::reply::json_error(404, "no such request: it may have expired"),
            }
        }
        ("POST", "/api/confirm") if !on_panel && confirm::from_own_page(&request, true) => {
            let fields: serde_json::Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let identifier = fields["identifier"].as_str().unwrap_or("");
            let approve = fields["approve"].as_bool() == Some(true);
            let decision = desk().decide(identifier, fields["token"].as_str().unwrap_or(""), approve, now);
            match decision {
                Err((status, why)) => wbs_plugin::reply::json_error(status, why),
                Ok(None) => {
                    wbs_log::information("confirm", "a held request was refused on the Tap page");
                    wbs_plugin::json_reply(&serde_json::json!({"state": "refused"}))
                }
                // The desk is not locked while the route runs: an import takes a long time.
                Ok(Some((mut held, held_path, held_query))) => {
                    wbs_log::information("confirm", &format!("POST {held_path} from {} confirmed on the Tap page", held.header("Origin").unwrap_or("-")));
                    let (status, _, body) = reply_parts(run_post(&mut held, &held_path, &held_query).unwrap_or_else(|route_error| {
                        wbs_log::error("http", &format!("confirmed POST {held_path} failed: {route_error}"));
                        Reply::Empty(500)
                    }));
                    stop = held_path == "/api/abandon" && status == 200;
                    let answer = serde_json::json!({"state": "done", "status": status, "body": serde_json::from_slice::<serde_json::Value>(&body).unwrap_or_default()});
                    desk().finish(identifier, status, body, Instant::now());
                    wbs_plugin::json_reply(&answer)
                }
            }
        }
        _ => forbidden(),
    };
    let next = send(connection, &request, reply);
    if stop {
        stop_tap();
        return Next::Close;
    }
    next
}

/// The POST routes that only this machine can call: the profile, the site self-update (Tap #16), and the stop of the
/// Tap (security audit 2026-12-24, H7).
/// Why: a page on another machine must not change the profile or swap the site.
// /api/companions downloads and runs plugin code: from this computer only
const LOOPBACK_POSTS: [&str; 6] = ["/api/profile", "/api/site/update", "/api/processes/upgrade", "/api/modules", "/api/companions", "/api/abandon"];

/// Gives a binary body (Content-Length, at most 4 mebibytes). Why: the audio of a page comes as POST /api/ingest/<what>.
fn read_bytes(request: &Request) -> Result<&[u8], String> {
    const MAXIMUM: usize = 4 << 20;
    if let Some(body_error) = &request.body_error {
        return Err(body_error.clone());
    }
    if request.body.len() > MAXIMUM {
        return Err(format!("{} bytes: at most {MAXIMUM}", request.body.len()));
    }
    Ok(&request.body)
}

/// Gives the body as text, or "{}" when it is empty. A Content-Length that is not a whole number is refused.
/// Why: the plugin routes take the POST body as JSON text.
fn read_body(request: &Request) -> Result<String, String> {
    if let Some(content_length) = request.header("Content-Length") {
        content_length.trim().parse::<u64>().map_err(|_| format!("Content-Length is not a whole number: {content_length}"))?;
    }
    if request.body.is_empty() {
        return Ok("{}".into());
    }
    String::from_utf8(request.body.clone()).map_err(|decode_error| decode_error.to_string())
}

/// The exit code of an ABANDON (POST /api/abandon). Why: the systemd unit restarts the Tap on every exit
/// (Restart=always) except this one (RestartPreventExitStatus=75), so a deliberate ABANDON stays stopped (Tap #40).
pub const EXIT_ABANDON: i32 = 75;

/// Removes the WBS (Ward-Beck Systems) sinks and routes (the supervisor: stops each rack, which removes its own), then exits
/// EXIT_ABANDON, 150 milliseconds after POST /api/abandon. Why: the 200 answer must reach the page before the Tap stops.
fn shutdown_sequence() {
    // A start that joined this Tap must not take over after an ABANDON: the person asked for no Tap.
    crate::instance::mark_abandoned();
    std::thread::sleep(Duration::from_millis(150));
    // a confirmed ABANDON of a hosted page: the page reads the outcome first (crate::confirm)
    confirm::wait_for_readers();
    // Only now: from here the port takes no more connections, and the page that reads the outcome needs one.
    shutdown_flag().store(true, std::sync::atomic::Ordering::SeqCst);
    if crate::racks::is_supervisor() {
        crate::racks::supervisor::stop_all();
    }
    services::patchbay().abandon_ship();
    quit(EXIT_ABANDON);
}

/// The longest wait of an exit for the exit holds (wbs_common::exit_hold); a send loop turns in 250 milliseconds.
pub const EXIT_HOLD_LIMIT: Duration = Duration::from_secs(2);

/// Ends this process with `code` at once, without the exit handlers of the libraries on Windows. First it waits for the
/// exit holds: the sACN (streaming Architecture for Control Networks) senders end their streams (Tap #120).
///
/// Why: ExitProcess first ends all other threads, then calls each DLL (Dynamic-Link Library). A thread that held a lock (the loader's, the
/// heap's, WASAPI's (Windows Audio Session Application Programming Interface)) holds it for ever, and the process hangs: an ABANDON while the Tap still started left it there,
/// with port 8467 gone (install-roundtrip, 2026-12-17). All that the Tap must put back is put back before this call.
pub fn quit(code: i32) -> ! {
    wbs_common::exit_hold::stop_and_wait(EXIT_HOLD_LIMIT);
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
    crate::pages::with_pages(path, query, route_get(path, query))
}

/// Gives the answer of a GET: the Tap page, the site, a plugin's route or a rack's. Why: `do_get` calls it.
fn route_get(path: &str, query: &str) -> RouteResult {
    if path == "/tap" || path == "/tap.html" {
        return Ok(Reply::Html(TAP_HTML));
    }
    let site = site_folder();
    if path == "/" {
        return Ok(match site {
            Some(folder) => site_file(&folder, path),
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
        if let Some(reply) = crate::racks::forward::get(path, query, probe) {
            return Ok(reply);
        }
    } else if let Some(result) = wbs_plugin::route_get(path, query) {
        return result;
    }
    match site {
        Some(folder) if !path.starts_with("/api/") => Ok(site_file(&folder, path)),
        _ => Ok(Reply::Empty(404)),
    }
}

/// Answers a POST through the plugin that owns `path`, else 404, as the client of `request` (client_of).
/// Why: the host has no POST routes of its own, the change log (REWINDLE) tags each change with its client, and the
/// command journal (crate::journal) hears each command.
fn do_post(path: &str, body: &str, request: &Request) -> RouteResult {
    let who = wbs_plugin::rewindle::Who::named(client_of(request));
    if crate::racks::rack().is_some() {
        return wbs_plugin::rewindle::as_client(who, || crate::racks::child::local_post(path, body).unwrap_or_else(|| Ok(crate::racks::child::unrouted())));
    }
    let at = std::time::SystemTime::now();
    let result = wbs_plugin::rewindle::as_client(who, || wbs_plugin::route_post(path, body).unwrap_or(Ok(Reply::Empty(404))));
    crate::journal::heard(path, body.as_bytes(), &client_of(request), at, result.as_ref().map_or(500, crate::journal::status_of));
    result
}

/// Gives the client of a request: its X-WBS-Client header (the XTM window, at most 64 characters), else the peer address.
/// Why: the change log says who made each change, and Control+Z undoes only this client's changes.
fn client_of(request: &Request) -> String {
    match request.header("X-WBS-Client").map(str::trim).filter(|client| !client.is_empty()) {
        Some(client) => client.chars().filter(|character| !character.is_control()).take(64).collect(),
        None => request.remote.map(|address| address.ip().to_string()).unwrap_or_else(|| "tap".into()),
    }
}

/// Gives the start of the body of a POST for the log, with no password in it.
///
/// Why: every caller of the Tap can read the log, and it goes into the diagnostics file that a user sends to somebody.
fn for_the_log(body: &str) -> String {
    // a body too large to read again is a file or a picture, not a setting
    if body.len() > 65_536 {
        return format!("({} bytes)", body.len());
    }
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(mut value) => {
            crate::journal::redact(&mut value);
            value.to_string().chars().take(160).collect()
        }
        Err(_) => format!("({} bytes, not JSON)", body.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_shows_no_password() {
        let line = for_the_log(r#"{"camera": 1, "password": "hunter2", "deep": [{"path": "x/stream_token", "value": "abc123"}], "url": "http://desk:letmein@radio.example/live"}"#);
        assert!(line.contains("\"camera\":1") && line.contains("radio.example/live"), "{line}");
        assert!(!["hunter2", "abc123", "letmein", "desk"].iter().any(|secret| line.contains(secret)), "{line}");
        assert_eq!(for_the_log("password=hunter2"), "(16 bytes, not JSON)");
        assert_eq!(for_the_log(&"x".repeat(70_000)), "(70000 bytes)");
    }

    #[test]
    fn tap_page_at_tap() {
        assert!(matches!(do_get("/tap", ""), Ok(Reply::Html(html)) if html.contains("api/stream/")));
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
        let request_of = |accept_encoding: Option<&str>| Request {
            method: "GET".into(),
            url: "/api/status".into(),
            http11: true,
            headers: accept_encoding.map(|accepted| vec![("Accept-Encoding".to_string(), accepted.to_string())]).unwrap_or_default(),
            remote: None,
            body: Vec::new(),
            body_error: None,
        };
        let big = serde_json::to_vec(&serde_json::json!({"flows": vec!["a flow id"; 2000]})).unwrap();
        let run = |request: &Request, content_type: &str, original: &[u8]| {
            let (mut headers, mut body) = (vec![("Content-Type".to_string(), content_type.to_string()), ("Vary".to_string(), "Origin".to_string())], original.to_vec());
            gzip_json(request, &mut headers, &mut body);
            (headers, body)
        };
        let (headers, body) = run(&request_of(Some("gzip, deflate, br")), "application/json", &big);
        assert!(headers.iter().any(|(key, value)| key == "Content-Encoding" && value == "gzip") && body.len() < big.len() / 10, "{headers:?}");
        assert!(headers.iter().any(|(key, value)| key == "Vary" && value == "Origin, Accept-Encoding"), "{headers:?}");
        let mut back = Vec::new();
        flate2::read::GzDecoder::new(body.as_slice()).read_to_end(&mut back).unwrap();
        assert_eq!(back, big);
        for (accept_encoding, content_type, original) in [(None, "application/json", &big[..]), (Some("gzip;q=0, br"), "application/json", &big[..]), (Some("gzip"), "text/html", &big[..]), (Some("gzip"), "application/json", &b"{}"[..])] {
            let (headers, body) = run(&request_of(accept_encoding), content_type, original);
            assert!(!headers.iter().any(|(key, _)| key == "Content-Encoding") && body == original, "{accept_encoding:?} {content_type}");
        }
    }

    /// The status line that the Tap port answers to a GET of /api/instance from `peer`, with `host` as its Host.
    fn status_of(peer: &str, host: &str) -> String {
        use std::io::Read;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut connection = Connection::new(listener.accept().unwrap().0);
        let request = Request {
            method: "GET".into(),
            url: "/api/instance".into(),
            http11: true,
            headers: vec![("Host".to_string(), host.to_string())],
            remote: Some(std::net::SocketAddr::new(peer.parse().unwrap(), 50000)),
            body: Vec::new(),
            body_error: None,
        };
        handle(&mut connection, request, None);
        drop(connection);
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        answer.lines().next().unwrap_or("").to_string()
    }

    /// Another machine that names itself local is refused; this machine is answered (security audit 2026-12-24, H7).
    #[test]
    fn a_loopback_host_from_another_machine_is_refused() {
        assert_eq!(status_of("192.0.2.7", "127.0.0.1:8467"), "HTTP/1.1 403 Forbidden");
        assert_eq!(status_of("127.0.0.1", "127.0.0.1:8467"), "HTTP/1.1 200 OK");
        assert!(LOOPBACK_POSTS.contains(&"/api/abandon"));
    }

    #[test]
    fn html_checks() {
        assert!(TAP_HTML.len() > 500);
        assert!(TAP_HTML.contains("api/stream/"));
    }
}
