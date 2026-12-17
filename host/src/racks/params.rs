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

/// The mirror of one process: the entries in the registry's order, their index, how many of the registry's parameters
/// came, the revision read, the last sync.
#[derive(Default)]
struct Mirror {
    list: Vec<Entry>,
    index: HashMap<String, usize>,
    read: u64,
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

impl Mirror {
    /// Puts the parameters of one answer into the mirror: a known one in its place, a new one at the end when `add`.
    /// Why: the pages add, a delta only changes values (its new ones are not in the registry's order).
    fn put(&mut self, params: &Value, add: bool) {
        for e in params.as_array().into_iter().flatten().filter_map(entry) {
            match self.index.get(&e.param.path) {
                Some(&i) => self.list[i] = e,
                None if add => {
                    self.index.insert(e.param.path.clone(), self.list.len());
                    self.list.push(e);
                }
                None => {}
            }
        }
    }

    /// Reads the registry's parameters after the `read` ones that came, in pages of 500. Gives the registry's revision
    /// before the first page. `ask` gets a query of /api/params. Why: the first sync, and each time the registry grew.
    fn pages(&mut self, ask: &dyn Fn(&str) -> Value) -> Option<u64> {
        let mut rev = None;
        loop {
            let v = ask(&format!("limit=500&from={}", self.read));
            if !v.is_object() {
                return rev;
            }
            rev.get_or_insert(v["rev"].as_u64().unwrap_or(0));
            self.put(&v["params"], true);
            match v["more"].as_u64() {
                Some(n) if n > self.read => self.read = n,
                _ => {
                    self.read = v["count"].as_u64().unwrap_or(self.read);
                    return rev;
                }
            }
        }
    }

    /// Brings the mirror up to date: the whole list at the first use, then the changes after its revision, and the
    /// parameters that were declared since.
    ///
    /// Why: the processes of a split Tap declare their parameters one after the other, so a mirror made early must grow.
    /// A parameter with no value yet (an action never has one) has the revision 0 and is in no delta: those never came
    /// (Ward-Beck-Audio-Tap#63).
    fn update(&mut self, ask: &dyn Fn(&str) -> Value) {
        if self.read == 0 {
            self.rev = self.pages(ask).unwrap_or(0);
            return;
        }
        // mirror=1: the master does not take this delta as someone looking (plugin params.rs `status`, Tap #38).
        let v = ask(&format!("since={}&mirror=1", self.rev));
        if !v.is_object() {
            return;
        }
        let (rev, count) = (v["rev"].as_u64().unwrap_or(self.rev), v["count"].as_u64().unwrap_or(self.read));
        if count < self.read || rev < self.rev {
            // The master started again: its list and its revisions begin anew. The entries here stay in their places.
            self.read = 0;
            self.rev = self.pages(ask).unwrap_or(0);
            return;
        }
        self.put(&v["params"], false);
        self.rev = rev;
        if count > self.read {
            self.pages(ask);
        }
    }
}

/// Brings the mirror up to date, at most each 250 ms. Why: every read goes through it.
fn sync() -> std::sync::MutexGuard<'static, Mirror> {
    let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
    if m.at.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
        m.update(&get);
        m.at = Some(Instant::now());
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A mirror made early gets each parameter that is declared later, in the registry's order, also one with no value
    /// (an action), and keeps its places when the master starts again (Tap #63).
    #[test]
    fn a_mirror_grows_with_the_registry() {
        let reg: RefCell<(u64, Vec<(&str, u64)>)> = RefCell::new((1, vec![("a/1", 1), ("a/2", 0)]));
        // The answers of GET /api/params (plugin params.rs `status`), in pages of 2.
        let ask = |q: &str| -> Value {
            let n = |k: &str| q.split('&').find_map(|p| p.strip_prefix(k)).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let (rev, all) = &*reg.borrow();
            let (since, from) = (n("since="), n("from=") as usize);
            let mut list: Vec<Value> = all.iter().skip(from).filter(|p| since == 0 || p.1 > since).map(|(p, r)| json!({"path": p, "kind": if *r == 0 { "action" } else { "bool" }, "module": "a", "rev": r, "value": r})).collect();
            let more = if n("limit=") > 0 && list.len() > 2 { json!(from + 2) } else { Value::Null };
            if !more.is_null() {
                list.truncate(2);
            }
            json!({"rev": rev, "count": all.len(), "params": list, "more": more})
        };
        let paths = |m: &Mirror| m.list.iter().map(|e| e.param.path.clone()).collect::<Vec<_>>();
        let mut m = Mirror::default();
        m.update(&ask);
        assert_eq!(paths(&m), ["a/1", "a/2"]);

        // Four more: the last one has a value first. The order is the registry's.
        *reg.borrow_mut() = (3, vec![("a/1", 3), ("a/2", 0), ("a/3", 0), ("a/4", 0), ("a/5", 0), ("a/6", 3)]);
        m.update(&ask);
        assert_eq!(paths(&m), ["a/1", "a/2", "a/3", "a/4", "a/5", "a/6"]);
        assert_eq!((m.list[0].value.clone(), m.rev), (json!(3), 3));

        // The master starts again with fewer, in another order: nothing moves, nothing is lost.
        *reg.borrow_mut() = (2, vec![("a/2", 0), ("a/1", 2), ("a/7", 0)]);
        m.update(&ask);
        assert_eq!(paths(&m), ["a/1", "a/2", "a/3", "a/4", "a/5", "a/6", "a/7"]);
        assert_eq!((m.list[0].value.clone(), m.rev), (json!(2), 2), "and the next changes are after its revision");
        assert_eq!(m.index["a/7"], 6);
    }
}
