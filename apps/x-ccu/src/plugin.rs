// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CCU's (Camera Control Unit) plugin for the Tap host: the route /api/ccu, the cameras as devices, and every control as a parameter.
//!
//! Why a separate file: the connection to the host is one job, apart from the CCU (lib.rs). The host calls `plug`.

use crate::model::{CAMS, CONTROLS, RCPS, SCENES, SWITCHES};
use wbs_plugin::params::Parameter;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The CCU's plugin. Why: the host finds the routes, the devices and the start through the `Plugin` trait.
struct CcuPlugin;

impl Plugin for CcuPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "ccu"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/ccu").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/ccu").then(|| {
            serde_json::from_str::<serde_json::Value>(body).map_err(|error| error.to_string()).and_then(|body_value| crate::post(&body_value)).map(|body_value| json_reply(&body_value))
        })
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&CcuPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives every control as a parameter: per camera each number and switch, AUTO WB, SCENE 1-4 STORE / RECALL; per RCP (Remote Control Panel)
/// its CAM. Paths `ccu/<cam>/<key>`, `ccu/rcp/<a|b>/cam`.
///
/// Why: issue #185: each control an IS-12 parameter (and so an IS-07 tally, a LOGIC block, an API (Application Programming Interface) card row).
pub fn params() -> Vec<Parameter> {
    let mut parameters = Vec::new();
    for camera in 1..=CAMS {
        let index = camera - 1;
        for control in CONTROLS {
            parameters.push(
                Parameter::number("ccu", format!("ccu/{camera}/{}", control.key), format!("CCU CAM {camera} · {}", control.label), control.minimum, control.maximum, control.unit, control.step)
                    .read("/api/ccu", format!("/cams/{index}/paint/{}", control.key))
                    .write("/api/ccu", format!(r#"{{"cam": {camera}, "set": {{"{}": $v}}}}"#, control.key)),
            );
        }
        for (key, label) in SWITCHES {
            parameters.push(
                Parameter::boolean("ccu", format!("ccu/{camera}/{key}"), format!("CCU CAM {camera} · {label}"))
                    .read("/api/ccu", format!("/cams/{index}/paint/{key}"))
                    .write("/api/ccu", format!(r#"{{"cam": {camera}, "set": {{"{key}": $v}}}}"#)),
            );
        }
        parameters.push(Parameter::action("ccu", format!("ccu/{camera}/auto_wb"), format!("CCU CAM {camera} · AUTO WB")).write("/api/ccu", format!(r#"{{"cam": {camera}, "auto_wb": true}}"#)));
        for scene in 1..=SCENES {
            parameters.push(Parameter::action("ccu", format!("ccu/{camera}/scene/{scene}/recall"), format!("CCU CAM {camera} · SCENE {scene}")).write("/api/ccu", format!(r#"{{"cam": {camera}, "scene": {scene}}}"#)));
            parameters.push(
                Parameter::action("ccu", format!("ccu/{camera}/scene/{scene}/store"), format!("CCU CAM {camera} · SCENE {scene} STORE"))
                    .write("/api/ccu", format!(r#"{{"cam": {camera}, "scene": {scene}, "store": true}}"#)),
            );
        }
        parameters.push(Parameter::text("ccu", format!("ccu/{camera}/name"), format!("CCU CAM {camera} · NAME")).read("/api/ccu", format!("/cams/{index}/name")).write("/api/ccu", format!(r#"{{"cam": {camera}, "name": $v}}"#)));
    }
    for (index, panel) in RCPS.iter().enumerate() {
        parameters.push(
            Parameter::number("ccu", format!("ccu/rcp/{}/cam", panel.to_lowercase()), format!("CCU RCP {panel} · CAM"), 1.0, CAMS as f64, "", 1.0)
                .read("/api/ccu", format!("/rcps/{index}/cam"))
                .write("/api/ccu", format!(r#"{{"rcp": "{panel}", "pick": $v}}"#)),
        );
    }
    parameters
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every parameter's read pointer finds a value, and every write template makes a body that parses.
    #[test]
    fn every_parameter_reads_and_writes() {
        let state = serde_json::to_value(crate::engine::Engine::new(Default::default()).reply()).unwrap();
        for parameter in params() {
            if let Some((_, pointer)) = &parameter.get {
                assert!(state.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
            let sample = match &parameter.kind {
                wbs_plugin::params::Kind::Number { min, .. } => serde_json::json!(min),
                wbs_plugin::params::Kind::Bool => serde_json::json!(true),
                wbs_plugin::params::Kind::Text => serde_json::json!("WIDE"),
                _ => serde_json::Value::Null,
            };
            let (_, body) = parameter.body(&sample).unwrap();
            crate::types::parse(&body).unwrap_or_else(|error| panic!("{}: {error}", parameter.path));
        }
        assert_eq!(params().len(), CAMS * (CONTROLS.len() + SWITCHES.len() + 2 + 2 * SCENES) + RCPS.len());
    }

    /// The plugin's GET answers /api/ccu only.
    #[test]
    fn routes() {
        assert!(CcuPlugin.get("/api/ccu", "").is_some());
        assert!(CcuPlugin.get(&format!("{}x", "/api/ccu"), "").is_none());
        assert_eq!(CcuPlugin.endpoints().iter().map(|endpoint| endpoint.path.as_str()).collect::<Vec<_>>(), ["/api/ccu"]);
    }
}
