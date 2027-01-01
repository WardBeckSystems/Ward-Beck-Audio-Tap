// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tally store (wbs_tally) across the processes: the store stays in one process (`tally` in host/racks.toml, the
//! IS-07 process); each other process sets and reads it there.
//!
//! Why: NDI (Network Device Interface) sets its PROGRAM tallies, COMS reads the PROGRAM tally of each turret's voice,
//! SNMP (Simple Network Management Protocol) mirrors all tallies,
//! and each of them is its own process (user, 2026-12-13: "Each turret and each panel and each NMOS (Networked Media
//! Open Specifications) and each control should be a process there"). IS-07 serves the store and its subscribers, so the store lives in its process.
//!
//! Why a separate file: the tally calls between the processes are one job. The calls go as the service "tally" of
//! /__rack/svc (proxy.rs), to the process `plan::TALLY` (table.rs).

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Calls method `method` of the store with `arguments`. Null when the store does not answer. Why: each remote call is
/// one call.
fn remote_call(method: &str, arguments: Value) -> Value {
    let body = json!({"svc": "tally", "m": method, "a": arguments}).to_string();
    match super::remote::call("POST", "/__rack/svc", Vec::new(), body.as_bytes()) {
        Ok(response) => response.json().get("r").cloned().unwrap_or(Value::Null),
        Err(_) => Value::Null,
    }
}

/// `set` in the store's process. Why: wbs_tally::Remote.
fn set(path: &str, label: &str, group: &str, value: &Value, from: &'static str) -> bool {
    remote_call("set", json!([path, label, group, value, from])).as_bool().unwrap_or(false)
}

/// `value` in the store's process, kept 200 milliseconds for each path. Why: COMS asks each turret's tally at each GET
/// (10 times a second for each page).
fn value(path: &str) -> Option<Value> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Option<Value>)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((asked, cached)) = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(path) {
        if asked.elapsed() < Duration::from_millis(200) {
            return cached.clone();
        }
    }
    let answer = Some(remote_call("value", json!([path]))).filter(|answer| !answer.is_null());
    let mut entries = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if entries.len() > 4096 {
        entries.clear();
    }
    entries.insert(path.to_string(), (Instant::now(), answer.clone()));
    answer
}

/// `all` in the store's process. Why: SNMP mirrors every tally.
fn all() -> Vec<wbs_tally::Tally> {
    remote_call("all", json!([])).as_array().map(|tallies| tallies.iter().filter_map(wbs_tally::from_json).collect()).unwrap_or_default()
}

/// `values_under` in the store's process. Why: the TALLY MASTER reads the mixer's tallies ten times a second.
fn values_under(prefix: &str) -> HashMap<String, Value> {
    remote_call("values_under", json!([prefix])).as_object().map(|values| values.clone().into_iter().collect()).unwrap_or_default()
}

/// `receipts::call` in the store's process: every call of the receipts of the tallies (XTM (Ward-Beck XTM console)
/// issue 451). Why: wbs_tally::Remote; the book of the receipts is with the store.
fn receipts(method: &str, arguments: &Value) -> Value {
    remote_call("receipts", json!([method, arguments]))
}

/// Gives the remote calls to wbs_tally in each process that does not hold the store. Why: child.rs calls it before
/// the plug-in.
pub fn install(rack: &str) {
    if rack != super::plan::TALLY {
        wbs_tally::provide_remote(wbs_tally::Remote { set, value, all, values_under, receipts });
    }
}

/// Answers a call of another process in the store's process. Why: proxy.rs `dispatch` sends the service "tally" here.
pub fn dispatch(method: &str, arguments: &Value) -> Value {
    let text = |position: usize| arguments[position].as_str().unwrap_or("").to_string();
    match method {
        "set" => {
            let from: &'static str = match arguments[4].as_str().unwrap_or("tap") {
                "xtm" => "xtm",
                "ndi" => "ndi",
                _ => "tap",
            };
            json!(wbs_tally::set(&text(0), &text(1), &text(2), arguments[3].clone(), from))
        }
        "value" => wbs_tally::value(&text(0)).unwrap_or(Value::Null),
        "values_under" => Value::Object(wbs_tally::values_under(&text(0)).into_iter().collect()),
        "all" => Value::Array(wbs_tally::all().iter().map(wbs_tally::to_json).collect()),
        "receipts" => wbs_tally::receipts::call(&text(0), &arguments[1]),
        _ => Value::Null,
    }
}
