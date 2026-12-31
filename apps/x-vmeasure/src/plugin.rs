// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the VIDEO MEASURE bucket for the Tap host: the route, the three devices and the parameters (each
//! control and each readout of the X775, X776 and X777 one IS-12 property, IS-07 tally, LOGIC block and API (Application Programming Interface) card line).
//!
//! Why a separate file: the connection to the host is one job, apart from the bucket (lib.rs). The host calls `plug`.

use wbs_plugin::params::Parameter;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The VIDEO MEASURE plugin.
struct VideoMeasurePlugin;

impl Plugin for VideoMeasurePlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "vmeasure"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/vmeasure").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/vmeasure").then(|| loads_object(body).and_then(|fields| crate::post(&fields)).map(|reply| json_reply(&reply)))
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&VideoMeasurePlugin);
    wbs_plugin::params::declare(params());
}

/// Gives every control and readout of the three modules as a parameter. Why: IS-12, IS-07, the API card and LOGIC.
pub fn params() -> Vec<Parameter> {
    use crate::scopes::{LAYOUTS, MODES};
    const MODULE: &str = "vmeasure";
    const PATH: &str = "/api/vmeasure";
    let readout = |path: &str, label: &str, maximum: f64, unit: &'static str, pointer: &str| Parameter::number(MODULE, path, label, 0.0, maximum, unit, 0.1).read(PATH, pointer);
    let lamp = |name: &str, label: &str| Parameter::boolean(MODULE, format!("vmeasure/probe/{name}"), format!("X777 VIDEO SIGNAL PROBE · {label}")).read(PATH, format!("/probe/{name}/alarm"));
    let knob = |name: &str, pointer: &str, label: &str, range: (f64, f64), unit: &'static str| {
        Parameter::number(MODULE, format!("vmeasure/probe/{name}"), format!("X777 VIDEO SIGNAL PROBE · {label}"), range.0, range.1, unit, 1.0)
            .read(PATH, pointer)
            .write(PATH, format!(r#"{{"probe": {{"{name}": $v}}}}"#))
    };
    vec![
        // X777 VIDEO SIGNAL PROBE: each alarm a lamp, so a tally (IS-07)
        lamp("black", "BLACK"),
        lamp("freeze", "FREEZE"),
        lamp("loss", "LOSS"),
        readout("vmeasure/probe/alarm_count", "X777 VIDEO SIGNAL PROBE · ALARMS", 100.0, "", "/probe/alarm_count"),
        Parameter::text(MODULE, "vmeasure/probe/alarm_list", "X777 VIDEO SIGNAL PROBE · ALARM LIST").read(PATH, "/probe/alarm_list"),
        knob("black_percent", "/probe/black_percent", "BLACK LEVEL", crate::probe::BLACK_PERCENT, "%"),
        knob("black_hold_seconds", "/probe/black/hold_seconds", "BLACK HOLD", crate::probe::SECONDS, "s"),
        knob("freeze_hold_seconds", "/probe/freeze/hold_seconds", "FREEZE HOLD", crate::probe::SECONDS, "s"),
        knob("loss_hold_seconds", "/probe/loss/hold_seconds", "LOSS HOLD", crate::probe::SECONDS, "s"),
        knob("return_seconds", "/probe/return_seconds", "RETURN", crate::probe::SECONDS, "s"),
        // X775 VIDEO INPUT METER
        Parameter::text(MODULE, "vmeasure/meter/source", "X775 VIDEO INPUT METER · SOURCE").read(PATH, "/meter/source").write(PATH, r#"{"meter": {"source": $v}}"#),
        readout("vmeasure/meter/avg_luma", "X775 VIDEO INPUT METER · AVG LUMA", 110.0, "%", "/meter/avg_luma"),
        readout("vmeasure/meter/edits", "X775 VIDEO INPUT METER · EDITS", 1e9, "", "/meter/edits"),
        readout("vmeasure/meter/edit_tempo", "X775 VIDEO INPUT METER · EDIT TEMPO", 600.0, "/min", "/meter/edit_tempo"),
        readout("vmeasure/meter/below_pct", "X775 VIDEO INPUT METER · BELOW LEGAL", 100.0, "%", "/meter/below_pct"),
        readout("vmeasure/meter/above_pct", "X775 VIDEO INPUT METER · ABOVE LEGAL", 100.0, "%", "/meter/above_pct"),
        Parameter::number(MODULE, "vmeasure/meter/sens", "X775 VIDEO INPUT METER · SENS", crate::SENS.0, crate::SENS.1, "%", 1.0).read(PATH, "/meter/sens").write(PATH, r#"{"meter": {"sens": $v}}"#),
        Parameter::action(MODULE, "vmeasure/meter/reset", "X775 VIDEO INPUT METER · RESET").write(PATH, r#"{"meter": {"reset": true}}"#),
        // X776 SCOPE SETUP
        Parameter::options(MODULE, "vmeasure/scope/mode", "X776 SCOPE SETUP · MODE", MODES).read(PATH, "/scope/mode").write(PATH, r#"{"scope": {"mode": $v}}"#),
        Parameter::options(MODULE, "vmeasure/scope/layout", "X776 SCOPE SETUP · SPLIT", LAYOUTS).read(PATH, "/scope/layout").write(PATH, r#"{"scope": {"layout": $v}}"#),
        Parameter::text(MODULE, "vmeasure/scope/source", "X776 SCOPE SETUP · SOURCE").read(PATH, "/scope/source").write(PATH, r#"{"scope": {"source": $v}}"#),
    ]
}

#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    /// Checks that each parameter's read pointer finds a value in GET.
    #[test]
    fn every_parameter_reads_a_value() {
        let status = crate::status();
        for parameter in super::params() {
            if let Some((_, pointer)) = parameter.get.as_ref() {
                assert!(status.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
        }
    }

    /// Checks each write template makes a JSON (JavaScript Object Notation) body for /api/vmeasure.
    #[test]
    fn every_template_is_a_body() {
        use serde_json::json;
        for parameter in super::params().into_iter().filter(|parameter| parameter.set.is_some()) {
            let value = match &parameter.kind {
                wbs_plugin::params::Kind::Enum(o) => json!(o[0]),
                wbs_plugin::params::Kind::Number { min, .. } => json!(min),
                _ => json!(""),
            };
            let (path, body) = parameter.body(&value).unwrap_or_else(|error| panic!("{}: {error}", parameter.path));
            assert_eq!(path, "/api/vmeasure");
            assert!(body.is_object());
        }
    }

    /// Checks the route and the three devices.
    #[test]
    fn route_and_devices() {
        let plugin = super::VideoMeasurePlugin;
        assert!(matches!(plugin.get("/api/vmeasure", ""), Some(Ok(_))));
        assert!(plugin.get("/api/other", "").is_none());
        let ids: Vec<String> = plugin.devices().into_iter().map(|device| device.id).collect();
        assert_eq!(ids, ["meter", "scope", "probe"]);
    }
}
