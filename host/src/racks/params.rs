// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The parameter registry across the processes: the registry stays in the master process; each other process that
//! reads it keeps a mirror, made at its first read and kept fresh by the changes since its revision.
//!
//! Why: IS-07, IS-12, ST 2138, SNMP, Ember+, RPC, Stream Deck and MIDI each run in their own process (user,
//! 2026-12-13: "each NMOS and each control should be a process there"), and they list, read and set every parameter
//! (wbs_plugin::params). A process that never reads the registry has no mirror (no copy of a big table where it is
//! not used). A mirror reads only the changes (`GET /api/params?since=<rev>`), at most each 250 ms.
//!
//! Why a separate file: the registry between the processes is one job. `declare` stays local: the master reads the
//! declarations of each process (remote.rs `master_sync`).

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_plugin::params::{Entry, Param};
use wbs_plugin::process::Call;

/// The mirror of one process: the entries in the registry's order, their index, the revision read, the last sync.
#[derive(Default)]
struct Mirror {
    list: Vec<Entry>,
    index: HashMap<String, usize>,
    rev: u64,
    at: Option<Instant>,
    wanted: Option<Instant>,
}

/// Gives the mirror. Why: one lock for all reads of this process.
fn mirror() -> &'static Mutex<Mirror> {
    static M: OnceLock<Mutex<Mirror>> = OnceLock::new();
    M.get_or_init(Default::default)
}

/// GETs /api/params with `query` from the master. Null when it does not answer. Why: each sync is a page or a delta.
fn get(query: &str) -> Value {
    match super::remote::route(&Call::Get { path: "/api/params", query }, "tap") {
        Some(Ok(r)) => wbs_plugin::params::reply_value(&Ok(r)).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// Makes an entry from one parameter of GET /api/params. Why: the mirror keeps entries, as the registry does.
fn entry(v: &Value) -> Option<Entry> {
    Some(Entry { param: Param::from_json(v)?, value: v["value"].clone(), rev: v["rev"].as_u64().unwrap_or(0) })
}

/// Brings the mirror up to date: the whole list at the first use (in pages of 500), then each 250 ms the changes after
/// its revision. Why: every read goes through it.
fn sync() -> std::sync::MutexGuard<'static, Mirror> {
    let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
    if m.at.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
        return m;
    }
    if m.at.is_none() || m.list.is_empty() {
        let (mut from, mut rev) = (0u64, None);
        loop {
            let v = get(&format!("limit=500&from={from}"));
            if !v.is_object() {
                break;
            }
            rev.get_or_insert(v["rev"].as_u64().unwrap_or(0));
            for p in v["params"].as_array().cloned().unwrap_or_default() {
                if let Some(e) = entry(&p) {
                    let path = e.param.path.clone();
                    match m.index.get(&path) {
                        Some(&i) => m.list[i] = e,
                        None => {
                            let i = m.list.len();
                            m.index.insert(path, i);
                            m.list.push(e);
                        }
                    }
                }
            }
            match v["more"].as_u64() {
                Some(n) if n > from => from = n,
                _ => break,
            }
        }
        m.rev = rev.unwrap_or(0);
    } else {
        // mirror=1: the master does not take this delta as someone looking (plugin params.rs `status`, Tap #38).
        let v = get(&format!("since={}&mirror=1", m.rev));
        if v.is_object() {
            for p in v["params"].as_array().cloned().unwrap_or_default() {
                if let Some(e) = entry(&p) {
                    let path = e.param.path.clone();
                    match m.index.get(&path) {
                        Some(&i) => m.list[i] = e,
                        None => {
                            let i = m.list.len();
                            m.index.insert(path, i);
                            m.list.push(e);
                        }
                    }
                }
            }
            m.rev = v["rev"].as_u64().unwrap_or(m.rev).max(m.rev);
        }
    }
    m.at = Some(Instant::now());
    m
}

fn count() -> usize {
    sync().list.len()
}

fn all() -> Vec<Entry> {
    sync().list.clone()
}

fn find(path: &str) -> Option<Entry> {
    let m = sync();
    m.index.get(path).map(|i| m.list[*i].clone())
}

fn value(path: &str) -> Value {
    find(path).map(|e| e.value).unwrap_or(Value::Null)
}

fn since(rev: u64) -> (u64, Vec<Entry>) {
    let m = sync();
    (m.rev, m.list.iter().filter(|e| e.rev > rev).cloned().collect())
}

/// Sets a parameter in the master (POST /api/params {path, value}), as the client of this thread. Why: the change log
/// names the client, and the registry reads the value back at once.
fn set(path: &str, v: &Value) -> Result<Value, String> {
    let body = json!({"path": path, "value": v}).to_string();
    let r = super::remote::route(&Call::Post { path: "/api/params", body: &body }, &wbs_plugin::rewindle::client().name).ok_or("no parameter registry")?;
    let ans = wbs_plugin::params::reply_value(&r);
    match r {
        Ok(wbs_plugin::Reply::Json(s, b)) if s >= 400 => {
            let e: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
            Err(e["error"].as_str().map(String::from).unwrap_or_else(|| format!("/api/params: HTTP {s}")))
        }
        Ok(_) => {
            // The next read syncs at once.
            mirror().lock().unwrap_or_else(|e| e.into_inner()).at = Instant::now().checked_sub(Duration::from_secs(1));
            Ok(ans.and_then(|a| a.get("answer").cloned()).unwrap_or(json!({"ok": true})))
        }
        Err(e) => Err(e),
    }
}

/// Tells the master that someone looks (its reader goes to the quick rate), at most each 1 s. Why: a listener in this
/// process (an IS-07 WebSocket, an IS-12 client) wants fresh values.
fn want() {
    {
        let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        if m.wanted.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        m.wanted = Some(Instant::now());
    }
    // GET /api/params is a want in the master; the delta is small.
    let _ = get("limit=1");
}

/// Gives the remote calls to wbs_plugin::params in each process that does not hold the registry. Why: child.rs calls
/// it before the plug-in.
pub fn install(rack: &str) {
    if !super::plan::is_master(rack) {
        wbs_plugin::params::provide_remote(wbs_plugin::params::Remote { count, all, find, value, since, set, want });
    }
}
