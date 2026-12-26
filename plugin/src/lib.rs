// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin contract of the Ward-Beck Audio Tap (crate wbs-plugin).
//!
//! Why: each application (apps/<name>) and each module is a crate that depends only on this contract and on the
//! utilities (utils/<name>), never on another application (DOCUMENTATION.md section 4). An application plugs into
//! the host in two ways:
//!
//! - **Plugin**: its HTTP (HyperText Transfer Protocol) routes and its background start-up. It registers them with the host (`register`). The
//!   host offers each request to each plugin in turn.
//! - **Services**: what it offers the other applications (`services::provide_*`), and what it asks of them
//!   (`services::mxl()`, `services::aoip()`, ...). A service that no application provides answers with an inert
//!   default. Thus a build can leave out any application.
//!
//! This file holds the contract: the `Plugin` trait and the types that it uses. registry.rs holds the list of the
//! plugged-in plugins and sends the requests to them.

pub mod batch;
pub mod buses;
pub mod params;
pub mod path;
pub mod process;
mod registry;
pub mod reply;
pub mod rewindle;
pub mod services;
pub mod shape;
mod undo;

pub use registry::{boot_all, catalogue, check_all, drop_builtins, plugins, quiet_post, register, route_egress, route_get, route_post, route_post_bytes, start_all};
pub use reply::{json_reply, Reply, RouteResult};
/// The named thread, for the crates that depend only on this contract. Why: the CM444 SPREAD groups threads by name.
pub use wbs_common::spawn_named;

/// The plugins that are a control protocol or a finder of other devices, not a module of the Tap.
///
/// Why: the user (2026-12-17: "control protocols only pass on real data not data from others", "none contain
/// eachothers", "just the modules", "conversion can happen but only via the patching of the scratch logic"). Each
/// protocol serves the Tap's modules only: never another protocol, never what a finder heard from other devices (two
/// Taps would echo each other, a feedback cascade). Another device's data goes on only through LOGIC's Scratch blocks.
pub const PROTOCOLS: &[&str] = &[
    "is04", "is05", "is07", "is12", "bcp008", "st2138", "ember", "snmp", "osc", "rpc", "aes70", "midi", "nmos", "discovery",
    "params",
];

/// Tells if plugin `name` is a control protocol or a finder (PROTOCOLS).
pub fn is_protocol(name: &str) -> bool {
    PROTOCOLS.contains(&name)
}

/// Tells if a protocol makes plugin `name` a device: each module, and `bcp008` for its own monitors (the status of the
/// Tap's own receivers and senders, NMOS (Networked Media Open Specifications) BCP-008). Not a registry route ("params", a name with / . or a space).
pub fn device_served(name: &str) -> bool {
    !name.contains(['/', '.', ' ']) && (!is_protocol(name) || name == "bcp008")
}

/// Tells if a protocol serves the API (Application Programming Interface) replies of plugin `name` (its endpoint objects): the modules' only. Why: a
/// protocol's or a finder's reply holds what other devices said.
pub fn endpoints_served(name: &str) -> bool {
    device_served(name) && !is_protocol(name)
}

/// One application plugged into the host. All methods have a default, so a plugin implements only what it needs.
///
/// Why: the host knows the applications only through this trait. Thus a module goes in or out of the Tap without a
/// change to the host.
pub trait Plugin: Send + Sync {
    /// The short name, for the log and the diagnostics report.
    fn name(&self) -> &'static str;
    /// Starts the background work, after all plugins are registered and all services are provided.
    fn start(&self) {}
    /// Answers GET `path` (`query` is the raw query string). Gives Some(answer) if this plugin owns the route.
    fn get(&self, _path: &str, _query: &str) -> Option<RouteResult> {
        None
    }
    /// Answers POST `path` with its body. Gives Some(answer) if this plugin owns the route.
    fn post(&self, _path: &str, _body: &str) -> Option<RouteResult> {
        None
    }
    /// Answers POST `path` with a binary body. Gives Some(answer) if this plugin owns the route.
    /// The host sends /api/ingest/… here: audio from the page, many times each second. The host does not read it as
    /// text and does not log it.
    fn post_bytes(&self, _path: &str, _body: &[u8]) -> Option<RouteResult> {
        None
    }
    /// Answers GET `path` upgraded to a WebSocket on which the Tap sends. The host sends /api/egress/… here: audio
    /// to the page (XTM (Ward-Beck XTM console) #83). Gives Some(the source of the messages) if this plugin owns the route, Some(Err) if it
    /// owns the route but refuses.
    fn egress(&self, _path: &str, _query: &str) -> Option<Result<Box<dyn Egress>, String>> {
        None
    }
    /// Prints the start-up text of this plugin, before the port opens (the banner of the diagnostics).
    fn boot(&self) {}
    /// Runs the self-test of this plugin for `--check`. Gives Ok(a line for the report, or "" for none) or
    /// Err(the cause of the failure).
    fn check(&self) -> Result<String, String> {
        Ok(String::new())
    }
    /// Tells if a POST is a report, not a change (the lamps of the pages as IS-07 tallies). The host does not log it.
    fn quiet_post(&self, _path: &str, _body: &str) -> bool {
        false
    }
    /// Gives the HTTP endpoints that this plugin answers (its own catalogue: `endpoints!()` writes it from the
    /// sources of the plugin at build time). NMOS IS-12, the diagnostics and /api/plugins read it. Thus no crate
    /// reads the sources of a different crate.
    fn endpoints(&self) -> Vec<Endpoint> {
        Vec::new()
    }
    /// Gives the devices that this plugin made (a receiver, a cart player, a DA …), in their current state.
    fn devices(&self) -> Vec<Device> {
        Vec::new()
    }
}

/// One message of an egress WebSocket. Why: an Egress source gives text, audio, or nothing yet.
pub enum EgressMsg {
    /// A text message (JSON (JavaScript Object Notation): what follows).
    Text(String),
    /// A binary message (audio).
    Binary(Vec<u8>),
    /// Nothing yet. The host looks at the socket and asks again.
    Idle,
}

/// The source of the messages of an egress WebSocket (Plugin::egress). The host drops it when the page closes.
///
/// Why: the host owns the socket, and the plugin owns the audio. This trait joins them.
pub trait Egress: Send {
    /// Gives the next message, in approximately 50 milliseconds (Idle when there is none yet). None: the stream is at its end.
    fn next(&mut self) -> Option<EgressMsg>;
}

/// One HTTP endpoint of a plugin. Why: NMOS IS-12, the diagnostics and GET /api/plugins list them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// `/api/…` (a path that ends in `/` is a prefix: `/api/receivers/` + an id)
    pub path: String,
    /// answers GET (reads: safe for a controller to poll)
    pub get: bool,
    /// answers POST (acts)
    pub post: bool,
}

impl Endpoint {
    /// Makes the endpoints from the build-time catalogue rows (path, get, post). Why: the `endpoints!` macro calls it.
    pub fn of(rows: &[(&str, bool, bool)]) -> Vec<Endpoint> {
        rows.iter().map(|(path, get, post)| Endpoint { path: path.to_string(), get: *get, post: *post }).collect()
    }
}

/// One device that a plugin made: its own instance, its own endpoints and flows.
///
/// Why: NMOS, the diagnostics and GET /api/plugins list each receiver, player and DA as a device.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    /// stable id in the plugin (`rx1`, `pl400-3`, `da-2` …)
    pub id: String,
    /// what a person reads (`RX 1`, `PL400 3`)
    pub label: String,
    /// the type (`receiver`, `player`, `distribution-amp`, `generator` …)
    pub kind: String,
    /// on (running / enabled) or idle
    pub on: bool,
    /// the MXL (Media eXchange Layer) flows it writes
    pub writes: Vec<String>,
    /// the MXL flows (or streams) it reads
    pub reads: Vec<String>,
    /// the endpoints that control this one device (`/api/receivers` with `{"id":"rx1"}` → "/api/receivers#rx1")
    pub endpoints: Vec<String>,
    /// other data for the list (the group:port of its stream, its SAP (Session Announcement Protocol) name …)
    pub extra: serde_json::Value,
}

impl Device {
    /// Gives the device as JSON. Why: GET /api/plugins and the protocol plugins list it.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id, "label": self.label, "kind": self.kind, "on": self.on,
            "writes": self.writes, "reads": self.reads, "endpoints": self.endpoints, "extra": self.extra,
        })
    }
}

/// Gives `fn endpoints` inside `impl Plugin`: the endpoint catalogue of the plugin. `wbs_plugin_build::endpoints()`
/// (in the build.rs of the plugin crate) writes the catalogue from the sources of the crate at build time.
///
/// Why: each plugin lists its endpoints with one line, and the list is always the same as the code.
#[macro_export]
macro_rules! endpoints {
    () => {
        fn endpoints(&self) -> Vec<$crate::Endpoint> {
            const ROWS: &[(&str, &str, bool, bool)] = include!(concat!(env!("OUT_DIR"), "/wbs_endpoints.rs"));
            let me = $crate::Plugin::name(self);
            let rows: Vec<(&str, bool, bool)> = ROWS.iter().filter(|row| row.0 == me).map(|row| (row.1, row.2, row.3)).collect();
            $crate::Endpoint::of(&rows)
        }
    };
}

#[cfg(test)]
mod protocol_tests {
    /// Just the modules: a protocol serves a module, never another protocol or a finder; bcp008 its own monitors only.
    #[test]
    fn protocols_serve_just_the_modules() {
        use super::{device_served, endpoints_served};
        for module in ["faders", "coms", "programme", "codec"] {
            assert!(device_served(module) && endpoints_served(module), "{module}");
        }
        for protocol in ["is04", "is05", "is07", "is12", "st2138", "ember", "snmp", "osc", "rpc", "nmos", "discovery", "params", "a/b"] {
            assert!(!device_served(protocol) && !endpoints_served(protocol), "{protocol}");
        }
        assert!(device_served("bcp008") && !endpoints_served("bcp008"), "its own monitors, not its reply");
    }
}
