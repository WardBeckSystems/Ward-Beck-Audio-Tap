// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The other racks as a rack process sees them: the hooks of wbs_plugin::process (a route or a hop that no plugin of
//! this rack has), and in the master rack a stand-in plugin for each plugin of another rack, with its parameters.
//!
//! Why: the plugins call `route_get`, `route_post`, `path::hop`, `plugins()` and the parameter registry as in one
//! process (docs/PROCESSES.md §3). The master rack holds the registry and the catalogue: its IS-12, Ember+, ST 2138,
//! SNMP (Simple Network Management Protocol) and BCP-008 list every plugin and read every parameter, so they need the plugins of the other racks too.
//!
//! Why a separate file: the view of the other racks is one job; child.rs serves this rack's own side.

use std::collections::{BTreeSet, HashMap};
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::client::{self, Response};
use super::UNROUTED;
use wbs_plugin::path::Hop;
use wbs_plugin::process::Call;
use wbs_plugin::{Device, Endpoint, Plugin, Reply, RouteResult};

/// The header that names the command that a call is a part of ("" for none).
pub const WITHIN: &str = "X-WBS-Within";

/// The longest wait for an answer of another rack. Why: a STATEBASE long poll holds 30 seconds.
const ANSWER: Duration = Duration::from_secs(65);

/// Gives the supervisor's address (WBS_RACK_SUPERVISOR). Why: every call to another rack goes through it.
fn supervisor() -> Option<SocketAddr> {
    static ADDRESS: OnceLock<Option<SocketAddr>> = OnceLock::new();
    *ADDRESS.get_or_init(|| std::env::var("WBS_RACK_SUPERVISOR").ok().and_then(|address| address.to_socket_addrs().ok()).and_then(|mut addresses| addresses.next()))
}

/// Sends one request to the supervisor's /__rack/…, marked with this rack. Why: all calls of this file use it.
pub fn call(method: &str, target: &str, mut headers: Vec<(String, String)>, body: &[u8]) -> Result<Response, String> {
    let address = supervisor().ok_or("no supervisor (WBS_RACK_SUPERVISOR)")?;
    headers.push(("X-WBS-Rack-From".into(), super::rack().unwrap_or("").to_string()));
    client::request(address, method, target, &headers, body, ANSWER)
}

/// Turns the answer of another rack into the route result of a plugin: UNROUTED → None (no plugin owns it),
/// X-WBS-Error → Err (the route failed there), JSON (JavaScript Object Notation) → Reply::Json, no body → Reply::Empty, else Reply::Raw.
///
/// Why: a plugin (the parameter registry's reply_value, LOGIC) reads the result as if the plugin were in its own
/// process.
pub fn to_result(response: Response) -> Option<RouteResult> {
    if response.header(UNROUTED).is_some() {
        return None;
    }
    if let Some(route_error) = response.header("X-WBS-Error") {
        return Some(Err(route_error.to_string()));
    }
    let content_type = response.header("Content-Type").unwrap_or("").to_ascii_lowercase();
    Some(Ok(if content_type.starts_with("application/json") {
        Reply::Json(response.status, response.body)
    } else if response.body.is_empty() && !response.headers.iter().any(|(key, _)| key.eq_ignore_ascii_case("Content-Type")) {
        Reply::Empty(response.status)
    } else {
        let keep = response.headers.into_iter().filter(|(key, _)| !["content-length", "connection", "keep-alive"].iter().any(|dropped| key.eq_ignore_ascii_case(dropped))).collect();
        Reply::Raw(response.status, keep, response.body)
    }))
}

/// Gives the method and target headers of a call, and the command that it is a part of (wbs_plugin::command), so that the
/// other process does not write it into the command journal again. Why: /__rack/route and /__rack/call read them.
fn call_headers(route_call: &Call, client: &str) -> (Vec<(String, String)>, Vec<u8>) {
    let (method, target, body) = match route_call {
        Call::Get { path, query } => ("GET", if query.is_empty() { path.to_string() } else { format!("{path}?{query}") }, Vec::new()),
        Call::Post { path, body } => ("POST", path.to_string(), body.as_bytes().to_vec()),
        Call::PostBytes { path, body } => ("BYTES", path.to_string(), body.to_vec()),
    };
    let within = wbs_plugin::command::current().unwrap_or("").to_string();
    (vec![("X-WBS-Method".into(), method.into()), ("X-WBS-Target".into(), target), ("X-WBS-Client".into(), client.to_string()), (WITHIN.into(), within)], body)
}

/// The route hook (wbs_plugin::process::provide_remote): asks the supervisor for the rack that owns the route.
/// Why: LOGIC, MIDI (Musical Instrument Digital Interface), COMS, the faders … call routes of other racks with
/// route_get / route_post.
pub fn route(route_call: &Call, client: &str) -> Option<RouteResult> {
    let (headers, body) = call_headers(route_call, client);
    match call("POST", "/__rack/route", headers, &body) {
        Ok(response) => to_result(response),
        Err(call_error) => Some(Err(format!("rack call: {call_error}"))),
    }
}

/// The birth hook (wbs_mxl::provide_remote_birth): asks the supervisor to have the writer of `flow` give it its ring.
/// Why: rings on want across the processes (docs/PROCESSES.md §3); wbs_mxl calls it on a thread of its own. The
/// supervisor answers {queued} at once and searches on its birth lane (#39); the answer is not read here.
pub fn birth(flow: &str) {
    let _ = call("GET", &format!("/__rack/birth?flow={}", super::percent_encode(flow)), Vec::new(), b"");
}

/// The wake hook (wbs_plugin::process::provide_wake): asks the supervisor to start the worker process of the worker
/// `kind` number `number` of `crate_name` (a lazy one, racks.toml). Gives true when it runs or starts now.
/// Why: Ward-Beck-Audio-Tap#38: the lazy workers start on their plugin's first want.
pub fn wake(crate_name: &str, kind: &str, number: u32) -> bool {
    let Some(rack) = super::plan::worker_rack(crate_name, kind, number) else { return false };
    call("GET", &format!("/__rack/wake?rack={}", super::percent_encode(rack)), Vec::new(), b"").is_ok_and(|response| response.status == 200 && response.json()["running"] == true)
}

/// The sleep hook (wbs_plugin::process::provide_sleep): asks the supervisor to stop the lazy worker process of the
/// worker `kind` number `number` of `crate_name` until its next want. Gives true when the supervisor took it.
/// Why: Ward-Beck-Audio-Tap#38: a worker that lost its last want must not run on.
pub fn sleep(crate_name: &str, kind: &str, number: u32) -> bool {
    let Some(rack) = super::plan::worker_rack(crate_name, kind, number) else { return false };
    call("GET", &format!("/__rack/sleep?rack={}", super::percent_encode(rack)), Vec::new(), b"").is_ok_and(|response| response.status == 200)
}

/// The hops of other racks that this rack asked for in the last 2 seconds (None = no rack makes the flow).
/// Why: the signal map walks each flow; the AES67 SDP (Session Description Protocol) walks a chain each time it is made.
fn hops() -> &'static Mutex<HashMap<String, (Instant, Option<Hop>)>> {
    static HOPS: OnceLock<Mutex<HashMap<String, (Instant, Option<Hop>)>>> = OnceLock::new();
    HOPS.get_or_init(Default::default)
}

/// The signal-path hook (wbs_plugin::process::provide_remote_hop): the hop of a flow of another rack.
/// Why: the AES67 SDP, the signal map and COMS / NDI (Network Device Interface) upstream walks go through all racks,
/// as in one process.
pub fn hop(flow: &str) -> Option<Hop> {
    if let Some((asked_at, cached)) = hops().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(flow) {
        if asked_at.elapsed() < Duration::from_secs(2) {
            return cached.clone();
        }
    }
    let found = call("GET", &format!("/__rack/hop?flow={}", super::percent_encode(flow)), Vec::new(), b"").ok().and_then(|response| Hop::from_json(&response.json()));
    let mut cache = hops().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.len() > 4096 {
        cache.clear();
    }
    cache.insert(flow.to_string(), (Instant::now(), found.clone()));
    found
}

/// A plugin of another rack, as the master rack lists it: its name, endpoints and devices; a GET or POST to one of
/// its endpoints goes to that plugin in its rack. Why: see the file comment.
struct Stub {
    name: &'static str,
    rack: &'static str,
    endpoints: Vec<Endpoint>,
}

impl Stub {
    /// Tells if `path` is one of the stand-in's endpoints (exact, or under it). Why: only those go to its rack, so
    /// the registry's walk over all plugins does not call every rack for every path.
    fn claims(&self, path: &str) -> bool {
        self.endpoints.iter().any(|endpoint| super::table::score(&endpoint.path, path) > 0)
    }
    /// Calls the plugin in its rack (/__rack/call with its name). Why: get, post and post_bytes use it.
    fn forward(&self, route_call: &Call) -> Option<RouteResult> {
        let (mut headers, body) = call_headers(route_call, &wbs_plugin::rewindle::client().name);
        headers.push(("X-WBS-Plugin".into(), self.name.to_string()));
        match call("POST", &format!("/__rack/to/{}/call", self.rack), headers, &body) {
            Ok(response) => to_result(response),
            Err(call_error) => Some(Err(format!("rack {}: {call_error}", self.rack))),
        }
    }
}

impl Plugin for Stub {
    fn name(&self) -> &'static str {
        self.name
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        self.claims(path).then(|| self.forward(&Call::Get { path, query })).flatten()
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        self.claims(path).then(|| self.forward(&Call::Post { path, body })).flatten()
    }
    fn post_bytes(&self, path: &str, body: &[u8]) -> Option<RouteResult> {
        self.claims(path).then(|| self.forward(&Call::PostBytes { path, body })).flatten()
    }
    fn endpoints(&self) -> Vec<Endpoint> {
        self.endpoints.clone()
    }
    fn devices(&self) -> Vec<Device> {
        let Ok(response) = call("GET", &format!("/__rack/to/{}/devices?plugin={}", self.rack, super::percent_encode(self.name)), Vec::new(), b"") else { return Vec::new() };
        response.json().as_array().map(|devices| devices.iter().map(device_of).collect()).unwrap_or_default()
    }
}

/// Makes a Device from its JSON (Device::json). Why: the stand-in lists the devices of its plugin.
fn device_of(device: &serde_json::Value) -> Device {
    let text = |key: &str| device[key].as_str().unwrap_or("").to_string();
    let list = |key: &str| device[key].as_array().map(|items| items.iter().filter_map(|item| item.as_str().map(String::from)).collect()).unwrap_or_default();
    Device { id: text("id"), label: text("label"), kind: text("kind"), on: device["on"].as_bool().unwrap_or(false), writes: list("writes"), reads: list("reads"), endpoints: list("endpoints"), extra: device["extra"].clone() }
}

/// The names of the stand-ins in this process. Why: `locals` leaves them out.
fn stubs() -> &'static Mutex<BTreeSet<&'static str>> {
    static STUBS: OnceLock<Mutex<BTreeSet<&'static str>>> = OnceLock::new();
    STUBS.get_or_init(Default::default)
}

/// Gives the plugins of this rack itself (no stand-ins). Why: a rack answers a forwarded request only with its own
/// plugins; a stand-in would send it back out.
pub fn locals() -> Vec<&'static dyn Plugin> {
    let substitutes = stubs().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    wbs_plugin::plugins().into_iter().filter(|plugin| !substitutes.contains(plugin.name())).collect()
}

/// Tells if the process `rack` has plugins: `master_sync` waits for it. A worker process has none.
/// Why: a lazy worker sleeps until its first want (racks.toml `lazy`), so "all up" never came: each process read the
/// whole table each 2 seconds for ever, 60 processes, half of an idle Tap (Ward-Beck-Audio-Tap#38).
fn has_plugins(rack: &str) -> bool {
    super::plan::worker_of(rack).is_none()
}

/// Runs in each plugin process: each 2 seconds until all processes with plugins are up, it reads the supervisor's table
/// and adds a stand-in for each new plugin of another process. In the master it goes on each 10 seconds, and also reads the new
/// parameter declarations of each process into the registry (then starts the registry's reader if it did not run yet).
/// Elsewhere it ends when all processes with plugins are up (the plugins of a process never change while the Tap runs).
///
/// Why: the registry and the catalogue of the master must hold the whole Tap, and the protocol plugins in their own
/// processes (IS-12, ST 2138, SNMP, Ember+, BCP-008, NDI) list every plugin with `wbs_plugin::plugins()` (see the file
/// comment). The lists only grow; a process that restarts declares the same parameters again, and `declare` keeps the
/// first.
pub fn master_sync() {
    let me = super::rack().unwrap_or("");
    let master = super::plan::is_master(me);
    let mut read_to: HashMap<String, usize> = HashMap::new();
    loop {
        let table = call("GET", "/__rack/table", Vec::new(), b"").map(|response| response.json()).unwrap_or_default();
        let mut all_up = true;
        let mut added = 0usize;
        for rack_entry in table["racks"].as_array().cloned().unwrap_or_default() {
            let rack = rack_entry["name"].as_str().unwrap_or("").to_string();
            if rack == me || rack.is_empty() {
                continue;
            }
            if !rack_entry["up"].as_bool().unwrap_or(false) {
                all_up &= !has_plugins(&rack);
                continue;
            }
            let rack_name: &'static str = intern(&rack);
            for plugin in rack_entry["plugins"].as_array().cloned().unwrap_or_default() {
                let name = plugin["name"].as_str().unwrap_or("");
                if name.is_empty() || wbs_plugin::plugins().iter().any(|present| present.name() == name) {
                    continue;
                }
                let endpoints = super::supervisor::endpoints_of(&plugin["endpoints"]);
                let name = intern(name);
                stubs().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(name);
                wbs_plugin::register(Box::leak(Box::new(Stub { name, rack: rack_name, endpoints })));
                added += 1;
            }
            if !master {
                continue;
            }
            let from = read_to.get(&rack).copied().unwrap_or(0);
            if let Ok(parameters_response) = call("GET", &format!("/__rack/to/{rack}/params?from={from}"), Vec::new(), b"") {
                let parameters = parameters_response.json();
                let count = parameters["count"].as_u64().unwrap_or(0) as usize;
                let list: Vec<wbs_plugin::params::Parameter> = parameters["params"].as_array().map(|declared| declared.iter().filter_map(wbs_plugin::params::Parameter::from_json).collect()).unwrap_or_default();
                if !list.is_empty() {
                    wbs_plugin::params::declare(list);
                }
                read_to.insert(rack, if count < from { 0 } else { count });
            }
        }
        if added > 0 && master {
            wbs_log::information("processes", &format!("master: {added} plugins of other processes listed"));
        }
        if !master && all_up {
            return;
        }
        // The registry's reader starts only with parameters; they may have come only now.
        if let Some(registry) = wbs_plugin::plugins().into_iter().find(|plugin| plugin.name() == "params") {
            registry.start();
        }
        std::thread::sleep(if all_up { Duration::from_secs(10) } else { Duration::from_secs(2) });
        if wbs_common::is_shutting_down() {
            return;
        }
    }
}

/// Gives a `&'static str` for a rack or plugin name (one leak for each name). Why: Plugin::name is `&'static str`.
fn intern(name: &str) -> &'static str {
    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut names = NAMES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(interned) = names.get(name) {
        return interned;
    }
    let interned: &'static str = Box::leak(name.to_string().into_boxed_str());
    names.insert(interned);
    interned
}
