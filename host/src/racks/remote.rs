// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The other racks as a rack process sees them: the hooks of wbs_plugin::process (a route or a hop that no plugin of
//! this rack has), and in the master rack a stand-in plugin for each plugin of another rack, with its parameters.
//!
//! Why: the plugins call `route_get`, `route_post`, `path::hop`, `plugins()` and the parameter registry as in one
//! process (docs/PROCESSES.md §3). The master rack holds the registry and the catalogue: its IS-12, Ember+, ST 2138,
//! SNMP and BCP-008 list every plugin and read every parameter, so they need the plugins of the other racks too.
//!
//! Why a separate file: the view of the other racks is one job; child.rs serves this rack's own side.

use std::collections::{BTreeSet, HashMap};
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::client::{self, Resp};
use super::{UNROUTED};
use wbs_plugin::path::Hop;
use wbs_plugin::process::Call;
use wbs_plugin::{Device, Endpoint, Plugin, Reply, RouteResult};

/// The longest wait for an answer of another rack. Why: a STATEBASE long poll holds 30 s.
const ANSWER: Duration = Duration::from_secs(65);

/// Gives the supervisor's address (WBS_RACK_SUPERVISOR). Why: every call to another rack goes through it.
fn supervisor() -> Option<SocketAddr> {
    static A: OnceLock<Option<SocketAddr>> = OnceLock::new();
    *A.get_or_init(|| std::env::var("WBS_RACK_SUPERVISOR").ok().and_then(|a| a.to_socket_addrs().ok()).and_then(|mut i| i.next()))
}

/// Sends one request to the supervisor's /__rack/…, marked with this rack. Why: all calls of this file use it.
pub fn call(method: &str, target: &str, mut headers: Vec<(String, String)>, body: &[u8]) -> Result<Resp, String> {
    let addr = supervisor().ok_or("no supervisor (WBS_RACK_SUPERVISOR)")?;
    headers.push(("X-WBS-Rack-From".into(), super::rack().unwrap_or("").to_string()));
    client::request(addr, method, target, &headers, body, ANSWER)
}

/// Turns the answer of another rack into the route result of a plugin: UNROUTED → None (no plugin owns it),
/// X-WBS-Error → Err (the route failed there), JSON → Reply::Json, no body → Reply::Empty, else Reply::Raw.
///
/// Why: a plugin (params::reply_value, LOGIC) reads the result as if the plugin were in its own process.
pub fn to_result(r: Resp) -> Option<RouteResult> {
    if r.header(UNROUTED).is_some() {
        return None;
    }
    if let Some(e) = r.header("X-WBS-Error") {
        return Some(Err(e.to_string()));
    }
    let ty = r.header("Content-Type").unwrap_or("").to_ascii_lowercase();
    Some(Ok(if ty.starts_with("application/json") {
        Reply::Json(r.status, r.body)
    } else if r.body.is_empty() && !r.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("Content-Type")) {
        Reply::Empty(r.status)
    } else {
        let keep = r.headers.into_iter().filter(|(k, _)| !["content-length", "connection", "keep-alive"].iter().any(|d| k.eq_ignore_ascii_case(d))).collect();
        Reply::Raw(r.status, keep, r.body)
    }))
}

/// Gives the method and target headers of a call. Why: /__rack/route and /__rack/call read them.
fn call_headers(c: &Call, client: &str) -> (Vec<(String, String)>, Vec<u8>) {
    let (m, target, body) = match c {
        Call::Get { path, query } => ("GET", if query.is_empty() { path.to_string() } else { format!("{path}?{query}") }, Vec::new()),
        Call::Post { path, body } => ("POST", path.to_string(), body.as_bytes().to_vec()),
        Call::PostBytes { path, body } => ("BYTES", path.to_string(), body.to_vec()),
    };
    (vec![("X-WBS-Method".into(), m.into()), ("X-WBS-Target".into(), target), ("X-WBS-Client".into(), client.to_string())], body)
}

/// The route hook (wbs_plugin::process::provide_remote): asks the supervisor for the rack that owns the route.
/// Why: LOGIC, MIDI, COMS, the faders … call routes of other racks with route_get / route_post.
pub fn route(c: &Call, client: &str) -> Option<RouteResult> {
    let (headers, body) = call_headers(c, client);
    match call("POST", "/__rack/route", headers, &body) {
        Ok(r) => to_result(r),
        Err(e) => Some(Err(format!("rack call: {e}"))),
    }
}

/// The birth hook (wbs_mxl::provide_remote_birth): asks the supervisor to have the writer of `flow` give it its ring.
/// Why: rings on want across the processes (docs/PROCESSES.md §3); wbs_mxl calls it on a thread of its own. The
/// supervisor answers {queued} at once and searches on its birth lane (#39); the answer is not read here.
pub fn birth(flow: &str) {
    let _ = call("GET", &format!("/__rack/birth?flow={}", super::enc(flow)), Vec::new(), b"");
}

/// The wake hook (wbs_plugin::process::provide_wake): asks the supervisor to start the worker process of the worker
/// `kind` number `n` of `krate` (a lazy one, racks.toml). Gives true when it runs or starts now.
/// Why: Ward-Beck-Audio-Tap#38: the lazy workers start on their plugin's first want.
pub fn wake(krate: &str, kind: &str, n: u32) -> bool {
    let Some(rack) = super::plan::worker_rack(krate, kind, n) else { return false };
    call("GET", &format!("/__rack/wake?rack={}", super::enc(rack)), Vec::new(), b"").is_ok_and(|r| r.status == 200 && r.json()["running"] == true)
}

/// The sleep hook (wbs_plugin::process::provide_sleep): asks the supervisor to stop the lazy worker process of the
/// worker `kind` number `n` of `krate` until its next want. Gives true when the supervisor took it.
/// Why: Ward-Beck-Audio-Tap#38: a worker that lost its last want must not run on.
pub fn sleep(krate: &str, kind: &str, n: u32) -> bool {
    let Some(rack) = super::plan::worker_rack(krate, kind, n) else { return false };
    call("GET", &format!("/__rack/sleep?rack={}", super::enc(rack)), Vec::new(), b"").is_ok_and(|r| r.status == 200)
}

/// The hops of other racks that this rack asked for in the last 2 s (None = no rack makes the flow).
/// Why: the signal map walks each flow; the AES67 SDP walks a chain each time it is made.
fn hops() -> &'static Mutex<HashMap<String, (Instant, Option<Hop>)>> {
    static H: OnceLock<Mutex<HashMap<String, (Instant, Option<Hop>)>>> = OnceLock::new();
    H.get_or_init(Default::default)
}

/// The signal-path hook (wbs_plugin::process::provide_remote_hop): the hop of a flow of another rack.
/// Why: the AES67 SDP, the signal map and COMS / NDI upstream walks go through all racks, as in one process.
pub fn hop(flow: &str) -> Option<Hop> {
    if let Some((t, h)) = hops().lock().unwrap_or_else(|e| e.into_inner()).get(flow) {
        if t.elapsed() < Duration::from_secs(2) {
            return h.clone();
        }
    }
    let h = call("GET", &format!("/__rack/hop?flow={}", super::enc(flow)), Vec::new(), b"").ok().and_then(|r| Hop::from_json(&r.json()));
    let mut m = hops().lock().unwrap_or_else(|e| e.into_inner());
    if m.len() > 4096 {
        m.clear();
    }
    m.insert(flow.to_string(), (Instant::now(), h.clone()));
    h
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
        self.endpoints.iter().any(|e| super::table::score(&e.path, path) > 0)
    }
    /// Calls the plugin in its rack (/__rack/call with its name). Why: get, post and post_bytes use it.
    fn forward(&self, c: &Call) -> Option<RouteResult> {
        let (mut headers, body) = call_headers(c, &wbs_plugin::rewindle::client().name);
        headers.push(("X-WBS-Plugin".into(), self.name.to_string()));
        match call("POST", &format!("/__rack/to/{}/call", self.rack), headers, &body) {
            Ok(r) => to_result(r),
            Err(e) => Some(Err(format!("rack {}: {e}", self.rack))),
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
        let Ok(r) = call("GET", &format!("/__rack/to/{}/devices?plugin={}", self.rack, super::enc(self.name)), Vec::new(), b"") else { return Vec::new() };
        r.json().as_array().map(|a| a.iter().map(device_of).collect()).unwrap_or_default()
    }
}

/// Makes a Device from its JSON (Device::json). Why: the stand-in lists the devices of its plugin.
fn device_of(v: &serde_json::Value) -> Device {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let list = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    Device { id: s("id"), label: s("label"), kind: s("kind"), on: v["on"].as_bool().unwrap_or(false), writes: list("writes"), reads: list("reads"), endpoints: list("endpoints"), extra: v["extra"].clone() }
}

/// The names of the stand-ins in this process. Why: `locals` leaves them out.
fn stubs() -> &'static Mutex<BTreeSet<&'static str>> {
    static S: OnceLock<Mutex<BTreeSet<&'static str>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Gives the plugins of this rack itself (no stand-ins). Why: a rack answers a forwarded request only with its own
/// plugins; a stand-in would send it back out.
pub fn locals() -> Vec<&'static dyn Plugin> {
    let s = stubs().lock().unwrap_or_else(|e| e.into_inner()).clone();
    wbs_plugin::plugins().into_iter().filter(|p| !s.contains(p.name())).collect()
}

/// Tells if the process `rack` has plugins: `master_sync` waits for it. A worker process has none.
/// Why: a lazy worker sleeps until its first want (racks.toml `lazy`), so "all up" never came: each process read the
/// whole table each 2 s for ever, 60 processes, half of an idle Tap (Ward-Beck-Audio-Tap#38).
fn has_plugins(rack: &str) -> bool {
    super::plan::worker_of(rack).is_none()
}

/// Runs in each plugin process: each 2 s until all processes with plugins are up, it reads the supervisor's table and adds a
/// stand-in for each new plugin of another process. In the master it goes on each 10 s, and also reads the new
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
        let t = call("GET", "/__rack/table", Vec::new(), b"").map(|r| r.json()).unwrap_or_default();
        let mut all_up = true;
        let mut added = 0usize;
        for r in t["racks"].as_array().cloned().unwrap_or_default() {
            let rack = r["name"].as_str().unwrap_or("").to_string();
            if rack == me || rack.is_empty() {
                continue;
            }
            if !r["up"].as_bool().unwrap_or(false) {
                all_up &= !has_plugins(&rack);
                continue;
            }
            let rack_s: &'static str = intern(&rack);
            for p in r["plugins"].as_array().cloned().unwrap_or_default() {
                let name = p["name"].as_str().unwrap_or("");
                if name.is_empty() || wbs_plugin::plugins().iter().any(|q| q.name() == name) {
                    continue;
                }
                let endpoints = super::supervisor::endpoints_of(&p["endpoints"]);
                let name = intern(name);
                stubs().lock().unwrap_or_else(|e| e.into_inner()).insert(name);
                wbs_plugin::register(Box::leak(Box::new(Stub { name, rack: rack_s, endpoints })));
                added += 1;
            }
            if !master {
                continue;
            }
            let from = read_to.get(&rack).copied().unwrap_or(0);
            if let Ok(pr) = call("GET", &format!("/__rack/to/{rack}/params?from={from}"), Vec::new(), b"") {
                let v = pr.json();
                let count = v["count"].as_u64().unwrap_or(0) as usize;
                let list: Vec<wbs_plugin::params::Param> = v["params"].as_array().map(|a| a.iter().filter_map(wbs_plugin::params::Param::from_json).collect()).unwrap_or_default();
                if !list.is_empty() {
                    wbs_plugin::params::declare(list);
                }
                read_to.insert(rack, if count < from { 0 } else { count });
            }
        }
        if added > 0 && master {
            wbs_log::info("processes", &format!("master: {added} plugins of other processes listed"));
        }
        if !master && all_up {
            return;
        }
        // The registry's reader starts only with parameters; they may have come only now.
        if let Some(p) = wbs_plugin::plugins().into_iter().find(|p| p.name() == "params") {
            p.start();
        }
        std::thread::sleep(if all_up { Duration::from_secs(10) } else { Duration::from_secs(2) });
        if wbs_common::is_shutting_down() {
            return;
        }
    }
}

/// Gives a `&'static str` for a rack or plugin name (one leak for each name). Why: Plugin::name is `&'static str`.
fn intern(s: &str) -> &'static str {
    static N: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut n = N.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(x) = n.get(s) {
        return x;
    }
    let x: &'static str = Box::leak(s.to_string().into_boxed_str());
    n.insert(x);
    x
}
