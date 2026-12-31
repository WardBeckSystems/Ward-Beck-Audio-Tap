// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the changeover for the Tap host: /api/changeover, the device and the parameters.
//!
//! Why a separate file: the connection to the host is one job. The host calls `plug`.

use crate::engine::{Condition, ReturnMode, Side, Transition};
use wbs_plugin::params::Parameter;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin. Why: the host finds the routes, the device and the start through the trait.
struct ChangeoverPlugin;

impl Plugin for ChangeoverPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "changeover"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let state = crate::lock();
        let reads: Vec<String> = state.configuration.sources.iter().map(|flows| flows.audio.clone()).filter(|flow| !flow.is_empty()).collect();
        vec![wbs_plugin::Device {
            id: "m445".into(),
            label: "M445 CHANGEOVER".into(),
            kind: "changeover".into(),
            on: !reads.is_empty(),
            writes: if reads.is_empty() { vec![] } else { vec![crate::OUTPUT_FLOW.into()] },
            reads,
            endpoints: vec!["/api/changeover".into()],
            extra: serde_json::json!({"active": state.selector.active.word(), "automatic": state.selector.automatic}),
        }]
    }
    fn start(&self) {
        crate::worker::start();
        crate::picture::start();
        crate::follow::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/changeover").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/changeover").then(|| loads_object(body).and_then(|request| crate::post(&request)).map(|reply| json_reply(&reply)))
    }
}

/// The application, as it declares itself (wbs_plugin::shape). Why: the changeover output is its flow; its face is in
/// the FILTERS bucket of the console.
static APP: wbs_plugin::shape::App = wbs_plugin::shape::App { name: "CHANGEOVER", model: "M445", domain: wbs_plugin::shape::Domain::Filters, flows: &["wbs-changeover-"] };

/// Registers the plugin, its path step and its parameters. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&ChangeoverPlugin);
    wbs_plugin::path::provide(crate::hop);
    wbs_plugin::shape::declare(&APP);
    wbs_plugin::params::declare(params());
}

/// Every control and lamp as a parameter (IS-12, IS-07, LOGIC). A take and the AUTO key change the programme, so they
/// are `on_air` (LOGIC needs ARM).
pub fn params() -> Vec<Parameter> {
    const MODULE: &str = "changeover";
    const API: &str = "/api/changeover";
    let title = |text: &str| format!("M445 · {text}");
    let (holds, transitions) = (crate::HOLD_SECONDS, crate::TRANSITION_SECONDS);
    let mut parameters = vec![
        Parameter::action(MODULE, "changeover/take_primary", title("PRIMARY")).write(API, r#"{"take": "primary"}"#).on_air(),
        Parameter::action(MODULE, "changeover/take_secondary", title("SECONDARY")).write(API, r#"{"take": "secondary"}"#).on_air(),
        Parameter::boolean(MODULE, "changeover/automatic", title("AUTO")).read(API, "/automatic").write(API, r#"{"automatic": $v}"#).on_air(),
        Parameter::boolean(MODULE, "changeover/on_secondary", title("SECONDARY ON AIR")).read(API, "/on_secondary"),
        Parameter::boolean(MODULE, "changeover/return_ready", title("PRIMARY READY")).read(API, "/return_ready"),
        Parameter::options(MODULE, "changeover/return", title("RETURN"), &ReturnMode::WORDS).read(API, "/return").write(API, r#"{"return": $v}"#),
        Parameter::number(MODULE, "changeover/return_hold", title("RETURN HOLD"), holds.0, holds.1, "s", 1.0).read(API, "/return_hold_s").write(API, r#"{"return_hold_s": $v}"#),
        Parameter::options(MODULE, "changeover/transition", title("TRANSITION"), &Transition::WORDS).read(API, "/transition").write(API, r#"{"transition": $v}"#),
        Parameter::number(MODULE, "changeover/transition_time", title("TRANSITION TIME"), transitions.0, transitions.1, "s", 0.05).read(API, "/transition_s").write(API, r#"{"transition_s": $v}"#),
        Parameter::number(MODULE, "changeover/clear", title("CLEAR TIME"), holds.0, holds.1, "s", 0.5).read(API, "/clear_s").write(API, r#"{"clear_s": $v}"#),
    ];
    for condition in Condition::ALL {
        let word = condition.word();
        let name = word.to_uppercase().replace('_', " ");
        let path = |setting: &str| format!("changeover/{word}/{setting}");
        parameters.push(Parameter::boolean(MODULE, path("on"), title(&format!("{name} ON"))).read(API, format!("/conditions/{word}/on")).write(API, format!(r#"{{"condition": "{word}", "on": $v}}"#)));
        parameters.push(Parameter::number(MODULE, path("hold"), title(&format!("{name} HOLD")), holds.0, holds.1, "s", 0.5).read(API, format!("/conditions/{word}/hold_s")).write(API, format!(r#"{{"condition": "{word}", "hold_s": $v}}"#)));
        if let Some((lowest, highest, unit)) = condition.threshold_range() {
            let step = if unit.is_empty() { 0.05 } else { 1.0 };
            parameters.push(Parameter::number(MODULE, path("threshold"), title(&format!("{name} THRESHOLD")), lowest, highest, unit, step).read(API, format!("/conditions/{word}/threshold")).write(API, format!(r#"{{"condition": "{word}", "threshold": $v}}"#)));
        }
        for side in Side::BOTH {
            let side = side.word();
            parameters.push(Parameter::boolean(MODULE, format!("changeover/{side}/{word}"), title(&format!("{} {name}", side.to_uppercase()))).read(API, format!("/sources/{side}/faults/{word}")));
        }
    }
    parameters
}

#[cfg(test)]
mod tests {
    /// Every parameter reads a value in GET, each write is a request the changeover takes, and each path is one.
    #[test]
    fn every_parameter_reads_and_writes() {
        let status = crate::status();
        let mut seen = std::collections::HashSet::new();
        for parameter in super::params() {
            assert!(seen.insert(parameter.path.clone()), "{} twice", parameter.path);
            if let Some((_, pointer)) = &parameter.get {
                assert!(status.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
            if let Some((_, body)) = &parameter.set {
                let value = parameter.get.as_ref().and_then(|(_, pointer)| status.pointer(pointer)).cloned().unwrap_or_default();
                let request: serde_json::Value = serde_json::from_str(&body.replace("$v", &value.to_string())).unwrap_or_else(|error| panic!("{}: {error}", parameter.path));
                assert!(crate::apply(&mut crate::State::default(), request.as_object().unwrap()).is_ok(), "{}: {request}", parameter.path);
            }
        }
    }
}
