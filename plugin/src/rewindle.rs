// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! REWINDLE: the change log of the parameters and the statebase (XTM (Ward-Beck XTM console) #63, product review S16).
//!
//! Why: the operator must be able to undo their last changes (Elena: "fifty undos for the operator who blames herself").
//! The registry (params.rs) and the statebase write each change here: who, old value, new value, when. One log, one
//! data model (Ali). The log keeps five minutes or 1,000 changes, whichever is less (Kathy).
//!
//! Why a separate file: the log is one job. undo.rs serves it (GET /api/params/history, POST /api/params/undo).
//!
//! Who made a change:
//! - The host gives each POST the client's name (the `X-WBS-Client` header of the XTM, else the peer address) with
//!   `as_client`. The registry tags a change that it reads after that POST with that name.
//! - A change with no POST before it (LOGIC, automation, the module itself) is "tap". LOGIC tags its own sets "logic".
//! - An undo is "undo", with the rev that it undoes and the client that asked (`by`).
//!
//! The registry reads by polling (250 milliseconds / 2 seconds). Thus two quick changes can log as one, and "who" is a best guess for
//! a change with no POST.

use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The longest time that the log keeps a change, in milliseconds (five minutes).
pub const KEEP_MILLISECONDS: u64 = 5 * 60 * 1000;
/// The most changes that the log keeps.
pub const KEEP_MAXIMUM: usize = 1000;
/// Changes to one path by one client closer than this (milliseconds) are one change (a fader drag is one entry).
pub const COALESCE_MILLISECONDS: u64 = 1000;

/// Who made a change. Why: the log and the undo need the client, and for an undo the change that it undoes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Who {
    /// the client ("xtm:studio-a#3f2c", "10.0.0.4", "tap", "logic", "undo")
    pub name: String,
    /// for an undo: the rev of the change that it undoes
    pub undoes: Option<u64>,
    /// for a redo: the rev of the undo that it takes back
    pub redoes: Option<u64>,
    /// for an undo: the client that asked
    pub by: Option<String>,
}

impl Who {
    /// Makes a plain client. Why: the host, LOGIC and the tests name the client.
    pub fn named(name: impl Into<String>) -> Who {
        Who { name: name.into(), ..Who::default() }
    }
}

/// One change. Why: the history route lists these, and the undo sets `old` again.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// the revision of the change (the registry's rev, or a log rev for the statebase)
    pub rev: u64,
    /// "faders/3/level", or "state/<key>" for the statebase
    pub path: String,
    /// "FADERS 3 · LEVEL", or the statebase key
    pub label: String,
    pub old: Value,
    pub new: Value,
    /// unix time in milliseconds
    pub at: u64,
    pub who: Who,
    /// an undo of this change was made
    pub undone: bool,
}

impl Change {
    /// Gives the change as JSON (JavaScript Object Notation). Why: GET /api/params/history lists it.
    pub fn json(&self) -> Value {
        let mut answer = json!({"rev": self.rev, "path": self.path, "label": self.label, "old": self.old, "new": self.new, "at": self.at, "who": self.who.name, "undone": self.undone});
        if let Some(undone_rev) = self.who.undoes {
            answer["undoes"] = json!(undone_rev);
        }
        if let Some(redone_rev) = self.who.redoes {
            answer["redoes"] = json!(redone_rev);
        }
        if let Some(asker) = &self.who.by {
            answer["by"] = json!(asker);
        }
        answer
    }
}

/// The log: the changes, oldest first. Pure data (no lock, no clock), so that the tests give it the time.
#[derive(Default)]
pub struct Log {
    pub changes: VecDeque<Change>,
}

impl Log {
    /// Adds a change at time `now` (unix milliseconds). A change to the same path by the same client within 1 second
    /// takes the place of the last one (its `new`, `at` and `rev`). Then the log drops what is older than 5 minutes and
    /// keeps 1,000 at most.
    ///
    /// Why: one bounded log ("five minutes or 1,000 changes, whichever is less"), and a fader drag is one entry.
    pub fn push(&mut self, change: Change, now: u64) {
        let plain = change.who.undoes.is_none() && change.who.redoes.is_none();
        let last = self.changes.iter().rposition(|logged| logged.path == change.path);
        match last {
            Some(position) if plain && self.coalesces(position, &change) => {
                let logged = &mut self.changes[position];
                logged.new = change.new;
                logged.at = change.at;
                logged.rev = change.rev;
                // Back to where it was: no change is left.
                if logged.new == logged.old {
                    self.changes.remove(position);
                } else {
                    // The newest last: move it to the end.
                    let logged = self.changes.remove(position).expect("index found above");
                    self.changes.push_back(logged);
                }
            }
            _ => self.changes.push_back(change),
        }
        self.trim(now);
    }

    /// Tells if `change` joins the entry at `position`: same client, a plain change not undone, within 1 second.
    /// Why: `push` coalesces the steps of one drag.
    fn coalesces(&self, position: usize, change: &Change) -> bool {
        let logged = &self.changes[position];
        logged.who == change.who && !logged.undone && change.at.saturating_sub(logged.at) <= COALESCE_MILLISECONDS
    }

    /// Drops the changes older than 5 minutes before `now`, then the oldest above 1,000. Why: `push` bounds the log.
    pub fn trim(&mut self, now: u64) {
        while self.changes.front().is_some_and(|oldest| now.saturating_sub(oldest.at) > KEEP_MILLISECONDS) {
            self.changes.pop_front();
        }
        while self.changes.len() > KEEP_MAXIMUM {
            self.changes.pop_front();
        }
    }
}

/// Locks the one log. Why: the registry, the statebase and undo.rs share it.
pub fn log() -> MutexGuard<'static, Log> {
    static LOG: OnceLock<Mutex<Log>> = OnceLock::new();
    LOG.get_or_init(|| Mutex::new(Log::default())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives the unix time in milliseconds. Why: each change carries its time.
pub fn now_milliseconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since_epoch| since_epoch.as_millis() as u64).unwrap_or(0)
}

thread_local! {
    /// The client of the request that this thread serves now. Why: route_post and the registry tag changes with it.
    static CLIENT: RefCell<Option<Who>> = const { RefCell::new(None) };
}

/// Runs `run` as client `who`: each POST that `run` makes, and each change that the registry reads after it, is tagged
/// `who`. Why: the host calls it for each POST (X-WBS-Client), LOGIC for its sets, undo.rs for an undo.
pub fn as_client<Output>(who: Who, run: impl FnOnce() -> Output) -> Output {
    let before = CLIENT.with(|client| client.replace(Some(who)));
    let out = run();
    CLIENT.with(|client| *client.borrow_mut() = before);
    out
}

/// Gives the client that this thread serves now, else "tap". Why: params.rs tags a poked read with it.
pub fn client() -> Who {
    CLIENT.with(|client| client.borrow().clone()).unwrap_or_else(|| Who::named("tap"))
}

/// Logs a change of the statebase key `key` from `old` to `new` (Null: no key), by the client of this thread.
/// Why: a renamed tape or a moved placement is undoable too (Statebase `want` calls it).
pub fn record_state(key: &str, old: &Value, new: &Value) {
    let now = now_milliseconds();
    let change = Change { rev: crate::params::next_rev(), path: format!("state/{key}"), label: key.to_string(), old: old.clone(), new: new.clone(), at: now, who: client(), undone: false };
    log().push(change, now);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change of `path` at `at` milliseconds by `who`. Why: the tests make many.
    fn change(rev: u64, path: &str, old: f64, new: f64, at: u64, who: &str) -> Change {
        Change { rev, path: path.into(), label: path.to_uppercase(), old: json!(old), new: json!(new), at, who: Who::named(who), undone: false }
    }

    #[test]
    fn keeps_five_minutes_or_a_thousand_whichever_is_less() {
        // 1,200 changes over 6 minutes (one each 300 milliseconds), each to its own path so that none coalesce.
        let mut log = Log::default();
        let start = 1_000_000u64;
        for index in 0..1200u64 {
            log.push(change(index + 1, &format!("t/{index}/level"), 0.0, 1.0, start + index * 300, "a"), start + index * 300);
        }
        let now = start + 1199 * 300;
        assert!(log.changes.len() <= KEEP_MAXIMUM);
        assert!(log.changes.iter().all(|logged| now - logged.at <= KEEP_MILLISECONDS), "nothing older than five minutes");
        // Five minutes at 300 milliseconds is 1,000 changes (+1 at the edge): the count bound cuts to 1,000.
        assert_eq!(log.changes.len(), 1000);
        assert_eq!(log.changes.back().unwrap().rev, 1200, "the newest stays");
        // Slower changes (one each 600 milliseconds): the time bound is the smaller one.
        let mut slow = Log::default();
        for index in 0..1200u64 {
            slow.push(change(index + 1, &format!("t/{index}/level"), 0.0, 1.0, start + index * 600, "a"), start + index * 600);
        }
        let now = start + 1199 * 600;
        assert!(slow.changes.iter().all(|logged| now - logged.at <= KEEP_MILLISECONDS));
        assert_eq!(slow.changes.len(), 501);
    }

    #[test]
    fn a_drag_is_one_change_and_back_to_the_start_is_none() {
        let mut log = Log::default();
        log.push(change(1, "f/1/level", -12.0, -11.0, 0, "a"), 0);
        log.push(change(2, "f/1/level", -11.0, -8.0, 400, "a"), 400);
        log.push(change(3, "f/1/level", -8.0, -6.0, 800, "a"), 800);
        assert_eq!(log.changes.len(), 1);
        assert_eq!((log.changes[0].old.clone(), log.changes[0].new.clone(), log.changes[0].rev), (json!(-12.0), json!(-6.0), 3));
        // Another client, or later than 1 second: a new change.
        log.push(change(4, "f/1/level", -6.0, -5.0, 900, "b"), 900);
        log.push(change(5, "f/1/level", -5.0, -4.0, 3000, "b"), 3000);
        assert_eq!(log.changes.len(), 3);
        // Back to where it was within 1 second: the change goes.
        log.push(change(6, "f/1/level", -4.0, -5.0, 3500, "b"), 3500);
        assert_eq!(log.changes.len(), 2);
    }

    #[test]
    fn as_client_tags_and_restores() {
        assert_eq!(client().name, "tap");
        as_client(Who::named("xtm:a"), || {
            assert_eq!(client().name, "xtm:a");
            as_client(Who::named("undo"), || assert_eq!(client().name, "undo"));
            assert_eq!(client().name, "xtm:a");
        });
        assert_eq!(client().name, "tap");
    }
}
