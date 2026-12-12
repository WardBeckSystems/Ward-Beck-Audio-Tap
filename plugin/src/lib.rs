// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin contract of the Ward-Beck Audio Tap.
//!
//! Every application (apps/<name>) is a crate that depends only on this contract and on the
//! utilities (utils/<name>), never on another application. It plugs into the host in two ways:
//!
//! - **Plugin**: its HTTP routes and its background start-up, registered with the host
//!   (`register`). The host offers each request to every plugin in turn.
//! - **Services**: what it offers the other applications (`services::provide_*`), and what it
//!   asks of them (`services::mxl()`, `services::aoip()`, ...). A service nobody provides
//!   answers with an inert default, so any application can be left out of a build.

pub mod batch;
pub mod buses;
pub mod params;
pub mod path;
pub mod reply;
pub mod services;

pub use reply::{json_reply, Reply, RouteResult};

use std::sync::{OnceLock, RwLock};

/// One application plugged into the host.
pub trait Plugin: Send + Sync {
    /// Short name, for the log and the diagnostics report.
    fn name(&self) -> &'static str;
    /// Background work, once every plugin is registered and every service provided.
    fn start(&self) {}
    /// GET `path` (`query` is the raw query string): Some(answer) if this plugin owns the route.
    fn get(&self, _path: &str, _query: &str) -> Option<RouteResult> {
        None
    }
    /// POST `path` with its body: Some(answer) if this plugin owns the route.
    fn post(&self, _path: &str, _body: &str) -> Option<RouteResult> {
        None
    }
    /// POST `path` with a binary body (the host sends /api/ingest/… here, unread as text and unlogged: audio from
    /// the page, many a second): Some(answer) if this plugin owns the route.
    fn post_bytes(&self, _path: &str, _body: &[u8]) -> Option<RouteResult> {
        None
    }
    /// GET `path` upgraded to a WebSocket that sends (the host sends /api/egress/… here: audio to the page, XTM #83):
    /// Some(the source of its messages) if this plugin owns the route, Some(Err) if it does but refuses.
    fn egress(&self, _path: &str, _query: &str) -> Option<Result<Box<dyn Egress>, String>> {
        None
    }
    /// Before the port opens: what this plugin has to say at start-up (the diagnostics' banner).
    fn boot(&self) {}
    /// `--check`: this plugin's own self-test. Ok(a line for the report, or "" for none), Err(why it failed).
    fn check(&self) -> Result<String, String> {
        Ok(String::new())
    }
    /// A POST that reports rather than changes (the pages' lamps as IS-07 tallies): not logged by the host.
    fn quiet_post(&self, _path: &str, _body: &str) -> bool {
        false
    }
    /// The HTTP endpoints this plugin answers (its own catalogue: `endpoints!()` writes it from the plugin's sources
    /// at build time). NMOS IS-12, the diagnostics and /api/plugins read it; nobody reads another crate's sources.
    fn endpoints(&self) -> Vec<Endpoint> {
        Vec::new()
    }
    /// The devices this plugin has made (a receiver, a cart player, a DA …), as it has them now.
    fn devices(&self) -> Vec<Device> {
        Vec::new()
    }
}

/// One message of an egress WebSocket.
pub enum EgressMsg {
    /// a text message (JSON: what follows)
    Text(String),
    /// a binary message (audio)
    Binary(Vec<u8>),
    /// nothing yet: the host looks at the socket and asks again
    Idle,
}

/// The source of an egress WebSocket's messages (Plugin::egress); dropped when the page goes.
pub trait Egress: Send {
    /// The next message, within ~50 ms (Idle when there is none yet); None: the stream is over.
    fn next(&mut self) -> Option<EgressMsg>;
}

/// One HTTP endpoint of a plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// `/api/…` (a path ending in `/` is a prefix: `/api/receivers/` + an id)
    pub path: String,
    /// answers GET (reads: safe for a controller to poll)
    pub get: bool,
    /// answers POST (acts)
    pub post: bool,
}

impl Endpoint {
    /// From a build-time catalogue row (path, get, post).
    pub fn of(rows: &[(&str, bool, bool)]) -> Vec<Endpoint> {
        rows.iter().map(|(p, g, po)| Endpoint { path: p.to_string(), get: *g, post: *po }).collect()
    }
}

/// One device a plugin made: its own instance, its own endpoints and flows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    /// stable id within the plugin (`rx1`, `pl400-3`, `da-2` …)
    pub id: String,
    /// what a person reads (`RX 1`, `PL400 3`)
    pub label: String,
    /// what it is (`receiver`, `player`, `distribution-amp`, `generator` …)
    pub kind: String,
    /// on (running / enabled) or idle
    pub on: bool,
    /// the MXL flows it writes
    pub writes: Vec<String>,
    /// the MXL flows (or streams) it reads
    pub reads: Vec<String>,
    /// the endpoints that control this one device (`/api/receivers` with `{"id":"rx1"}` → "/api/receivers#rx1")
    pub endpoints: Vec<String>,
    /// anything else worth listing (its stream's group:port, its SAP name …)
    pub extra: serde_json::Value,
}

impl Device {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id, "label": self.label, "kind": self.kind, "on": self.on,
            "writes": self.writes, "reads": self.reads, "endpoints": self.endpoints, "extra": self.extra,
        })
    }
}

/// The plugin's endpoint catalogue, written at build time by `wbs_plugin_build::endpoints()` (the plugin crate's
/// build.rs) from its own sources: `wbs_plugin::endpoints!()` inside `impl Plugin` gives `fn endpoints`.
#[macro_export]
macro_rules! endpoints {
    () => {
        fn endpoints(&self) -> Vec<$crate::Endpoint> {
            const ROWS: &[(&str, &str, bool, bool)] = include!(concat!(env!("OUT_DIR"), "/wbs_endpoints.rs"));
            let me = $crate::Plugin::name(self);
            let rows: Vec<(&str, bool, bool)> = ROWS.iter().filter(|r| r.0 == me).map(|r| (r.1, r.2, r.3)).collect();
            $crate::Endpoint::of(&rows)
        }
    };
}

fn registry() -> &'static RwLock<Vec<&'static dyn Plugin>> {
    static R: OnceLock<RwLock<Vec<&'static dyn Plugin>>> = OnceLock::new();
    // the parameter registry's own routes (/api/params) first
    R.get_or_init(|| RwLock::new(vec![&params::Params as &'static dyn Plugin]))
}

/// Plug an application in (the host does this for every application it is built with).
pub fn register(p: &'static dyn Plugin) {
    registry().write().unwrap_or_else(|e| e.into_inner()).push(p);
}

/// Every plugged-in application, in registration order.
pub fn plugins() -> Vec<&'static dyn Plugin> {
    registry().read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Start every plugin's background work.
pub fn start_all() {
    for p in plugins() {
        p.start();
        wbs_log::info("plugin", &format!("{} ready", p.name()));
    }
}

/// The first plugin that owns GET `path`.
pub fn route_get(path: &str, query: &str) -> Option<RouteResult> {
    plugins().into_iter().find_map(|p| p.get(path, query))
}

/// The first plugin that owns POST `path`.
pub fn route_post(path: &str, body: &str) -> Option<RouteResult> {
    let r = plugins().into_iter().find_map(|p| p.post(path, body));
    // the parameters this path sets are read again at once
    if r.is_some() {
        params::touched(path);
    }
    r
}

/// Every plugin's start-up words, before the port opens.
pub fn boot_all() {
    for p in plugins() {
        p.boot();
    }
}

/// `--check`: every plugin's self-test, in order. The lines to print, or the first failure (plugin name, why).
pub fn check_all() -> Result<Vec<String>, (String, String)> {
    let mut lines = Vec::new();
    for p in plugins() {
        match p.check() {
            Ok(l) if l.is_empty() => {}
            Ok(l) => lines.push(l),
            Err(e) => return Err((p.name().to_string(), e)),
        }
    }
    Ok(lines)
}

/// Is POST `path` a report some plugin keeps out of the log?
pub fn quiet_post(path: &str, body: &str) -> bool {
    plugins().into_iter().any(|p| p.quiet_post(path, body))
}

/// Every plugin, its endpoints and its devices: GET /api/plugins.
pub fn catalogue() -> serde_json::Value {
    serde_json::Value::Array(
        plugins()
            .into_iter()
            .map(|p| {
                serde_json::json!({
                    "name": p.name(),
                    "endpoints": p.endpoints().iter().map(|e| serde_json::json!({"path": e.path, "get": e.get, "post": e.post})).collect::<Vec<_>>(),
                    "devices": p.devices().iter().map(Device::json).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

/// The first plugin that owns egress `path` (/api/egress/…, a WebSocket the host sends on).
pub fn route_egress(path: &str, query: &str) -> Option<Result<Box<dyn Egress>, String>> {
    plugins().into_iter().find_map(|p| p.egress(path, query))
}

/// The first plugin that owns binary POST `path` (/api/ingest/…).
pub fn route_post_bytes(path: &str, body: &[u8]) -> Option<RouteResult> {
    plugins().into_iter().find_map(|p| p.post_bytes(path, body))
}
