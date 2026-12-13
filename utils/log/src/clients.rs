// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The clients of the Tap: who connects, from where, and what they ask for.
//!
//! Why a separate file: the client count is one job, apart from the log sink (lib.rs). The host calls
//! `client_request` and `client_summary_loop`. The diagnostics call `clients_json`. lib.rs re-exports them.

use crate::{info, timestamp};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// One client: the first time, the last time, the request count and the paths of this minute.
/// Why: the summary line and the diagnostics read it.
struct Client {
    first: String,
    last: Instant,
    requests: u64,
    paths: BTreeMap<String, u64>,
}

/// Gives the clients, by "IP origin". Why: one lock holds them.
fn clients() -> &'static Mutex<BTreeMap<String, Client>> {
    static C: OnceLock<Mutex<BTreeMap<String, Client>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Counts a request. The log gets a line for a client (IP + page origin) that is new, or back after one minute of
/// silence. The other requests go into the summary of each minute.
///
/// Why: a tester must see who connects, without one line for each request. The host calls it for each request.
pub fn client_request(ip: &str, origin: &str, method: &str, path: &str) {
    let key = format!("{ip} {}", if origin.is_empty() { "(no origin)" } else { origin });
    let now = Instant::now();
    let mut c = clients().lock().unwrap_or_else(|p| p.into_inner());
    let entry = c.entry(key.clone());
    let fresh = matches!(entry, std::collections::btree_map::Entry::Vacant(_));
    let cl = entry.or_insert_with(|| Client { first: timestamp(), last: now, requests: 0, paths: BTreeMap::new() });
    let back = !fresh && now.duration_since(cl.last) > Duration::from_secs(60);
    cl.last = now;
    cl.requests += 1;
    *cl.paths.entry(format!("{method} {path}")).or_insert(0) += 1;
    drop(c);
    if fresh {
        info("http", &format!("client connected: {key} (first request {method} {path})"));
    } else if back {
        info("http", &format!("client back after a pause: {key} ({method} {path})"));
    }
}

/// Logs one line each minute for each active client: the number of requests, and their paths. It runs forever.
/// Why: main.rs starts it on its own thread, so that the log shows the load of each client.
pub fn client_summary_loop() {
    loop {
        std::thread::sleep(Duration::from_secs(60));
        let mut c = clients().lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        let mut lines = Vec::new();
        for (key, cl) in c.iter_mut() {
            if cl.paths.is_empty() {
                continue;
            }
            let top: Vec<String> = cl.paths.iter().map(|(p, n)| format!("{p} ×{n}")).collect();
            lines.push(format!("{key}: {} request(s) this minute: {}", cl.paths.values().sum::<u64>(), top.join(", ")));
            cl.paths.clear();
        }
        let gone: Vec<String> = c.iter().filter(|(_, cl)| now.duration_since(cl.last) > Duration::from_secs(120)).map(|(k, _)| k.clone()).collect();
        for k in &gone {
            c.remove(k);
        }
        drop(c);
        for l in lines {
            info("http", &l);
        }
        for k in gone {
            info("http", &format!("client gone quiet (2 min): {k}"));
        }
    }
}

/// Gives each client seen in the last two minutes. Why: GET /api/diagnostics shows them.
pub fn clients_json() -> Value {
    let c = clients().lock().unwrap_or_else(|p| p.into_inner());
    Value::Array(
        c.iter()
            .map(|(k, cl)| json!({"client": k, "since": cl.first, "requests": cl.requests, "idle_s": cl.last.elapsed().as_secs()}))
            .collect(),
    )
}
