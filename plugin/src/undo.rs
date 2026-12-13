// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The routes of REWINDLE: the change log (rewindle.rs) and the undo over it (XTM #63).
//!
//! Why a separate file: rewindle.rs keeps the log. This file reads it for a client and sets old values again.
//!
//!   GET  /api/params/history[?since=rev][&path=p]  {rev, changes: [{rev, path, label, old, new, at, who, undone,
//!                                                  undoes?, redoes?, by?}]}  (newest last; rev = the newest rev)
//!   POST /api/params/undo {rev}                    Sets the old value of that change again.
//!   POST /api/params/undo {n: 1}                   Undoes the last change of this client (Ctrl+Z).
//!   POST /api/params/undo {redo: true}             Takes back the last undo of this client (Ctrl+Shift+Z).
//!                                                  Add "arm": true for a parameter that can take signal off air.
//!
//! An undo is refused (409) when the value changed again after that change (the answer names the newer change, so
//! that the user picks), when it was undone already, and for an on-air parameter without ARM (as LOGIC does).

use crate::reply::{json_error, json_reply, loads_obj, qs_first, qs_int, Reply};
use crate::rewindle::{self, Change, Who};
use crate::{params, Plugin, RouteResult};
use serde_json::{json, Map, Value};

/// The statebase route that holds the `state/<key>` values. Why: an undo of a name or a pick is a want to it.
const STATEBASE: &str = "/api/statebase";

/// Gives the changes after `since` (all with 0), of one path or all. Why: GET /api/params/history.
pub fn history(query: &str) -> Result<Value, String> {
    let since = qs_int(query, "since", 0)?.max(0) as u64;
    let path = qs_first(query, "path");
    let log = rewindle::log();
    let list: Vec<Value> = log.changes.iter().filter(|c| c.rev > since && path.as_deref().is_none_or(|p| p == c.path)).map(Change::json).collect();
    let rev = log.changes.iter().map(|c| c.rev).max().unwrap_or(0);
    Ok(json!({"rev": rev, "changes": list}))
}

/// Gives the value of `path` now: a parameter from the registry, `state/<key>` from the statebase.
/// Why: an undo is refused when the value is no longer the one that the change set.
fn now_value(path: &str) -> Value {
    match path.strip_prefix("state/") {
        Some(key) => crate::route_get(STATEBASE, "").and_then(|r| params::reply_value(&r)).and_then(|v| v["values"].get(key).cloned()).unwrap_or(Value::Null),
        None => params::value(path),
    }
}

/// Sets `path` to `v` as client `who`: a parameter through the registry, `state/<key>` as a statebase want.
/// Why: the undo and the redo put an old value back the same way as a client would.
fn put(path: &str, v: &Value, who: Who) -> Result<(), String> {
    rewindle::as_client(who, || match path.strip_prefix("state/") {
        Some(key) => {
            let mut m = Map::new();
            m.insert(key.to_string(), v.clone());
            match crate::route_post(STATEBASE, &Value::Object(m).to_string()) {
                Some(Ok(Reply::Json(s, _))) if s >= 400 => Err(format!("{STATEBASE}: HTTP {s}")),
                Some(Ok(_)) => Ok(()),
                Some(Err(e)) => Err(e),
                None => Err(format!("{STATEBASE}: nobody answers")),
            }
        }
        None => params::set(path, v).map(|_| ()),
    })
}

/// Picks the change that the request means: {rev}, else {redo: true} (the last undo by `me`), else the last change
/// by `me`. Why: a click on a line gives its rev; Ctrl+Z and Ctrl+Shift+Z give only the client.
fn pick(d: &Map<String, Value>, me: &str) -> Option<Change> {
    let log = rewindle::log();
    if let Some(rev) = d.get("rev").and_then(Value::as_u64) {
        return log.changes.iter().find(|c| c.rev == rev).cloned();
    }
    let redo = d.get("redo").is_some_and(wbs_pyshim::truthy);
    log.changes
        .iter()
        .rev()
        .find(|c| {
            !c.undone
                && if redo { c.who.name == "undo" && c.who.by.as_deref() == Some(me) } else { c.who.name == me && c.who.undoes.is_none() }
        })
        .cloned()
}

/// Answers POST /api/params/undo. Gives the reply: 200 {ok, path, value, undoes}, 404 (no such change), 409 (refused).
///
/// Why: the operator undoes her last changes (Ctrl+Z), or any line of the history.
pub fn undo(body: &str) -> Result<Reply, String> {
    let d = loads_obj(body)?;
    let me = rewindle::client().name;
    let Some(c) = pick(&d, &me) else {
        return Ok(json_error(404, "no such change in the log (it keeps 5 min, max. 1,000)"));
    };
    if c.undone {
        return Ok(json_error(409, &format!("change {} was undone already", c.rev)));
    }
    if now_value(&c.path) != c.new {
        let newer = rewindle::log().changes.iter().rev().find(|x| x.path == c.path && x.rev != c.rev && x.at >= c.at).map(|x| x.rev);
        let mut r = json!({"error": format!("{} changed again after change {}", c.label, c.rev), "newer": newer});
        r["path"] = json!(c.path);
        return Ok(Reply::Json(409, serde_json::to_vec(&r).unwrap_or_default()));
    }
    if !c.path.starts_with("state/") {
        let Some(e) = params::find(&c.path) else { return Ok(json_error(404, &format!("no parameter {}", c.path))) };
        if e.param.on_air && !d.get("arm").is_some_and(wbs_pyshim::truthy) {
            return Ok(json_error(409, &format!("{} can take signal off air: send \"arm\": true (as LOGIC needs ARM)", c.label)));
        }
    }
    // An undo of an undo is a redo: it is the client's change again.
    let who = if c.who.name == "undo" {
        Who { name: c.who.by.clone().unwrap_or_else(|| me.clone()), redoes: Some(c.rev), ..Who::default() }
    } else {
        Who { name: "undo".into(), undoes: Some(c.rev), by: Some(me.clone()), ..Who::default() }
    };
    if let Err(e) = put(&c.path, &c.old, who) {
        return Ok(json_error(409, &e));
    }
    if let Some(x) = rewindle::log().changes.iter_mut().find(|x| x.rev == c.rev) {
        x.undone = true;
    }
    Ok(json_reply(&json!({"ok": true, "path": c.path, "value": now_value(&c.path), "undoes": c.rev})))
}

/// The routes of the change log, in the contract crate beside the registry. Why: the registry plugs it in (registry.rs).
pub(crate) struct Undo;

impl Plugin for Undo {
    fn name(&self) -> &'static str {
        "rewindle"
    }
    fn endpoints(&self) -> Vec<crate::Endpoint> {
        crate::Endpoint::of(&[("/api/params/history", true, false), ("/api/params/undo", false, true)])
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        (path == "/api/params/history").then(|| history(query).map(|v| json_reply(&v)))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/params/undo").then(|| undo(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Puts a change in the log. Why: the tests pick from it.
    fn put_change(rev: u64, path: &str, who: Who) {
        let c = Change { rev, path: path.into(), label: path.into(), old: json!(1), new: json!(2), at: rewindle::now_ms(), who, undone: false };
        rewindle::log().push(c, rewindle::now_ms());
    }

    #[test]
    fn picks_the_clients_last_change_and_its_last_undo() {
        put_change(9_000_001, "un/a", Who::named("xtm:pick"));
        put_change(9_000_002, "un/b", Who::named("xtm:other"));
        put_change(9_000_003, "un/c", Who { name: "undo".into(), undoes: Some(9_000_001), by: Some("xtm:pick".into()), ..Who::default() });
        let d = |s: &str| loads_obj(s).unwrap();
        assert_eq!(pick(&d(r#"{"n": 1}"#), "xtm:pick").map(|c| c.rev), Some(9_000_001));
        assert_eq!(pick(&d(r#"{"redo": true}"#), "xtm:pick").map(|c| c.rev), Some(9_000_003));
        assert_eq!(pick(&d(r#"{"rev": 9000002}"#), "xtm:pick").map(|c| c.path), Some("un/b".into()));
        assert!(pick(&d(r#"{"n": 1}"#), "xtm:nobody").is_none());
        let h = history("path=un/b").unwrap();
        assert_eq!(h["changes"].as_array().unwrap().len(), 1);
        assert_eq!(h["changes"][0]["who"], "xtm:other");
    }

    /// A module with one level at GET/POST /api/untest. Why: the round trip test sets and reads it back.
    struct Untest;
    static LEVEL: std::sync::Mutex<f64> = std::sync::Mutex::new(-12.0);
    impl Plugin for Untest {
        fn name(&self) -> &'static str {
            "untest"
        }
        fn get(&self, path: &str, _: &str) -> Option<RouteResult> {
            (path == "/api/untest").then(|| Ok(json_reply(&json!({"level": *LEVEL.lock().unwrap()}))))
        }
        fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
            (path == "/api/untest").then(|| {
                *LEVEL.lock().unwrap() = loads_obj(body)?["level"].as_f64().unwrap_or(0.0);
                Ok(json_reply(&json!({"ok": true})))
            })
        }
    }

    #[test]
    fn undo_puts_the_old_value_back_and_redo_takes_it_back() {
        crate::register(&Untest);
        params::declare(vec![params::Param::number("untest", "untest/level", "UNTEST · LEVEL", -80.0, 0.0, "dB", 0.1).read("/api/untest", "/level").write("/api/untest", r#"{"level": $v}"#)]);
        params::refresh(None);
        let me = || Who::named("xtm:e2e");
        rewindle::as_client(me(), || params::set("untest/level", &json!(-6.0))).unwrap();
        assert_eq!(params::value("untest/level"), json!(-6.0));
        let h = history("path=untest/level").unwrap();
        assert_eq!((h["changes"][0]["old"].clone(), h["changes"][0]["new"].clone(), h["changes"][0]["who"].clone()), (json!(-12.0), json!(-6.0), json!("xtm:e2e")));
        let r = rewindle::as_client(me(), || undo(r#"{"n": 1}"#)).unwrap();
        assert!(matches!(r, Reply::Json(200, _)));
        assert_eq!(params::value("untest/level"), json!(-12.0), "the old value is back");
        let h = history("path=untest/level").unwrap();
        let last = h["changes"].as_array().unwrap().last().unwrap().clone();
        assert_eq!((last["who"].clone(), last["by"].clone(), last["new"].clone()), (json!("undo"), json!("xtm:e2e"), json!(-12.0)));
        assert!(matches!(rewindle::as_client(me(), || undo(r#"{"n": 1}"#)).unwrap(), Reply::Json(404, _)), "nothing more of this client to undo");
        assert!(matches!(rewindle::as_client(me(), || undo(r#"{"redo": true}"#)).unwrap(), Reply::Json(200, _)));
        assert_eq!(params::value("untest/level"), json!(-6.0), "the redo takes the undo back");
    }

    #[test]
    fn refuses_a_value_that_changed_again() {
        // Nothing in the registry: the value now is null, not the "new" of the change.
        put_change(9_100_001, "un/gone", Who::named("xtm:r"));
        let r = undo(r#"{"rev": 9100001}"#).unwrap();
        assert!(matches!(r, Reply::Json(409, _)));
        assert!(matches!(undo(r#"{"rev": 18446744073709551615}"#).unwrap(), Reply::Json(404, _)), "no such change");
    }
}
