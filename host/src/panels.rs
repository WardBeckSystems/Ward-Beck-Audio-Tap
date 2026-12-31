// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The intercom panel sockets: each panel is a URL (Uniform Resource Locator) on its own port.
//!
//! Why: user, 2026-12-06: "should be a local port per panel actually", "like each is served as a URL with a socket".
//! Why a separate file: the panel sockets are one job, apart from the routes of the Tap port (http.rs). main.rs
//! calls `serve_panels` (through http.rs).

use std::io::Read;
use std::net::TcpListener;
use std::time::Duration;

use crate::http::{bind_host, handle, refuse_peer, send, split_target};
use crate::server::{self, Connection, Next, Request};
use crate::site::{mime, site_folder, site_file};
use wbs_common::{demand, port};
use wbs_plugin::Reply;

/// The panel models and the base of their ports.
///
/// - M7880 communications line `number` is on 7880 + `number` (7881 … 7888).
/// - M7886 announcer turret `number` is on 7890 + `number` (7891 … 7898).
///
/// Each port serves the full HTML (HyperText Markup Language) ("Full HTML as well": the files of the XTM (Ward-Beck XTM
/// console), see site_file / fetched_file). The page
/// knows its panel from its port. /api/… is the API (Application Programming Interface) of this Tap, so the socket of the panel is the full panel.
///
/// Only the real Tap (:8467) opens them. Thus a test Tap beside it (WBS_PORT) never takes them, unless
/// WBS_PANEL_PORTS=1. WBS_PANEL_PORTS=0 turns them off.
///
/// Why: each panel is a URL that an operator can open alone.
pub const PANEL_SOCKETS: [(&str, u16); 2] = [("M7880", 7880), ("M7886", 7890)];

/// Gives the port of panel `number` of `model`, or None for a model that is not a panel. Why: serve_panels opens these
/// ports.
pub fn panel_port(model: &str, number: u8) -> Option<u16> {
    PANEL_SOCKETS.iter().find(|(panel_model, _)| *panel_model == model).map(|(_, base)| base + number as u16)
}

/// The most bytes of one fetched file, and of all the kept ones together. Why: a whole
/// XTM has about 33 megabytes.
const LONGEST_FILE: u64 = 64 * 1024 * 1024;
const MOST_KEPT_BYTES: usize = 256 * 1024 * 1024;

/// The kept files: path → bytes and media type.
type Assets = std::collections::HashMap<String, (Vec<u8>, &'static str)>;

/// Keeps a fetched file. When all of them together would have more than `most_bytes`, the others go. Why: each new
/// deploy names new files, and a Tap runs for months.
fn keep(assets: &mut Assets, path: &str, file: &(Vec<u8>, &'static str), most_bytes: usize) {
    if assets.values().map(|(bytes, _)| bytes.len()).sum::<usize>() + file.0.len() > most_bytes {
        assets.clear();
    }
    assets.insert(path.to_string(), file.clone());
}

/// With no site: gives the XTM file from WBS_LAUNCH_URL (https://ward-beck.ca) for the panel ports, and keeps the
/// assets. An app route (no extension) is the page. A missing file is missing. Never on :8467, which is offline or
/// the Tap page.
///
/// Why: a panel port shows the full panel also when the Tap has no site.
fn fetched_file(path: &str) -> Option<(Vec<u8>, &'static str)> {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<Assets>> = OnceLock::new();
    let relative = path.trim_start_matches('/');
    let relative = if relative.is_empty() || relative.contains("..") { "index.html" } else { relative };
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.lock().ok()?.get(relative) {
        return Some(hit.clone());
    }
    let base = std::env::var("WBS_LAUNCH_URL").unwrap_or_else(|_| "https://ward-beck.ca".into());
    let get = |wanted: &str| -> Option<Vec<u8>> {
        let response = ureq::get(&format!("{}/{wanted}", base.trim_end_matches('/'))).timeout(Duration::from_secs(15)).call().ok()?;
        let mut bytes = Vec::new();
        // a file that is larger is not given at all: half a file is no file
        response.into_reader().take(LONGEST_FILE + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() as u64 <= LONGEST_FILE).then_some(bytes)
    };
    match get(relative) {
        Some(bytes) => {
            let hit = (bytes, mime(relative));
            // The Tap fetches the page each time, because a new deploy names new assets. It keeps the assets.
            if relative != "index.html" {
                keep(&mut *cache.lock().ok()?, relative, &hit, MOST_KEPT_BYTES);
            }
            Some(hit)
        }
        None if !relative.rsplit('/').next().unwrap_or("").contains('.') => get("index.html").map(|bytes| (bytes, mime("index.html"))),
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
        for number in 1..=8u8 {
            let panel_port_number = panel_port(model, number).unwrap_or(0);
            let panel = format!("{model}.{number}");
            match TcpListener::bind((host.trim(), panel_port_number)) {
                Ok(listener) => {
                    std::thread::Builder::new().name(format!("panel-{panel_port_number}")).spawn(move || server::accept(listener, panel_request, None)).ok();
                }
                Err(bind_error) => wbs_log::error("http", &format!("{panel} panel socket :{panel_port_number} not opened: {bind_error}")),
            }
        }
    }
    println!("[WARD BECK TAP] Intercom panels: M7880 line n on http://127.0.0.1:788n, M7886 announcer n on http://127.0.0.1:789n");
}

/// Serves one request on a panel socket: the files of the XTM, else the API of the Tap.
/// Why: this is the serve function of each panel socket.
fn panel_request(connection: &mut Connection, request: Request, panel: Option<&'static str>) -> Next {
    let (path, _) = split_target(&request.url);
    if request.method != "GET" || path.starts_with("/api/") {
        return handle(connection, request, panel);
    }
    // The files of the page too: the browser of another machine asks for the token here, then sends it to /api/….
    if let Some(next) = refuse_peer(connection, &request, &path) {
        return next;
    }
    demand::want();
    if let Some(folder) = site_folder() {
        return send(connection, &request, site_file(&folder, &path));
    }
    // No site: the Tap fetches the file from the web, unless the profile keeps the Tap off the web (Local only).
    if !wbs_common::profile::gates().panel_fetch {
        return send(connection, &request, Reply::Empty(404));
    }
    match fetched_file(&path) {
        Some((body, content_type)) => send(connection, &request, Reply::Raw(200, vec![("Content-Type".into(), content_type.into()), ("Cache-Control".into(), "no-cache".into())], body)),
        None => send(connection, &request, Reply::Empty(404)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kept_files_have_a_limit() {
        let mut assets = Assets::new();
        for number in 0..10 {
            keep(&mut assets, &format!("assets/{number}.js"), &(vec![0; 10], "text/javascript"), 45);
            assert!(assets.values().map(|(bytes, _)| bytes.len()).sum::<usize>() <= 45);
            assert!(assets.contains_key(&format!("assets/{number}.js")), "the newest one is there");
        }
    }

    /// A Companion plugin may call no port that serves the API of this Tap: its guard is told each panel port and the
    /// Tap port (WardBeckSystems/WBSps.ca-Site-building-tools#132).
    #[cfg(feature = "wbs-x-companions")]
    #[test]
    fn each_panel_port_is_closed_to_a_companion_plugin() {
        let refused = wbs_x_companions::refused_ports();
        assert!(refused.contains(&port()));
        for (model, _) in PANEL_SOCKETS {
            for number in 1..=8u8 {
                assert!(refused.contains(&panel_port(model, number).unwrap()), "{model} {number}");
            }
        }
    }
}
