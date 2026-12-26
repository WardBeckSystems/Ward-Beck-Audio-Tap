// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The routes of REWINDLE: the change log (rewindle.rs) and the undo over it (XTM (Ward-Beck XTM console) #63).
//!
//! Why a separate file: rewindle.rs keeps the log. This file reads it for a client and sets old values again.
//!
//!   GET  /api/params/history[?since=rev][&path=p]  {rev, changes: [{rev, path, label, old, new, at, who, undone,
//!                                                  undoes?, redoes?, by?}]}  (newest last; rev = the newest rev)
//!   POST /api/params/undo {rev}                    Sets the old value of that change again.
//!   POST /api/params/undo {n: 1}                   Undoes the last change of this client (Control+Z).
//!   POST /api/params/undo {redo: true}             Takes back the last undo of this client (Control+Shift+Z).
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
    let list: Vec<Value> = log.changes.iter().filter(|change| change.rev > since && path.as_deref().is_none_or(|wanted| wanted == change.path)).map(Change::json).collect();
    let rev = log.changes.iter().map(|change| change.rev).max().unwrap_or(0);
    Ok(json!({"rev": rev, "changes": list}))
}

/// Gives the value of `path` now: a parameter from the registry, `state/<key>` from the statebase.
/// Why: an undo is refused when the value is no longer the one that the change set.
fn now_value(path: &str) -> Value {
    match path.strip_prefix("state/") {
        Some(key) => crate::route_get(STATEBASE, "").and_then(|result| params::reply_value(&result)).and_then(|state| state["values"].get(key).cloned()).unwrap_or(Value::Null),
        None => params::value(path),
    }
}

/// Sets `path` to `value` as client `who`: a parameter through the registry, `state/<key>` as a statebase want.
/// Why: the undo and the redo put an old value back the same way as a client would.
fn put(path: &str, value: &Value, who: Who) -> Result<(), String> {
    rewindle::as_client(who, || match path.strip_prefix("state/") {
        Some(key) => {
            let mut want = Map::new();
            want.insert(key.to_string(), value.clone());
            match crate::route_post(STATEBASE, &Value::Object(want).to_string()) {
                Some(Ok(Reply::Json(status, _))) if status >= 400 => Err(format!("{STATEBASE}: HTTP {status}")),
                Some(Ok(_)) => Ok(()),
                Some(Err(failure)) => Err(failure),
                None => Err(format!("{STATEBASE}: nobody answers")),
            }
        }
        None => params::set(path, value).map(|_| ()),
    })
}

/// Picks the change that the request means: {rev}, else {redo: true} (the last undo by `me`), else the last change
/// by `me`. Why: a click on a line gives its rev; Control+Z and Control+Shift+Z give only the client.
fn pick(request: &Map<String, Value>, me: &str) -> Option<Change> {
    let log = rewindle::log();
    if let Some(rev) = request.get("rev").and_then(Value::as_u64) {
        return log.changes.iter().find(|change| change.rev == rev).cloned();
    }
    let redo = request.get("redo").is_some_and(wbs_values::is_switched_on);
    log.changes
        .iter()
        .rev()
        .find(|change| {
            !change.undone
                && if redo {
                    change.who.name == "undo" && change.who.by.as_deref() == Some(me)
                } else {
                    change.who.name == me && change.who.undoes.is_none()
                }
        })
        .cloned()
}

/// Answers POST /api/params/undo. Gives the reply: 200 {ok, path, value, undoes}, 404 (no such change), 409 (refused).
///
/// Why: the operator undoes their last changes (Control+Z), or any line of the history.
pub fn undo(body: &str) -> Result<Reply, String> {
    let request = loads_obj(body)?;
    let me = rewindle::client().name;
    let Some(change) = pick(&request, &me) else {
        return Ok(json_error(404, "no such change in the log (it keeps 5 min, max. 1,000)"));
    };
    if change.undone {
        return Ok(json_error(409, &format!("change {} was undone already", change.rev)));
    }
    if now_value(&change.path) != change.new {
        let newer = rewindle::log().changes.iter().rev().find(|other| other.path == change.path && other.rev != change.rev && other.at >= change.at).map(|other| other.rev);
        let mut refusal = json!({"error": format!("{} changed again after change {}", change.label, change.rev), "newer": newer});
        refusal["path"] = json!(change.path);
        return Ok(Reply::Json(409, serde_json::to_vec(&refusal).unwrap_or_default()));
    }
    if !change.path.starts_with("state/") {
        let Some(entry) = params::find(&change.path) else { return Ok(json_error(404, &format!("no parameter {}", change.path))) };
        if entry.param.on_air && !request.get("arm").is_some_and(wbs_values::is_switched_on) {
            return Ok(json_error(409, &format!("{} can take signal off air: send \"arm\": true (as LOGIC needs ARM)", change.label)));
        }
    }
    // An undo of an undo is a redo: it is the client's change again.
    let who = if change.who.name == "undo" {
        Who { name: change.who.by.clone().unwrap_or_else(|| me.clone()), redoes: Some(change.rev), ..Who::default() }
    } else {
        Who { name: "undo".into(), undoes: Some(change.rev), by: Some(me.clone()), ..Who::default() }
    };
    if let Err(failure) = put(&change.path, &change.old, who) {
        return Ok(json_error(409, &failure));
    }
    if let Some(logged) = rewindle::log().changes.iter_mut().find(|logged| logged.rev == change.rev) {
        logged.undone = true;
    }
    Ok(json_reply(&json!({"ok": true, "path": change.path, "value": now_value(&change.path), "undoes": change.rev})))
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
        (path == "/api/params/history").then(|| history(query).map(|history| json_reply(&history)))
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
        let change = Change { rev, path: path.into(), label: path.into(), old: json!(1), new: json!(2), at: rewindle::now_milliseconds(), who, undone: false };
        rewindle::log().push(change, rewindle::now_milliseconds());
    }

    #[test]
    fn picks_the_clients_last_change_and_its_last_undo() {
        put_change(9_000_001, "un/a", Who::named("xtm:pick"));
        put_change(9_000_002, "un/b", Who::named("xtm:other"));
        put_change(9_000_003, "un/c", Who { name: "undo".into(), undoes: Some(9_000_001), by: Some("xtm:pick".into()), ..Who::default() });
        let request = |text: &str| loads_obj(text).unwrap();
        assert_eq!(pick(&request(r#"{"n": 1}"#), "xtm:pick").map(|change| change.rev), Some(9_000_001));
        assert_eq!(pick(&request(r#"{"redo": true}"#), "xtm:pick").map(|change| change.rev), Some(9_000_003));
        assert_eq!(pick(&request(r#"{"rev": 9000002}"#), "xtm:pick").map(|change| change.path), Some("un/b".into()));
        assert!(pick(&request(r#"{"n": 1}"#), "xtm:nobody").is_none());
        let history_answer = history("path=un/b").unwrap();
        assert_eq!(history_answer["changes"].as_array().unwrap().len(), 1);
        assert_eq!(history_answer["changes"][0]["who"], "xtm:other");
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
        let history_answer = history("path=untest/level").unwrap();
        assert_eq!((history_answer["changes"][0]["old"].clone(), history_answer["changes"][0]["new"].clone(), history_answer["changes"][0]["who"].clone()), (json!(-12.0), json!(-6.0), json!("xtm:e2e")));
        let reply = rewindle::as_client(me(), || undo(r#"{"n": 1}"#)).unwrap();
        assert!(matches!(reply, Reply::Json(200, _)));
        assert_eq!(params::value("untest/level"), json!(-12.0), "the old value is back");
        let history_answer = history("path=untest/level").unwrap();
        let last = history_answer["changes"].as_array().unwrap().last().unwrap().clone();
        assert_eq!((last["who"].clone(), last["by"].clone(), last["new"].clone()), (json!("undo"), json!("xtm:e2e"), json!(-12.0)));
        assert!(matches!(rewindle::as_client(me(), || undo(r#"{"n": 1}"#)).unwrap(), Reply::Json(404, _)), "nothing more of this client to undo");
        assert!(matches!(rewindle::as_client(me(), || undo(r#"{"redo": true}"#)).unwrap(), Reply::Json(200, _)));
        assert_eq!(params::value("untest/level"), json!(-6.0), "the redo takes the undo back");
    }

    #[test]
    fn refuses_a_value_that_changed_again() {
        // Nothing in the registry: the value now is null, not the "new" of the change.
        put_change(9_100_001, "un/gone", Who::named("xtm:r"));
        let reply = undo(r#"{"rev": 9100001}"#).unwrap();
        assert!(matches!(reply, Reply::Json(409, _)));
        assert!(matches!(undo(r#"{"rev": 18446744073709551615}"#).unwrap(), Reply::Json(404, _)), "no such change");
    }
}
