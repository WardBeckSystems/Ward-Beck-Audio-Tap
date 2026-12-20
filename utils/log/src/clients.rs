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
    static CLIENTS: OnceLock<Mutex<BTreeMap<String, Client>>> = OnceLock::new();
    CLIENTS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Counts a request. The log gets a line for a client (IP (Internet Protocol) + page origin) that is new, or back after one minute of
/// silence. The other requests go into the summary of each minute.
///
/// Why: a tester must see who connects, without one line for each request. The host calls it for each request.
pub fn client_request(ip: &str, origin: &str, method: &str, path: &str) {
    let key = format!("{ip} {}", if origin.is_empty() { "(no origin)" } else { origin });
    let now = Instant::now();
    let mut table = clients().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let entry = table.entry(key.clone());
    let fresh = matches!(entry, std::collections::btree_map::Entry::Vacant(_));
    let client = entry.or_insert_with(|| Client { first: timestamp(), last: now, requests: 0, paths: BTreeMap::new() });
    let back = !fresh && now.duration_since(client.last) > Duration::from_secs(60);
    client.last = now;
    client.requests += 1;
    *client.paths.entry(format!("{method} {path}")).or_insert(0) += 1;
    drop(table);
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
        let mut table = clients().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        let mut lines = Vec::new();
        for (key, client) in table.iter_mut() {
            if client.paths.is_empty() {
                continue;
            }
            let top: Vec<String> = client.paths.iter().map(|(path, request_count)| format!("{path} ×{request_count}")).collect();
            lines.push(format!("{key}: {} request(s) this minute: {}", client.paths.values().sum::<u64>(), top.join(", ")));
            client.paths.clear();
        }
        let gone: Vec<String> = table.iter().filter(|(_, client)| now.duration_since(client.last) > Duration::from_secs(120)).map(|(key, _)| key.clone()).collect();
        for key in &gone {
            table.remove(key);
        }
        drop(table);
        for line in lines {
            info("http", &line);
        }
        for key in gone {
            info("http", &format!("client gone quiet (2 min): {key}"));
        }
    }
}

/// Gives each client seen in the last two minutes. Why: GET /api/diagnostics shows them.
pub fn clients_json() -> Value {
    let table = clients().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    Value::Array(
        table.iter()
            .map(|(key, client)| json!({"client": key, "since": client.first, "requests": client.requests, "idle_s": client.last.elapsed().as_secs()}))
            .collect(),
    )
}
