// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Snapshots and cues of the console (XTM (Ward-Beck XTM console) #253).
//!
//! User, 2026-12-20: "there needs to be a snapshot a cue mode".
//!
//! - A **snapshot** keeps the console's settings (scope.rs) under a number (1 … 999) and a name. It always stores all
//!   parts; a recall can write fewer: the recall scope of the call, else the snapshot's own scope, else all.
//! - A **recall safe** (a part, or a parameter path) is never written by any recall.
//! - The **cue list** is an ordered list of snapshots, each with a fade time. GO fires the next, BACK the one before.
//!
//! Influences: the scene memories with recall safe and fade time of broadcast and live consoles, and the snapshot
//! cue lists of broadcast consoles.
//!
//! API (Application Programming Interface):
//! ```text
//! GET  /api/snapshot             {parts, snapshots: [{number, name, saved_at, settings, parts}], safe: {parts, paths},
//!                                 cues: [{snapshot, fade_seconds, name}], cue, recall: {sequence, number, parts,
//!                                 fade_seconds, changed, missing, failures, page}}
//! GET  /api/snapshot?number=n    the snapshot with its values
//! POST /api/snapshot {"action": "store",  number, name?, page?}
//!                    {"action": "recall", number, parts?, fade_seconds?}
//!                    {"action": "rename", number, name}
//!                    {"action": "scope",  number, parts}          [] = all
//!                    {"action": "delete", number}
//!                    {"action": "safe",   parts?, paths?}
//!                    {"action": "cues",   list: [{snapshot, fade_seconds}]}
//!                    {"action": "go"} {"action": "back"} {"action": "cue", cue: n}      n from 1
//! ```
//! `cue` is the number (from 1) of the cue that was fired last, 0 before the first GO. A running-order system can
//! fire a cue by its number. The same calls are parameters of the registry (snapshot/go, snapshot/back,
//! snapshot/cue, snapshot/recall), so that LOGIC and the control protocols can fire them.

mod plugin;
mod recall;
pub mod scope;
mod store;

pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use store::{Book, Cue, Snapshot, HIGHEST_NUMBER};
use wbs_plugin::params;
use wbs_plugin::rewindle;

/// The most that a page can keep in a snapshot, in bytes.
const PAGE_LIMIT: usize = 64 * 1024;

/// The book and the last recall.
struct State {
    book: Book,
    recall: Value,
    sequence: u64,
}

/// Gives the time now, in milliseconds since 1970.
fn now_milliseconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_millis() as u64).unwrap_or(0)
}

/// Locks the state; the first call reads the file.
fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        // The sequence starts at the time, so that a page sees a recall after a restart of the Tap as a new one.
        .get_or_init(|| Mutex::new(State { book: store::restore(), recall: Value::Null, sequence: now_milliseconds() }))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives the snapshot number of a request.
fn number_of(fields: &Map<String, Value>) -> Result<u64, String> {
    fields.get("number").and_then(Value::as_u64).filter(|number| (1..=HIGHEST_NUMBER).contains(number)).ok_or_else(|| format!("number: 1 … {HIGHEST_NUMBER}"))
}

/// Gives a list of parts, each checked.
fn parts_of(value: &Value) -> Result<BTreeSet<String>, String> {
    let list = value.as_array().ok_or("parts: a list")?;
    list.iter()
        .map(|part| {
            let part = part.as_str().filter(|part| scope::PARTS.contains(part));
            part.map(String::from).ok_or_else(|| format!("parts: some of {}", scope::PARTS.join(", ")))
        })
        .collect()
}

/// Cleans a name: no control characters, at most 48 characters.
fn clean(name: &str) -> String {
    name.chars().filter(|character| !character.is_control()).take(48).collect::<String>().trim().to_string()
}

/// Reads every setting of the console now.
fn console_now() -> Vec<params::Entry> {
    params::want();
    params::refresh(None);
    params::all()
}

/// Gives the answer of GET /api/snapshot.
pub fn status() -> Value {
    let state = state();
    let book = &state.book;
    let name_of = |number: u64| book.snapshots.get(&number).map(|snapshot| snapshot.name.clone()).unwrap_or_default();
    json!({
        "parts": scope::PARTS,
        "snapshots": book.snapshots.iter().map(|(number, snapshot)| json!({"number": number, "name": snapshot.name, "saved_at": snapshot.saved_at, "settings": snapshot.values.len(), "parts": snapshot.parts})).collect::<Vec<_>>(),
        "safe": {"parts": book.safe.parts, "paths": book.safe.paths},
        "cues": book.cues.iter().map(|cue| json!({"snapshot": cue.snapshot, "fade_seconds": cue.fade_seconds, "name": name_of(cue.snapshot)})).collect::<Vec<_>>(),
        "cue": book.cursor.map_or(0, |cursor| cursor + 1),
        "recall": state.recall,
    })
}

/// Gives one snapshot with its values, or None.
pub fn detail(number: u64) -> Option<Value> {
    state().book.snapshots.get(&number).map(|snapshot| {
        json!({"number": number, "name": snapshot.name, "saved_at": snapshot.saved_at, "values": snapshot.values, "router": snapshot.router, "page": snapshot.page, "parts": snapshot.parts})
    })
}

/// Stores the console as it is now under `number`.
fn store_now(fields: &Map<String, Value>) -> Result<(), String> {
    let number = number_of(fields)?;
    let page = fields.get("page").cloned().unwrap_or(Value::Null);
    if page.to_string().len() > PAGE_LIMIT {
        return Err(format!("page: at most {PAGE_LIMIT} bytes"));
    }
    let values: std::collections::BTreeMap<String, Value> = console_now()
        .into_iter()
        .filter(|entry| !entry.value.is_null() && scope::part_of(&entry.param).is_some())
        .map(|entry| (entry.param.path, entry.value))
        .collect();
    if values.is_empty() {
        return Err("nothing to store: no setting of the console is read".into());
    }
    let router = recall::router_routes();
    let mut state = state();
    let before = state.book.snapshots.get(&number);
    let name = fields.get("name").and_then(Value::as_str).map(clean).filter(|name| !name.is_empty());
    let name = name.or_else(|| before.map(|snapshot| snapshot.name.clone())).unwrap_or_else(|| format!("SNAPSHOT {number}"));
    let parts = before.map(|snapshot| snapshot.parts.clone()).unwrap_or_default();
    state.book.snapshots.insert(number, Snapshot { name, saved_at: now_milliseconds(), values, router, page, parts });
    store::save(&state.book)
}

/// Recalls snapshot `number`: the parts of `parts`, else the snapshot's own scope, else all.
fn recall_now(number: u64, parts: Option<BTreeSet<String>>, fade_seconds: f64) -> Result<(), String> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let fade_seconds = if fade_seconds.is_finite() { fade_seconds.clamp(0.0, recall::LONGEST_FADE) } else { 0.0 };
    let (snapshot, safe) = {
        let state = state();
        let snapshot = state.book.snapshots.get(&number).cloned().ok_or_else(|| format!("no snapshot {number}"))?;
        (snapshot, state.book.safe.clone())
    };
    let parts = parts.filter(|parts| !parts.is_empty()).unwrap_or_else(|| snapshot.parts.clone());
    let parts: BTreeSet<String> = if parts.is_empty() { scope::PARTS.iter().map(|part| part.to_string()).collect() } else { parts };
    let written: BTreeSet<&String> = parts.difference(&safe.parts).collect();
    let now = console_now();
    let routes_now = if written.iter().any(|part| *part == "routes") { recall::router_routes() } else { Vec::new() };
    let plan = recall::plan(&snapshot, &parts, &safe, fade_seconds, &now, &routes_now);
    let (changed, missing) = (plan.immediate.len() + plan.faded.len() + plan.router.len(), plan.missing);
    let page = if written.iter().any(|part| *part == "routes" || *part == "monitor") { snapshot.page.clone() } else { Value::Null };
    let failures = recall::run(plan, fade_seconds, rewindle::client());
    let mut state = state();
    state.sequence += 1;
    state.recall = json!({
        "sequence": state.sequence, "number": number, "parts": written, "fade_seconds": fade_seconds,
        "changed": changed, "missing": missing, "failures": failures.iter().take(20).collect::<Vec<_>>(), "page": page,
    });
    Ok(())
}

/// Fires cue `index` (from 0) of the list and moves the cursor to it.
fn fire(index: usize) -> Result<(), String> {
    let cue: Cue = state().book.cues.get(index).cloned().ok_or_else(|| format!("no cue {}", index + 1))?;
    recall_now(cue.snapshot, None, cue.fade_seconds)?;
    let mut state = state();
    state.book.cursor = Some(index);
    store::save(&state.book)
}

/// Gives the cue that GO (`forward`) or BACK fires from `cursor` in a list of `length` cues.
fn next_cue(cursor: Option<usize>, length: usize, forward: bool) -> Result<usize, String> {
    if length == 0 {
        return Err("the cue list is empty".into());
    }
    match (cursor, forward) {
        (None, true) => Ok(0),
        (Some(cursor), true) if cursor + 1 < length => Ok(cursor + 1),
        (Some(cursor), false) if cursor > 0 => Ok((cursor - 1).min(length - 1)),
        (_, true) => Err("end of the cue list".into()),
        (_, false) => Err("start of the cue list".into()),
    }
}

/// Changes the book with `change`, then saves it.
fn edit(change: impl FnOnce(&mut Book) -> Result<(), String>) -> Result<(), String> {
    let mut state = state();
    change(&mut state.book)?;
    store::save(&state.book)
}

/// Does POST /api/snapshot and gives the status after it.
pub fn post(fields: &Map<String, Value>) -> Result<Value, String> {
    let action = fields.get("action").and_then(Value::as_str).unwrap_or("");
    match action {
        "store" => store_now(fields)?,
        "recall" => {
            let parts = fields.get("parts").map(parts_of).transpose()?;
            recall_now(number_of(fields)?, parts, fields.get("fade_seconds").and_then(Value::as_f64).unwrap_or(0.0))?;
        }
        "rename" => {
            let number = number_of(fields)?;
            let name = fields.get("name").and_then(Value::as_str).map(clean).filter(|name| !name.is_empty()).ok_or("name: some text")?;
            edit(|book| book.snapshots.get_mut(&number).map(|snapshot| snapshot.name = name).ok_or_else(|| format!("no snapshot {number}")))?;
        }
        "scope" => {
            let number = number_of(fields)?;
            let parts = parts_of(fields.get("parts").unwrap_or(&Value::Null))?;
            edit(|book| book.snapshots.get_mut(&number).map(|snapshot| snapshot.parts = parts).ok_or_else(|| format!("no snapshot {number}")))?;
        }
        "delete" => {
            let number = number_of(fields)?;
            edit(|book| {
                book.snapshots.remove(&number).ok_or_else(|| format!("no snapshot {number}"))?;
                // Its cues go too; the cursor stays on the cue that it was on, or on the one before it.
                let gone_before = book.cues.iter().take(book.cursor.map_or(0, |cursor| cursor + 1)).filter(|cue| cue.snapshot == number).count();
                book.cues.retain(|cue| cue.snapshot != number);
                book.cursor = book.cursor.and_then(|cursor| (cursor + 1).checked_sub(gone_before + 1));
                Ok(())
            })?;
        }
        "safe" => {
            let parts = fields.get("parts").map(parts_of).transpose()?;
            let paths = fields.get("paths").map(store::strings);
            edit(|book| {
                if let Some(parts) = parts {
                    book.safe.parts = parts;
                }
                if let Some(paths) = paths {
                    book.safe.paths = paths;
                }
                Ok(())
            })?;
        }
        "cues" => {
            let list = store::cues(fields.get("list").unwrap_or(&Value::Null))?;
            edit(|book| {
                if let Some(cue) = list.iter().find(|cue| !book.snapshots.contains_key(&cue.snapshot)) {
                    return Err(format!("no snapshot {}", cue.snapshot));
                }
                book.cursor = book.cursor.filter(|cursor| *cursor < list.len());
                book.cues = list;
                Ok(())
            })?;
        }
        "go" | "back" => {
            let index = {
                let state = state();
                next_cue(state.book.cursor, state.book.cues.len(), action == "go")?
            };
            fire(index)?;
        }
        "cue" => {
            let number = fields.get("cue").and_then(Value::as_u64).filter(|number| *number >= 1).ok_or("cue: a cue number from 1")?;
            fire(number as usize - 1)?;
        }
        _ => return Err("action: store, recall, rename, scope, delete, safe, cues, go, back or cue".into()),
    }
    Ok(status())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_and_back_step_through_the_list() {
        assert_eq!(next_cue(None, 3, true), Ok(0));
        assert_eq!(next_cue(Some(0), 3, true), Ok(1));
        assert_eq!(next_cue(Some(2), 3, false), Ok(1));
        assert!(next_cue(Some(2), 3, true).is_err() && next_cue(Some(0), 3, false).is_err() && next_cue(None, 3, false).is_err() && next_cue(None, 0, true).is_err());
    }
}
