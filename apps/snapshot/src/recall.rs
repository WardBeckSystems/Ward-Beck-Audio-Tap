// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The recall of a snapshot: what to change, in which order, and the fade of the faders.
//!
//! Why a separate file: the store keeps the snapshots; a recall changes the console.
//!
//! - Only what differs from the snapshot is written.
//! - The order is: keys that close (off, mute on), routes, equalisers, levels, keys that open. So a signal is never
//!   open on a route that is not the snapshot's yet.
//! - With a fade time, only the faders (levels in decibels) move over that time, along a straight line in decibels;
//!   all else changes at once. A fader that the operator moves during the fade is left where the operator put it.
//! - A new recall ends a running fade.
//! - The command journal holds a fade as one ramp for each fader, not as its steps (XTM (Ward-Beck XTM console) #347 and
//!   #350): a line of POST /api/params with `was`, `value` and `over_seconds`. A fade that a newer recall or an undo ends
//!   gets one more line for each fader that still moved: the level where it stopped. A fader that the operator takes has
//!   the operator's own command as its end.

use crate::scope;
use crate::store::{Safe, Snapshot};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use wbs_plugin::params::{self, Entry};
use wbs_plugin::reply::Reply;
use wbs_plugin::rewindle::{self, Who};

/// The route of the router's destinations.
const ROUTER: &str = "/api/router";
/// The route of a recall.
const SNAPSHOT: &str = "/api/snapshot";
/// The time between two steps of a fade.
const STEP: Duration = Duration::from_millis(50);
/// The longest fade, in seconds.
pub const LONGEST_FADE: f64 = 600.0;
/// How far, in decibels, a level may be from the values that the fade wrote and still be the fade's own.
const OWN_DECIBELS: f64 = 0.6;
/// How many written values the fade remembers: a read can be some steps old.
const REMEMBERED: usize = 10;

/// The number of the recall that runs: a fade of an older one stops.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// The route under which the ramps of a fade stand in the command journal: each names its parameter.
const PARAMETERS: &str = "/api/params";

/// Held while a step of a fade writes. Why: a new recall waits for the step in flight, so that no old step writes
/// after it. It holds the faders of the fade that runs, each with the level last written: `stop_fade` tells the command
/// journal where they stopped.
static FADE_WRITES: Mutex<Vec<(String, f64)>> = Mutex::new(Vec::new());

/// One change of one parameter.
#[derive(Clone)]
pub struct Change {
    pub entry: Entry,
    pub target: Value,
    /// the place in the order of the recall
    pub order: u8,
}

/// What a recall did, or will do.
#[derive(Default)]
pub struct Plan {
    /// changes to write at once, in order
    pub immediate: Vec<Change>,
    /// faders that move over the fade time
    pub faded: Vec<Change>,
    /// router destinations to set
    pub router: Vec<Value>,
    /// parameters of the snapshot that the Tap does not have now
    pub missing: usize,
}

/// Gives the place of a change in the order: close first, then routes, equalisers, levels, and open last. The pick
/// between the two inputs of a strip comes with the keys that open: after the sources and the trims of both inputs, so
/// that the picked input has its source (the rack refuses a pick of an input with none; XTM (Ward-Beck XTM console) #429).
fn order_of(entry: &Entry, part: &str, target: &Value) -> u8 {
    let word = entry.param.path.rsplit('/').next().unwrap_or("");
    if word == "input_pick" {
        return 4;
    }
    let closes = match word {
        "mute" => Some(target == &json!(true)),
        "on" if part != "routes" => Some(target == &json!(false)),
        _ => None,
    };
    match (closes, part) {
        (Some(true), _) => 0,
        (Some(false), _) => 4,
        (None, "routes") => 1,
        (None, "faders" | "buses" | "monitor") => 3,
        _ => 2,
    }
}

/// Gives the key and number of a router destination: ("out", 3).
fn destination(entry: &Value) -> Option<(&'static str, u64)> {
    ["out", "ins_ch", "ins_sg", "ins_pre_eq", "ins_post"].into_iter().find_map(|kind| entry[kind].as_u64().map(|number| (kind, number)))
}

/// Gives the routed destinations of the router's status, each as {kind: number, inputs}. Empty with no router.
pub fn router_routes() -> Vec<Value> {
    let Some(status) = wbs_plugin::route_get(ROUTER, "").and_then(|result| params::reply_value(&result)) else { return Vec::new() };
    status["outputs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|output| {
            let kind = output["kind"].as_str()?;
            let number = output["n"].as_u64()?;
            let mut route = serde_json::Map::new();
            route.insert(kind.to_string(), json!(number));
            route.insert("inputs".to_string(), output["inputs"].clone());
            Some(Value::Object(route))
        })
        .collect()
}

/// Makes the plan of a recall of `snapshot`: the parts in `parts`, without the safes.
pub fn plan(snapshot: &Snapshot, parts: &BTreeSet<String>, safe: &Safe, fade_seconds: f64, now: &[Entry], routes_now: &[Value]) -> Plan {
    let wanted = |part: &str| parts.contains(part) && !safe.parts.contains(part);
    let mut plan = Plan::default();
    let present: BTreeMap<&str, &Entry> = now.iter().map(|entry| (entry.param.path.as_str(), entry)).collect();
    for (path, target) in &snapshot.values {
        let Some(entry) = present.get(path.as_str()) else {
            plan.missing += 1;
            continue;
        };
        let Some(part) = scope::part_of(&entry.param) else { continue };
        if !wanted(part) || safe.holds(path) || entry.value == *target || entry.value.is_null() {
            continue;
        }
        let change = Change { entry: (*entry).clone(), target: target.clone(), order: order_of(entry, part, target) };
        if fade_seconds > 0.0 && scope::fades(&entry.param) {
            plan.faded.push(change);
        } else {
            plan.immediate.push(change);
        }
    }
    plan.immediate.sort_by_key(|change| change.order);
    if wanted("routes") {
        for route in &snapshot.router {
            let Some((kind, number)) = destination(route) else { continue };
            let held = safe.holds(&format!("router/{kind}/{number}"));
            let same = routes_now.iter().any(|other| destination(other) == Some((kind, number)) && other["inputs"] == route["inputs"]);
            if !held && !same {
                plan.router.push(route.clone());
            }
        }
    }
    plan
}

/// Gives what `plan` is about to change, as it is now: a snapshot whose recall undoes the plan. `routes_now` are the
/// router's destinations before; `page` and `parts` are the caller's own.
pub fn before(plan: &Plan, routes_now: &[Value], page: Value, parts: BTreeSet<String>) -> Snapshot {
    let values = plan.immediate.iter().chain(&plan.faded).map(|change| (change.entry.param.path.clone(), change.entry.value.clone())).collect();
    let router = plan
        .router
        .iter()
        .filter_map(|route| {
            let (kind, number) = destination(route)?;
            let now = routes_now.iter().find(|other| destination(other) == Some((kind, number)));
            // a destination with nothing on it is not in the router's status
            let mut empty = route.clone();
            empty["inputs"] = json!([]);
            Some(now.cloned().unwrap_or(empty))
        })
        .collect();
    Snapshot { values, router, page, parts, ..Snapshot::default() }
}

/// Stops a running fade and waits for its step in flight. Gives the number of the recall that runs now.
///
/// The command journal hears where each fader of the stopped fade stands, before the caller changes anything: its ramp
/// ends there.
pub fn stop_fade() -> u64 {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let stopped = std::mem::take(&mut *FADE_WRITES.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
    for (path, level) in stopped {
        tell_journal(&json!({"path": path, "value": tenths(level)}));
    }
    generation
}

/// Gives a level as the fade writes it: to one tenth of a decibel.
fn tenths(level: f64) -> f64 {
    (level * 10.0).round() / 10.0
}

/// Tells the command journal one line of a fade: a ramp, or where a fader stopped. Nothing is set by it. The line has
/// the recall as its cause, whatever started the caller (a page, LOGIC, a control protocol).
fn tell_journal(fields: &Value) {
    wbs_plugin::command::within(SNAPSHOT, || {
        let _ = wbs_plugin::command::run(PARAMETERS, &fields.to_string(), || Some(Ok(Reply::Empty(200))));
    });
}

/// Gives the line of the command journal for one fader of a fade: from `from` to `to` over `length`.
fn ramp_line(path: &str, from: f64, to: f64, length: Duration) -> Value {
    json!({"path": path, "value": tenths(to), "was": tenths(from), "over_seconds": length.as_secs_f64()})
}

/// Posts the value of one parameter to its module. Gives the cause when the module refuses it.
fn write(entry: &Entry, value: &Value) -> Result<(), String> {
    let (path, body) = entry.param.body(value)?;
    match wbs_plugin::route_post(&path, &body.to_string()) {
        Some(Ok(Reply::Json(status, _))) if status >= 400 => Err(format!("{}: HTTP {status}", entry.param.path)),
        Some(Ok(_)) => Ok(()),
        Some(Err(failure)) => Err(format!("{}: {failure}", entry.param.path)),
        None => Err(format!("{}: nobody answers", entry.param.path)),
    }
}

/// Writes the plan: the changes at once now, then the fade in its own thread. The changes are logged as `who`'s.
/// Gives the causes of the writes that failed.
pub fn run(plan: Plan, fade_seconds: f64, who: Who) -> Vec<String> {
    let generation = stop_fade();
    let mut failures = Vec::new();
    rewindle::as_client(who.clone(), || {
        // the router's destinations stand with the other routes: after the keys that close
        let (first, rest): (Vec<&Change>, Vec<&Change>) = plan.immediate.iter().partition(|change| change.order == 0);
        for change in first {
            failures.extend(write(&change.entry, &change.target).err());
        }
        for route in &plan.router {
            match wbs_plugin::route_post(ROUTER, &route.to_string()) {
                Some(Ok(Reply::Json(status, _))) if status < 400 => {}
                _ => failures.push(format!("{ROUTER}: {route} not set")),
            }
        }
        for change in rest {
            failures.extend(write(&change.entry, &change.target).err());
        }
    });
    if !plan.faded.is_empty() {
        let faded = plan.faded;
        // The steps of the fade are a part of the recall for the command journal, also on their own thread.
        wbs_plugin::spawn_named("snapshot-fade", move || {
            wbs_plugin::command::within(SNAPSHOT, || fade(faded, Duration::from_secs_f64(fade_seconds), generation, who))
        });
    }
    failures
}

/// Gives the level `fraction` (0 … 1) of the way from `from` to `to`.
pub fn between(from: f64, to: f64, fraction: f64) -> f64 {
    from + (to - from) * fraction.clamp(0.0, 1.0)
}

/// Tells if a level read now is one that the fade itself wrote. When not, the operator moved the fader.
fn is_own(read: f64, written: &VecDeque<f64>) -> bool {
    let low = written.iter().copied().fold(f64::INFINITY, f64::min);
    let high = written.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    read >= low - OWN_DECIBELS && read <= high + OWN_DECIBELS
}

/// One fader of a fade: the change, where it starts and ends, and the levels that the fade wrote last.
type Moving = (Change, f64, f64, VecDeque<f64>);

/// Starts the fade `generation` for the command journal: one ramp for each fader. Gives false when a newer recall has
/// started already: nothing moves then, and nothing is told.
fn begin_fade(moving: &[Moving], length: Duration, generation: u64, who: &Who) -> bool {
    let mut running = FADE_WRITES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if GENERATION.load(Ordering::SeqCst) != generation {
        return false;
    }
    *running = moving.iter().map(|(change, from, _, _)| (change.entry.param.path.clone(), *from)).collect();
    rewindle::as_client(who.clone(), || {
        for (change, from, to, _) in moving {
            tell_journal(&ramp_line(&change.entry.param.path, *from, *to, length));
        }
    });
    true
}

/// Writes one step of the fade at `fraction` of its way. The steps are a part of the ramps that the command journal has
/// already (`within` PARAMETERS: not heard again).
fn fade_step(moving: &mut [Moving], fraction: f64, who: &Who) {
    wbs_plugin::command::within(PARAMETERS, || {
        rewindle::as_client(who.clone(), || {
            for (change, from, to, written) in moving.iter_mut() {
                let level = between(*from, *to, fraction);
                if write(&change.entry, &json!(tenths(level))).is_ok() {
                    written.push_back(level);
                    if written.len() > REMEMBERED {
                        written.pop_front();
                    }
                }
            }
        });
    });
}

/// Moves the faders of `changes` to their targets over `length`. Stops when a newer recall starts.
fn fade(changes: Vec<Change>, length: Duration, generation: u64, who: Who) {
    let started = Instant::now();
    let gets: BTreeSet<String> = changes.iter().filter_map(|change| change.entry.param.get.as_ref().map(|get| get.0.clone())).collect();
    let mut moving: Vec<Moving> = changes
        .into_iter()
        .filter_map(|change| {
            let from = change.entry.value.as_f64()?;
            let to = change.target.as_f64()?;
            Some((change, from, to, VecDeque::from([from])))
        })
        .collect();
    if !begin_fade(&moving, length, generation, &who) {
        return;
    }
    while !moving.is_empty() && !wbs_common::is_shutting_down() {
        std::thread::sleep(STEP);
        let mut running = FADE_WRITES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }
        let fraction = started.elapsed().as_secs_f64() / length.as_secs_f64();
        params::want();
        params::refresh(Some(&gets));
        moving.retain(|(change, _, _, written)| params::value(&change.entry.param.path).as_f64().is_none_or(|read| is_own(read, written)));
        fade_step(&mut moving, fraction, &who);
        // A fader that reached its end, or that the operator took, has no stop to tell.
        *running = if fraction >= 1.0 { Vec::new() } else { moving.iter().filter_map(|(change, _, _, written)| Some((change.entry.param.path.clone(), *written.back()?))).collect() };
        if fraction >= 1.0 {
            return;
        }
    }
    FADE_WRITES.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use wbs_plugin::params::Parameter;

    /// Makes an entry of the registry for a test.
    fn entry(path: &str, value: Value) -> Entry {
        let made = if value.is_boolean() { Parameter::boolean("faders", path, path) } else { Parameter::number("faders", path, path, -80.0, 10.0, "dB", 0.1) };
        Entry { param: made.read("/api/faders", "/x").write("/api/faders", r#"{"x": $v}"#), value, rev: 1 }
    }

    /// Gives the paths of changes.
    fn paths(changes: &[Change]) -> Vec<&str> {
        changes.iter().map(|change| change.entry.param.path.as_str()).collect()
    }

    /// Makes a snapshot and the console now: four settings differ.
    fn console() -> (Snapshot, Vec<Entry>) {
        let values = [("faders/1/level", json!(-6.0)), ("faders/1/on", json!(true)), ("faders/1/m1", json!(true)), ("faders/2/on", json!(false)), ("faders/2/level", json!(-10.0))];
        let snapshot = Snapshot { values: values.iter().map(|(path, value)| (path.to_string(), value.clone())).collect(), ..Snapshot::default() };
        let now = vec![entry("faders/1/level", json!(-20.0)), entry("faders/1/on", json!(false)), entry("faders/1/m1", json!(false)), entry("faders/2/on", json!(true)), entry("faders/2/level", json!(-10.0))];
        (snapshot, now)
    }

    /// Gives all the parts.
    fn all_parts() -> BTreeSet<String> {
        scope::PARTS.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn a_recall_writes_only_what_differs_and_closes_before_it_opens() {
        let (snapshot, now) = console();
        let plan = plan(&snapshot, &all_parts(), &Safe::default(), 0.0, &now, &[]);
        assert_eq!(paths(&plan.immediate), ["faders/2/on", "faders/1/m1", "faders/1/level", "faders/1/on"]);
        assert!(plan.faded.is_empty() && plan.missing == 0);
    }

    /// A recall of both inputs of a strip: the sources first, then the trims, and the pick last.
    #[test]
    fn a_recall_of_both_inputs_writes_the_pick_last() {
        let text = |path: &str, value: &str| Entry { param: Parameter::text("faders", path, path).read("/api/faders", "/x").write("/api/faders", r#"{"x": $v}"#), value: json!(value), rev: 1 };
        let pick = Entry { param: Parameter::options("faders", "faders/3/input_pick", "PICK", &["1", "2"]).read("/api/faders", "/x").write("/api/faders", r#"{"x": $v}"#), value: json!("1"), rev: 1 };
        let now = vec![pick, entry("faders/3/second/sens", json!(0.0)), entry("faders/3/sens", json!(0.0)), text("faders/3/second/input", ""), text("faders/3/input", "wbs-old"), entry("faders/3/on", json!(false))];
        let values = [("faders/3/input_pick", json!("2")), ("faders/3/second/sens", json!(-4.0)), ("faders/3/sens", json!(2.0)), ("faders/3/second/input", json!("wbs-mic-b")), ("faders/3/input", json!("wbs-mic-a")), ("faders/3/on", json!(true))];
        let snapshot = Snapshot { values: values.iter().map(|(path, value)| (path.to_string(), value.clone())).collect(), ..Snapshot::default() };
        let plan = plan(&snapshot, &all_parts(), &Safe::default(), 0.0, &now, &[]);
        assert_eq!(paths(&plan.immediate), ["faders/3/input", "faders/3/second/input", "faders/3/second/sens", "faders/3/sens", "faders/3/input_pick", "faders/3/on"]);
    }

    #[test]
    fn a_scope_and_the_safes_leave_settings_alone() {
        let (snapshot, now) = console();
        let only = BTreeSet::from(["faders".to_string()]);
        assert_eq!(paths(&plan(&snapshot, &only, &Safe::default(), 0.0, &now, &[]).immediate), ["faders/1/level"]);
        let safe = Safe { parts: ["routes".to_string()].into(), paths: ["faders/1".to_string()].into() };
        assert_eq!(paths(&plan(&snapshot, &all_parts(), &safe, 0.0, &now, &[]).immediate), ["faders/2/on"]);
    }

    #[test]
    fn with_a_fade_only_the_levels_move() {
        let (snapshot, now) = console();
        let plan = plan(&snapshot, &all_parts(), &Safe::default(), 3.0, &now, &[]);
        assert_eq!(paths(&plan.faded), ["faders/1/level"]);
        assert_eq!(plan.immediate.len(), 3);
    }

    #[test]
    fn the_router_is_set_where_it_differs_and_is_not_safe() {
        let snapshot = Snapshot { router: vec![json!({"out": 1, "inputs": ["a"]}), json!({"out": 2, "inputs": []}), json!({"out": 3, "inputs": ["b"]})], ..Snapshot::default() };
        let now = [json!({"out": 1, "inputs": []}), json!({"out": 2, "inputs": []}), json!({"out": 3, "inputs": []})];
        let safe = Safe { paths: ["router/out/3".to_string()].into(), ..Safe::default() };
        assert_eq!(plan(&snapshot, &all_parts(), &safe, 0.0, &[], &now).router, [json!({"out": 1, "inputs": ["a"]})]);
    }

    #[test]
    fn what_is_kept_before_a_recall_undoes_it() {
        let (snapshot, now) = console();
        let snapshot = Snapshot { router: vec![json!({"out": 1, "inputs": ["a"]}), json!({"out": 2, "inputs": ["b"]})], ..snapshot };
        let routes = [json!({"out": 1, "inputs": ["c"]})];
        let made = plan(&snapshot, &all_parts(), &Safe::default(), 3.0, &now, &routes);
        let kept = before(&made, &routes, Value::Null, all_parts());
        assert_eq!(kept.values.len(), 4, "the faded level is kept too");
        assert_eq!(kept.values["faders/1/level"], json!(-20.0));
        assert_eq!(kept.router, [json!({"out": 1, "inputs": ["c"]}), json!({"out": 2, "inputs": []})]);
    }

    #[test]
    fn the_journal_line_of_a_fade_is_one_ramp() {
        assert_eq!(
            ramp_line("faders/1/level", -20.04, -6.0, Duration::from_millis(2500)),
            json!({"path": "faders/1/level", "value": -6.0, "was": -20.0, "over_seconds": 2.5})
        );
    }

    #[test]
    fn a_fade_line_and_an_operators_hand() {
        assert_eq!((between(-20.0, -10.0, 0.5), between(-20.0, -10.0, 2.0)), (-15.0, -10.0));
        let written = VecDeque::from([-20.0, -19.0]);
        assert!(is_own(-19.3, &written) && !is_own(-30.0, &written) && !is_own(-10.0, &written));
    }
}
