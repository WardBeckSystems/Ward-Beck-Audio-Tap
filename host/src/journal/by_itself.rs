// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What a module does by itself, for the command journal (XTM (Ward-Beck XTM console) #347): a ducker that goes down
//! because somebody talks has no command, so the journal of a take did not show it.
//!
//! Why a separate file: journal.rs writes commands as they come; this reads states and tells when one changed.
//!
//! What is told: the states that engage a change of gain, each as on or off. Not the gain itself: a take would be full of
//! samples of a gain that the audio already holds.
//! - The P160 (AUTOFADER) DUCKER of each POD16: `keyed`, the interrupt input has signal and the programme is down.
//! - The A566 (automatic mixer) DUCKER inputs (group X): `ducked`, the input is more than half of its DUCK depth down.
//!
//! Not told: the gain shares and the DIALOG lamps of the A566, and the modules that follow a level all the time (ambient
//! compensator, leveller, limiter, compressor).
//!
//! The line is an event like a command, with the route of the module, so that a reader finds it with the commands of
//! that module: `{"path": "/api/pods", "body": {"id": "POD16", "by_itself": {"keyed": true}}, "from": "tap/p160"}`.
//! `by_itself` is in no command that sets something, so a player has nothing to send.
//!
//! The states are read once each look of the journal's watch (journal.rs LOOK), so the time of a line is late by up to
//! one look. The first reading of a take tells nothing: the keyframe holds those states already.

use std::collections::BTreeMap;
use std::time::SystemTime;

use serde_json::{json, Value};

use super::{answer_of, append, state, Command};

/// One state that a module set by itself.
#[derive(Debug, PartialEq)]
pub(super) struct Own {
    /// the route of the module
    pub(super) path: &'static str,
    /// who the journal names as its origin
    pub(super) from: &'static str,
    /// the body of the line
    pub(super) body: Value,
}

/// The states as the last look found them, by the name of the module and of the thing in it.
#[derive(Default)]
pub(super) struct Watcher {
    seen: Option<BTreeMap<String, bool>>,
}

/// Gives the DUCKER of each POD16: (identifier, keyed).
fn pod_duckers(answer: &Value) -> Vec<(String, bool)> {
    let pods = answer["pods"].as_object().into_iter().flatten();
    pods.filter_map(|(identifier, pod)| Some((identifier.clone(), pod["keyed"].as_bool()?))).collect()
}

/// Gives the DUCKER inputs of the automatic mixer: (channel number from 1, ducked). An input is ducked when its gain is
/// more than half of its DUCK depth down, both in decibels.
fn mixer_duckers(answer: &Value) -> Vec<(String, bool)> {
    let inputs = answer["channels"].as_array().into_iter().flatten();
    inputs
        .filter(|input| input["group"].as_str() == Some("X") && input["auto"].as_bool() == Some(true))
        .filter_map(|input| {
            let depth = input["duck_db"].as_f64()?;
            Some((input["ch"].as_u64()?.to_string(), depth < 0.0 && input["gain_db"].as_f64()? < depth / 2.0))
        })
        .collect()
}

impl Watcher {
    /// Forgets what was seen: the next look tells nothing. Why: between two takes the states are not followed.
    pub(super) fn forget(&mut self) {
        self.seen = None;
    }

    /// Reads the states with `read` (a GET route to its answer) and gives a line for each one that changed since the
    /// last look. A module that does not answer keeps the states that it had.
    pub(super) fn look(&mut self, read: impl Fn(&str) -> Option<Value>) -> Vec<Own> {
        let mut now = self.seen.clone().unwrap_or_default();
        let mut told = Vec::new();
        let pods = read("/api/pods").map(|answer| pod_duckers(&answer)).unwrap_or_default();
        for (identifier, keyed) in pods {
            if now.insert(format!("p160/{identifier}"), keyed).is_some_and(|before| before != keyed) {
                told.push(Own { path: "/api/pods", from: "tap/p160", body: json!({"id": identifier, "by_itself": {"keyed": keyed}}) });
            }
        }
        let mixer = read("/api/a566").map(|answer| mixer_duckers(&answer)).unwrap_or_default();
        for (input, ducked) in mixer {
            if now.insert(format!("a566/{input}"), ducked).is_some_and(|before| before != ducked) {
                told.push(Own { path: "/api/a566", from: "tap/a566", body: json!({"ch": input.parse::<u64>().unwrap_or(0), "by_itself": {"ducked": ducked}}) });
            }
        }
        // The first look of a take only learns.
        if self.seen.replace(now).is_none() {
            told.clear();
        }
        told
    }
}

/// Writes what the modules did by themselves since the last look into the open journal. With no journal open, nothing
/// is followed. The states are read without the lock of the journal: a route can take its time.
pub(super) fn tell(own: &mut Watcher) {
    if state().open.is_none() {
        own.forget();
        return;
    }
    let told = own.look(answer_of);
    let mut state = state();
    for line in told {
        append(&mut state, &Command { at: SystemTime::now(), path: line.path.into(), body: line.body.to_string().into_bytes(), from: line.from.into(), cause: None });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answers(keyed: bool, gain_decibels: f64) -> impl Fn(&str) -> Option<Value> {
        move |path| match path {
            "/api/pods" => Some(json!({"pods": {"POD16": {"id": "POD16", "keyed": keyed}, "POD16.2": {"id": "POD16.2", "keyed": false}}})),
            "/api/a566" => Some(json!({"channels": [
                {"ch": 1, "group": "A", "auto": true, "duck_db": -15.0, "gain_db": -30.0},
                {"ch": 2, "group": "X", "auto": true, "duck_db": -20.0, "gain_db": gain_decibels},
                {"ch": 3, "group": "X", "auto": false, "duck_db": -20.0, "gain_db": -40.0}
            ]})),
            _ => None,
        }
    }

    #[test]
    fn the_first_look_learns_and_a_change_is_told_one_time() {
        let mut watcher = Watcher::default();
        assert_eq!(watcher.look(answers(true, 0.0)), [], "what stands at the start is in the keyframe");
        assert_eq!(watcher.look(answers(true, -3.0)), [], "nothing changed: a gain that moves a little is no state");
        let told = watcher.look(answers(false, -19.0));
        assert_eq!(
            told,
            [
                Own { path: "/api/pods", from: "tap/p160", body: json!({"id": "POD16", "by_itself": {"keyed": false}}) },
                Own { path: "/api/a566", from: "tap/a566", body: json!({"ch": 2, "by_itself": {"ducked": true}}) },
            ]
        );
        assert_eq!(watcher.look(answers(false, -19.0)), []);
        assert_eq!(watcher.look(answers(false, -1.0)).len(), 1, "the ducker came back up");
    }

    #[test]
    fn a_module_that_is_away_tells_nothing_and_a_new_take_learns_again() {
        let mut watcher = Watcher::default();
        watcher.look(answers(false, 0.0));
        assert_eq!(watcher.look(|_| None), [], "no answer is no change");
        assert_eq!(watcher.look(answers(true, 0.0)).len(), 1, "the state from before the silence still counts");
        watcher.forget();
        assert_eq!(watcher.look(answers(false, 0.0)), []);
    }
}
