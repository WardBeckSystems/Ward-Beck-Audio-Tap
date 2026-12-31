// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The parameter registry across the processes: the registry stays in the master process; each other process that
//! reads it keeps a mirror, made at its first read and kept fresh by the changes since its revision.
//!
//! Why: IS-07, IS-12, ST 2138, SNMP (Simple Network Management Protocol), Ember+, RPC (Remote Procedure Call), Stream
//! Deck and MIDI (Musical Instrument Digital Interface) each run in their own process (user, 2026-12-13: "each NMOS
//! (Networked Media Open Specifications) and each control should be a process there"), and they list, read and set
//! every parameter (the wbs_plugin parameter registry). A process that never reads the registry has no mirror (no copy of a big table where it is
//! not used). A mirror reads only the changes (`GET /api/params?since=<revision>`), at most each 250 milliseconds.
//!
//! Why a separate file: the registry between the processes is one job. `declare` stays local: the master reads the
//! declarations of each process (remote.rs `master_sync`).

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_plugin::params::{Entry, Parameter};
use wbs_plugin::process::Call;

/// The mirror of one process: the entries in the registry's order, their index, how many of the registry's parameters
/// came, the revision read, the last sync.
#[derive(Default)]
struct Mirror {
    list: Vec<Entry>,
    index: HashMap<String, usize>,
    read: u64,
    revision: u64,
    at: Option<Instant>,
    wanted: Option<Instant>,
}

/// Gives the mirror. Why: one lock for all reads of this process.
fn mirror() -> &'static Mutex<Mirror> {
    static MIRROR: OnceLock<Mutex<Mirror>> = OnceLock::new();
    MIRROR.get_or_init(Default::default)
}

/// GETs /api/params with `query` from the master. Null when it does not answer. Why: each sync is a page or a delta.
fn get(query: &str) -> Value {
    match super::remote::route(&Call::Get { path: "/api/params", query }, "tap") {
        Some(Ok(reply)) => wbs_plugin::params::reply_value(&Ok(reply)).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// Makes an entry from one parameter of GET /api/params. Why: the mirror keeps entries, as the registry does.
fn entry(parameter: &Value) -> Option<Entry> {
    Some(Entry { param: Parameter::from_json(parameter)?, value: parameter["value"].clone(), rev: parameter["rev"].as_u64().unwrap_or(0) })
}

impl Mirror {
    /// Puts the parameters of one answer into the mirror: a known one in its place, a new one at the end when `add`.
    /// Why: the pages add, a delta only changes values (its new ones are not in the registry's order).
    fn put(&mut self, parameters: &Value, add: bool) {
        for new_entry in parameters.as_array().into_iter().flatten().filter_map(entry) {
            match self.index.get(&new_entry.param.path) {
                Some(&position) => self.list[position] = new_entry,
                None if add => {
                    self.index.insert(new_entry.param.path.clone(), self.list.len());
                    self.list.push(new_entry);
                }
                None => {}
            }
        }
    }

    /// Reads the registry's parameters after the `read` ones that came, in pages of 500. Gives the registry's revision
    /// before the first page. `ask` gets a query of /api/params. Why: the first sync, and each time the registry grew.
    fn pages(&mut self, ask: &dyn Fn(&str) -> Value) -> Option<u64> {
        let mut revision = None;
        loop {
            let page = ask(&format!("limit=500&from={}", self.read));
            if !page.is_object() {
                return revision;
            }
            revision.get_or_insert(page["rev"].as_u64().unwrap_or(0));
            self.put(&page["params"], true);
            match page["more"].as_u64() {
                Some(next) if next > self.read => self.read = next,
                _ => {
                    self.read = page["count"].as_u64().unwrap_or(self.read);
                    return revision;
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
            self.revision = self.pages(ask).unwrap_or(0);
            return;
        }
        // mirror=1: the master does not take this delta as someone looking (plugin params.rs `status`, Tap #38).
        let delta = ask(&format!("since={}&mirror=1", self.revision));
        if !delta.is_object() {
            return;
        }
        let (revision, count) = (delta["rev"].as_u64().unwrap_or(self.revision), delta["count"].as_u64().unwrap_or(self.read));
        if count < self.read || revision < self.revision {
            // The master started again: its list and its revisions begin anew. The entries here stay in their places.
            self.read = 0;
            self.revision = self.pages(ask).unwrap_or(0);
            return;
        }
        self.put(&delta["params"], false);
        self.revision = revision;
        if count > self.read {
            self.pages(ask);
        }
    }
}

/// Brings the mirror up to date, at most each 250 milliseconds. Why: every read goes through it.
fn sync() -> std::sync::MutexGuard<'static, Mirror> {
    let mut synced = mirror().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if synced.at.is_none_or(|at| at.elapsed() >= Duration::from_millis(250)) {
        synced.update(&get);
        synced.at = Some(Instant::now());
    }
    synced
}

fn count() -> usize {
    sync().list.len()
}

fn all() -> Vec<Entry> {
    sync().list.clone()
}

fn find(path: &str) -> Option<Entry> {
    let synced = sync();
    synced.index.get(path).map(|position| synced.list[*position].clone())
}

fn value(path: &str) -> Value {
    find(path).map(|found| found.value).unwrap_or(Value::Null)
}

fn since(revision: u64) -> (u64, Vec<Entry>) {
    let synced = sync();
    (synced.revision, synced.list.iter().filter(|listed| listed.rev > revision).cloned().collect())
}

/// Sets a parameter in the master (POST /api/params {path, value}), as the client of this thread. Why: the change log
/// names the client, and the registry reads the value back at once.
fn set(path: &str, value: &Value) -> Result<Value, String> {
    let body = json!({"path": path, "value": value}).to_string();
    // As `route_post` does: the command journal hears it here, where its maker is known.
    let post = || super::remote::route(&Call::Post { path: "/api/params", body: &body }, &wbs_plugin::rewindle::client().name);
    let reply = wbs_plugin::command::run("/api/params", &body, post).ok_or("no parameter registry")?;
    let answer = wbs_plugin::params::reply_value(&reply);
    match reply {
        Ok(wbs_plugin::Reply::Json(status, reply_body)) if status >= 400 => {
            let failure: Value = serde_json::from_slice(&reply_body).unwrap_or(Value::Null);
            Err(failure["error"].as_str().map(String::from).unwrap_or_else(|| format!("/api/params: HTTP {status}")))
        }
        Ok(_) => {
            // The next read syncs at once.
            mirror().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).at = Instant::now().checked_sub(Duration::from_secs(1));
            Ok(answer.and_then(|parsed| parsed.get("answer").cloned()).unwrap_or(json!({"ok": true})))
        }
        Err(route_error) => Err(route_error),
    }
}

/// Tells the master that someone looks (its reader goes to the quick rate), at most each 1 second. Why: a listener in this
/// process (an IS-07 WebSocket, an IS-12 client) wants fresh values.
fn want() {
    {
        let mut locked = mirror().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if locked.wanted.is_some_and(|wanted_at| wanted_at.elapsed() < Duration::from_secs(1)) {
            return;
        }
        locked.wanted = Some(Instant::now());
    }
    // GET /api/params is a want in the master; the delta is small.
    let _ = get("limit=1");
}

/// Gives the remote calls to the wbs_plugin parameter registry in each process that does not hold the registry. Why: child.rs calls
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
        let registry: RefCell<(u64, Vec<(&str, u64)>)> = RefCell::new((1, vec![("a/1", 1), ("a/2", 0)]));
        // The answers of GET /api/params (plugin params.rs `status`), in pages of 2.
        let ask = |query: &str| -> Value {
            let number = |key: &str| query.split('&').find_map(|pair| pair.strip_prefix(key)).and_then(|text| text.parse::<u64>().ok()).unwrap_or(0);
            let (revision, all) = &*registry.borrow();
            let (since, from) = (number("since="), number("from=") as usize);
            let mut list: Vec<Value> = all.iter().skip(from).filter(|parameter| since == 0 || parameter.1 > since).map(|(path, parameter_revision)| json!({"path": path, "kind": if *parameter_revision == 0 { "action" } else { "bool" }, "module": "a", "rev": parameter_revision, "value": parameter_revision})).collect();
            let more = if number("limit=") > 0 && list.len() > 2 { json!(from + 2) } else { Value::Null };
            if !more.is_null() {
                list.truncate(2);
            }
            json!({"rev": revision, "count": all.len(), "params": list, "more": more})
        };
        let paths = |mirror: &Mirror| mirror.list.iter().map(|listed| listed.param.path.clone()).collect::<Vec<_>>();
        let mut mirror = Mirror::default();
        mirror.update(&ask);
        assert_eq!(paths(&mirror), ["a/1", "a/2"]);

        // Four more: the last one has a value first. The order is the registry's.
        *registry.borrow_mut() = (3, vec![("a/1", 3), ("a/2", 0), ("a/3", 0), ("a/4", 0), ("a/5", 0), ("a/6", 3)]);
        mirror.update(&ask);
        assert_eq!(paths(&mirror), ["a/1", "a/2", "a/3", "a/4", "a/5", "a/6"]);
        assert_eq!((mirror.list[0].value.clone(), mirror.revision), (json!(3), 3));

        // The master starts again with fewer, in another order: nothing moves, nothing is lost.
        *registry.borrow_mut() = (2, vec![("a/2", 0), ("a/1", 2), ("a/7", 0)]);
        mirror.update(&ask);
        assert_eq!(paths(&mirror), ["a/1", "a/2", "a/3", "a/4", "a/5", "a/6", "a/7"]);
        assert_eq!((mirror.list[0].value.clone(), mirror.revision), (json!(2), 2), "and the next changes are after its revision");
        assert_eq!(mirror.index["a/7"], 6);
    }
}
