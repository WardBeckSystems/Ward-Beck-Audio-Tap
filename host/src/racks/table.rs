// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The supervisor's table of the racks: each rack's process, port and catalogue, and who owns which route.
//!
//! Why a separate file: the state of the racks is one job. supervisor.rs writes it (start, ready, stop), forward.rs
//! reads it to send each request to its rack.
//!
//! The owner of a path comes from the endpoint catalogue of each plugin (wbs_plugin::endpoints!(), reported by its
//! rack at start): an exact path first, then the longest prefix (`/api/mxl` owns `/api/mxl/flow/<id>/levels`). A
//! catalogue is made from the sources, so it can miss a route or name one that is not its own: a rack that does not
//! own a route answers UNROUTED and forward.rs asks the next rack; the rack that answers is kept for the path.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::Instant;

/// One rack process, as the supervisor knows it. Why: GET /api/racks and the forwarding read it.
#[derive(Clone, Debug)]
pub struct Rack {
    pub name: &'static str,
    /// the private port of the process (None while it starts or restarts)
    pub port: Option<u16>,
    pub pid: Option<u32>,
    /// the start of the current process
    pub started: Option<Instant>,
    /// the number of restarts after a stop that nobody asked for
    pub restarts: u32,
    /// the exit of the last process ("exit 101", "signal 9") and its time (unix s)
    pub last_exit: Option<(String, f64)>,
    /// each plugin of the rack and its endpoints
    pub plugins: Vec<(String, Vec<wbs_plugin::Endpoint>)>,
    /// the services that a plugin of the rack provides ("mxl", "patchbay" …)
    pub services: Vec<String>,
    /// the version of the process's binary (its catalogue) and the binary's file (inode): during a rolling upgrade
    /// the old and the new show side by side (roll.rs)
    pub version: String,
    pub binary: u64,
    /// true while a rolling upgrade stops this process and starts its new one (roll.rs): a request waits for it
    pub rolling: bool,
}

/// Gives the table. Why: one lock for the state of all racks.
fn table() -> &'static RwLock<Vec<Rack>> {
    static T: OnceLock<RwLock<Vec<Rack>>> = OnceLock::new();
    T.get_or_init(|| {
        RwLock::new(
            super::plan::racks()
                .into_iter()
                .map(|name| Rack { name, port: None, pid: None, started: None, restarts: 0, last_exit: None, plugins: Vec::new(), services: Vec::new(), version: String::new(), binary: 0, rolling: false })
                .collect(),
        )
    })
}

/// Gives a copy of the table. Why: readers must not hold the lock while they forward.
pub fn all() -> Vec<Rack> {
    table().read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Changes the entry of `rack` with `f`. Why: supervisor.rs records start, ready and exit.
pub fn update(rack: &str, f: impl FnOnce(&mut Rack)) {
    if let Some(r) = table().write().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|r| r.name == rack) {
        f(r);
    }
    learned().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Gives the private address of `rack`, when it runs. Why: forward.rs sends to it.
pub fn addr(rack: &str) -> Option<SocketAddr> {
    let port = table().read().unwrap_or_else(|e| e.into_inner()).iter().find(|r| r.name == rack)?.port?;
    Some(SocketAddr::from(([127, 0, 0, 1], port)))
}

/// Gives the rack that provides the service `svc` ("patchbay" …), else the first rack. Why: the meter stream and the
/// stand-in services of the racks go to it.
pub fn service_owner(svc: &str) -> &'static str {
    if svc == "tally" {
        return super::plan::TALLY;
    }
    let t = table().read().unwrap_or_else(|e| e.into_inner());
    t.iter().find(|r| r.services.iter().any(|s| s == svc)).or(t.first()).map(|r| r.name).unwrap_or("engine")
}

/// Gives the score of endpoint `ep` for `path`: exact > longest prefix; 0 = no match. Why: `ranked` sorts by it, and
/// a stand-in plugin (remote.rs) claims a path with it.
pub fn score(ep: &str, path: &str) -> usize {
    let ep = ep.split('#').next().unwrap_or(ep);
    if ep.is_empty() || ep.contains("..") {
        return 0;
    }
    if ep == path {
        return 100_000 + ep.len();
    }
    let prefix = ep.ends_with('/') && path.starts_with(ep) || path.strip_prefix(ep).is_some_and(|r| r.starts_with('/'));
    if prefix {
        ep.len()
    } else {
        0
    }
}

/// Gives the racks that claim `path`, the best first: the best score of their endpoints, then a plugin whose name is
/// in the path (`router` for /api/router), then the plan order. Why: forward.rs asks them in this order.
pub fn ranked(path: &str) -> Vec<&'static str> {
    let t = table().read().unwrap_or_else(|e| e.into_inner());
    let mut v: Vec<(usize, bool, usize, &'static str)> = t
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let mut best = (0usize, false);
            for (name, eps) in &r.plugins {
                for ep in eps {
                    let s = score(&ep.path, path);
                    let named = s > 0 && path.contains(name.as_str());
                    if (s, named) > best {
                        best = (s, named);
                    }
                }
            }
            (best.0 > 0).then_some((best.0, best.1, i, r.name))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    v.into_iter().map(|x| x.3).collect()
}

/// The routes that a rack answered though no catalogue names them (path → rack, or None: no rack owns it).
/// Why: the next request for the path goes to its rack at once. It is cleared when a rack starts or stops.
fn learned() -> &'static Mutex<HashMap<String, Option<&'static str>>> {
    static L: OnceLock<Mutex<HashMap<String, Option<&'static str>>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// Gives what was learned for `path`: Some(Some(rack)), Some(None) = no rack, None = not asked yet. Why: forward.rs.
pub fn learned_owner(path: &str) -> Option<Option<&'static str>> {
    learned().lock().unwrap_or_else(|e| e.into_inner()).get(path).copied()
}

/// Keeps the owner of `path` (max. 4096 paths, then it starts again). Why: see `learned`.
pub fn learn(path: &str, rack: Option<&'static str>) {
    let mut l = learned().lock().unwrap_or_else(|e| e.into_inner());
    if l.len() > 4096 {
        l.clear();
    }
    l.insert(path.to_string(), rack);
}

/// Gives the table as JSON for the racks (GET /__rack/table): the master and each rack with its plugins and their
/// endpoints. Why: the master rack makes its stand-in plugins from it (remote.rs).
pub fn json() -> serde_json::Value {
    let racks: Vec<serde_json::Value> = all()
        .iter()
        .map(|r| serde_json::json!({"name": r.name, "up": r.port.is_some(), "plugins": r.plugins.iter().map(|(n, e)| serde_json::json!({"name": n, "endpoints": e.iter().map(|x| serde_json::json!({"path": x.path, "get": x.get, "post": x.post})).collect::<Vec<_>>()})).collect::<Vec<_>>(), "services": r.services}))
        .collect();
    serde_json::json!({"master": super::plan::MASTER, "racks": racks})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_beats_prefix() {
        assert!(score("/api/mxl/explorer/flow", "/api/mxl/explorer/flow") > score("/api/mxl", "/api/mxl/explorer/flow"));
        assert!(score("/api/mxl", "/api/mxl/flow/x/levels") > 0);
        assert_eq!(score("/api/mxl", "/api/mxlsdk"), 0);
        assert!(score("/api/ingest", "/api/ingest/browser-tab") > 0);
        assert_eq!(score("/api/egress/../x", "/api/egress/../x"), 0);
        assert_eq!(score("/api/receiver#rx3", "/api/receiver"), 100_000 + "/api/receiver".len());
    }
}
