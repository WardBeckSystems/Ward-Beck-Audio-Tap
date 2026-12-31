// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the shows to the Tap host: the /api/shows routes and the parameters.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the rules. The parameters make each
//! state (XTM (Ward-Beck XTM console) #399) readable and settable by LOGIC, IS-07, IS-12, Ember+ and OSC (Open Sound Control), with no page open.

use crate::venues::VENUES;
use crate::SLOTS;
use wbs_plugin::params::Parameter;
use wbs_plugin::reply::{json_error, loads_object};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The shows as a host plugin. Why: the host registers one value for each plugin.
struct ShowsPlugin;

const MODULE: &str = "shows";
const API: &str = "/api/shows";
/// The values of a show's state. The empty word is first: it means no show in the slot, or not known yet. IS-07
/// publishes the first option until the first read, and a false `off_air` there would put a light out.
const SHOW_STATES: [&str; 4] = ["", "off_air", "rehearse", "on_air"];
/// The values of a venue's state. `off_air` is first, so that the value before the first read is dark.
const VENUE_STATES: [&str; 3] = ["off_air", "rehearse", "on_air"];

impl Plugin for ShowsPlugin {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        MODULE
    }
    /// Answers GET /api/shows. Why: each page reads it each second.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == API).then(|| Ok(json_reply(&crate::status())))
    }
    /// Answers POST /api/shows with the new GET. A refused request gives status 400 and {"error": …}.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == API).then(|| {
            let request = loads_object(body)?;
            Ok(match crate::post(&request) {
                Ok(answer) => json_reply(&answer),
                Err(error) => json_error(400, &error),
            })
        })
    }
}

/// Plugs the shows into the host and declares the parameters. Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&ShowsPlugin);
    wbs_plugin::params::declare(params());
}

/// Every state as a parameter: the state, the name and the venue of each slot, the console state, and the state of
/// each venue (XTM #399, XTM #450).
///
/// Why: all slots are declared at the start, so that a controller sees a show that is declared later. Only the state
/// of a show can be set. It is marked `on_air`: it can take a signal off the air.
pub fn params() -> Vec<Parameter> {
    let mut parameters = Vec::new();
    for slot in 1..=SLOTS {
        let index = slot - 1;
        // An undo must never put a show back on the air, or take it off: the state is not in the change log.
        parameters.push(Parameter::options(MODULE, format!("shows/{slot}/state"), format!("SHOW {slot} · STATE"), &SHOW_STATES).read(API, format!("/states/{index}")).write(API, format!(r#"{{"action": "state", "slot": {slot}, "state": $v}}"#)).on_air().without_undo());
        parameters.push(Parameter::text(MODULE, format!("shows/{slot}/name"), format!("SHOW {slot} · NAME")).read(API, format!("/names/{index}")));
        parameters.push(Parameter::text(MODULE, format!("shows/{slot}/venue"), format!("SHOW {slot} · VENUE")).read(API, format!("/venues/{index}")));
    }
    parameters.push(Parameter::options(MODULE, "shows/console/state", "SHOWS · CONSOLE STATE", &SHOW_STATES).read(API, "/console"));
    for (index, venue) in VENUES.iter().enumerate() {
        let name = venue.to_uppercase();
        parameters.push(Parameter::boolean(MODULE, format!("venue/{venue}/on_air"), format!("VENUE {name} · ON AIR")).read(API, format!("/venue_states/{index}/on_air")));
        parameters.push(Parameter::options(MODULE, format!("venue/{venue}/state"), format!("VENUE {name} · STATE"), &VENUE_STATES).read(API, format!("/venue_states/{index}/state")));
    }
    parameters
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    /// Every parameter reads a value in GET, every write is JSON (JavaScript Object Notation) that the rules accept
    /// as a request, and every path is there once.
    #[test]
    fn parameters_read_and_write() {
        let status = crate::Shows::default().json();
        let mut seen = std::collections::HashSet::new();
        let parameters = super::params();
        assert_eq!(parameters.len(), 24 * 3 + 1 + 16);
        for parameter in parameters {
            assert!(seen.insert(parameter.path.clone()), "{} twice", parameter.path);
            let (_, pointer) = parameter.get.as_ref().unwrap();
            assert!(status.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            if let Some((_, body)) = &parameter.set {
                let request: serde_json::Value = serde_json::from_str(&body.replace("$v", "\"rehearse\"")).unwrap();
                assert_eq!(request["action"], "state");
                assert!(parameter.on_air && parameter.without_undo, "{}: guarded as on air, and no undo sets it", parameter.path);
            }
        }
    }

    /// A parameter sets the state of the show in its slot, and the venue parameters follow in the same answer.
    #[test]
    fn a_parameter_write_sets_the_state() {
        let mut shows = crate::tests::declared(&[("one", "arena")]);
        let parameter = super::params().into_iter().find(|parameter| parameter.path == "shows/1/state").unwrap();
        let (_, body) = parameter.body(&json!("on_air")).unwrap();
        shows.apply(body.as_object().unwrap(), 1).unwrap();
        let answer = shows.json();
        assert_eq!(answer.pointer("/states/0"), Some(&json!("on_air")));
        assert_eq!(answer.pointer("/venue_states/1/on_air"), Some(&json!(true)));
        assert_eq!(answer.pointer("/venue_states/1/state"), Some(&json!("on_air")));
        assert_eq!(answer.pointer("/console"), Some(&json!("on_air")));
    }
}
