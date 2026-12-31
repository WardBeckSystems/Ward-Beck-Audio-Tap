// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the telephone for the Tap host: /api/telephone, the device and the parameters.
//!
//! Why a separate file: the connection to the host is one job. The host calls `plug`.

use wbs_plugin::params::Parameter;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct TelephonePlugin;

impl Plugin for TelephonePlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "telephone"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let state = crate::lock();
        let lines: Vec<usize> = (0..crate::LINES).filter(|&index| !state.lines[index].settings.exchange.is_empty()).collect();
        vec![wbs_plugin::Device {
            id: "m446".into(),
            label: "M447 TELEPHONE".into(),
            kind: "telephone".into(),
            on: !lines.is_empty(),
            writes: lines.iter().map(|&index| crate::worker::receive_flow(index)).collect(),
            reads: lines.iter().flat_map(|&index| state.lines[index].settings.send.clone()).collect(),
            endpoints: vec!["/api/telephone".into()],
            extra: serde_json::json!({"lines": lines.len()}),
        }]
    }
    fn start(&self) {
        crate::worker::start();
        crate::calls::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/telephone").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/telephone").then(|| loads_object(body).and_then(|request| crate::post(&request)).map(|reply| json_reply(&reply)))
    }
    fn quiet_post(&self, path: &str, body: &str) -> bool {
        // the host logs each POST body: one with a password is not logged
        path == "/api/telephone" && body.contains("\"password\"")
    }
}

/// The application, as it declares itself (wbs_plugin::shape): in the INTERCOM bucket.
static APP: wbs_plugin::shape::App = wbs_plugin::shape::App { name: "TELEPHONE", model: "M447", domain: wbs_plugin::shape::Domain::Intercom, flows: &["wbs-telephone-"] };

/// Registers the plugin, its path step and its parameters. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&TelephonePlugin);
    wbs_plugin::path::provide(crate::hop);
    wbs_plugin::shape::declare(&APP);
    wbs_plugin::params::declare(params());
}

/// The keys and lamps of each line as parameters (IS-12, IS-07, LOGIC). What changes what is on air is `on_air`.
pub fn params() -> Vec<Parameter> {
    const MODULE: &str = "telephone";
    const API: &str = "/api/telephone";
    let mut parameters = Vec::new();
    for index in 0..crate::LINES {
        let number = index + 1;
        let path = |word: &str| format!("telephone/{number}/{word}");
        let title = |text: &str| format!("M447 · LINE {number} {text}");
        let body = |word: &str, value: &str| format!(r#"{{"line": {number}, "{word}": {value}}}"#);
        parameters.push(Parameter::action(MODULE, path("answer"), title("ANSWER")).write(API, body("answer", "true")));
        parameters.push(Parameter::action(MODULE, path("drop"), title("DROP")).write(API, body("drop", "true")).on_air());
        parameters.push(Parameter::boolean(MODULE, path("on_air"), title("ON AIR")).read(API, format!("/lines/{index}/on_air")).write(API, body("on_air", "$v")).on_air());
        parameters.push(Parameter::boolean(MODULE, path("hold"), title("HOLD")).read(API, format!("/lines/{index}/held")).write(API, body("hold", "$v")).on_air());
        for key in crate::presets::KEYS {
            parameters.push(Parameter::action(MODULE, path(&format!("preset_{}", key.to_ascii_lowercase())), title(&format!("PRESET {key}"))).write(API, body("recall_preset", &format!("\"{key}\""))));
        }
        parameters.push(Parameter::text(MODULE, path("call"), title("CALL")).read(API, format!("/lines/{index}/call")));
        parameters.push(Parameter::text(MODULE, path("caller"), title("CALLER")).read(API, format!("/lines/{index}/caller")));
        parameters.push(Parameter::text(MODULE, path("registration"), title("REGISTRATION")).read(API, format!("/lines/{index}/registration")));
        parameters.push(Parameter::text(MODULE, path("label"), title("LABEL")).read(API, format!("/lines/{index}/label")).write(API, body("label", "$v")));
    }
    parameters
}

#[cfg(test)]
mod tests {
    /// Every parameter that reads finds a value in GET, and no path is twice.
    #[test]
    fn every_parameter_reads() {
        let status = crate::status();
        let mut seen = std::collections::HashSet::new();
        for parameter in super::params() {
            assert!(seen.insert(parameter.path.clone()), "{} twice", parameter.path);
            if let Some((_, pointer)) = &parameter.get {
                assert!(status.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
        }
    }
}
