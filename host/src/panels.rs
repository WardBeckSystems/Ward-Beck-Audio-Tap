// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The intercom panel sockets: each panel is a URL on its own port.
//!
//! Why: user, 2026-12-06: "should be a local port per panel actually", "like each is served as a URL with a socket".
//! Why a separate file: the panel sockets are one job, apart from the routes of the Tap port (http.rs). main.rs
//! calls `serve_panels` (through http.rs).

use std::io::Read;
use std::net::TcpListener;
use std::time::Duration;

use crate::http::{bind_host, handle, send, split_target};
use crate::server::{self, Conn, Next, Req};
use crate::site::{mime, site_dir, site_file};
use wbs_common::{demand, port};
use wbs_plugin::Reply;

/// The panel models and the base of their ports.
///
/// - M7880 coms line n is on 7880+n (7881 … 7888).
/// - M7886 announcer turret n is on 7890+n (7891 … 7898).
///
/// Each port serves the full HTML ("Full HTML as well": the files of the XTM, see site_file / fetched_file). The page
/// knows its panel from its port. /api/… is the API of this Tap, so the socket of the panel is the full panel.
///
/// Only the real Tap (:8467) opens them. Thus a test Tap beside it (WBS_PORT) never takes them, unless
/// WBS_PANEL_PORTS=1. WBS_PANEL_PORTS=0 turns them off.
///
/// Why: each panel is a URL that an operator can open alone.
pub const PANEL_SOCKETS: [(&str, u16); 2] = [("M7880", 7880), ("M7886", 7890)];

/// Gives the port of panel `n` of `model`, or None for a model that is not a panel. Why: serve_panels opens these ports.
pub fn panel_port(model: &str, n: u8) -> Option<u16> {
    PANEL_SOCKETS.iter().find(|(m, _)| *m == model).map(|(_, base)| base + n as u16)
}

/// With no site: gives the XTM file from WBS_LAUNCH_URL (https://ward-beck.ca) for the panel ports, and keeps the
/// assets. An app route (no extension) is the page. A missing file is missing. Never on :8467, which is offline or
/// the Tap page.
///
/// Why: a panel port shows the full panel also when the Tap has no site.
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
            // The Tap fetches the page each time, because a new deploy names new assets. It keeps the assets.
            if rel != "index.html" {
                cache.lock().ok()?.insert(rel.to_string(), hit.clone());
            }
            Some(hit)
        }
        None if !rel.rsplit('/').next().unwrap_or("").contains('.') => get("index.html").map(|b| (b, mime("index.html"))),
        None => None,
    }
}

/// Opens the sixteen panel sockets. It logs and skips a port that is already in use.
/// Why: main.rs calls it before it serves the Tap port.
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

/// Serves one request on a panel socket: the files of the XTM, else the API of the Tap.
/// Why: this is the serve function of each panel socket.
fn panel_request(conn: &mut Conn, rq: Req, panel: Option<&'static str>) -> Next {
    let (path, _) = split_target(&rq.url);
    if rq.method != "GET" || path.starts_with("/api/") {
        return handle(conn, rq, panel);
    }
    demand::want();
    if let Some(dir) = site_dir() {
        return send(conn, &rq, site_file(&dir, &path));
    }
    // No site: the Tap fetches the file from the web, unless the profile keeps the Tap off the web (Local only).
    if !wbs_common::profile::gates().panel_fetch {
        return send(conn, &rq, Reply::Empty(404));
    }
    match fetched_file(&path) {
        Some((body, ct)) => send(conn, &rq, Reply::Raw(200, vec![("Content-Type".into(), ct.into()), ("Cache-Control".into(), "no-cache".into())], body)),
        None => send(conn, &rq, Reply::Empty(404)),
    }
}
