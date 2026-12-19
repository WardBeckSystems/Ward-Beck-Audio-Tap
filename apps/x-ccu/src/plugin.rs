// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CCU's plugin for the Tap host: the route /api/ccu, the cameras as devices, and every control as a parameter.
//!
//! Why a separate file: the connection to the host is one job, apart from the CCU (lib.rs). The host calls `plug`.

use crate::model::{CAMS, CONTROLS, RCPS, SCENES, SWITCHES};
use wbs_plugin::params::Param;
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
            serde_json::from_str::<serde_json::Value>(body).map_err(|e| e.to_string()).and_then(|v| crate::post(&v)).map(|v| json_reply(&v))
        })
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&CcuPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives every control as a parameter: per camera each number and switch, AUTO WB, SCENE 1-4 STORE / RECALL; per RCP
/// its CAM. Paths `ccu/<cam>/<key>`, `ccu/rcp/<a|b>/cam`.
///
/// Why: issue #185: each control an IS-12 parameter (and so an IS-07 tally, a LOGIC block, an API card row).
pub fn params() -> Vec<Param> {
    let mut v = Vec::new();
    for n in 1..=CAMS {
        let i = n - 1;
        for c in CONTROLS {
            v.push(
                Param::number("ccu", format!("ccu/{n}/{}", c.key), format!("CCU CAM {n} · {}", c.label), c.min, c.max, c.unit, c.step)
                    .read("/api/ccu", format!("/cams/{i}/paint/{}", c.key))
                    .write("/api/ccu", format!(r#"{{"cam": {n}, "set": {{"{}": $v}}}}"#, c.key)),
            );
        }
        for (k, label) in SWITCHES {
            v.push(
                Param::boolean("ccu", format!("ccu/{n}/{k}"), format!("CCU CAM {n} · {label}"))
                    .read("/api/ccu", format!("/cams/{i}/paint/{k}"))
                    .write("/api/ccu", format!(r#"{{"cam": {n}, "set": {{"{k}": $v}}}}"#)),
            );
        }
        v.push(Param::action("ccu", format!("ccu/{n}/auto_wb"), format!("CCU CAM {n} · AUTO WB")).write("/api/ccu", format!(r#"{{"cam": {n}, "auto_wb": true}}"#)));
        for s in 1..=SCENES {
            v.push(Param::action("ccu", format!("ccu/{n}/scene/{s}/recall"), format!("CCU CAM {n} · SCENE {s}")).write("/api/ccu", format!(r#"{{"cam": {n}, "scene": {s}}}"#)));
            v.push(
                Param::action("ccu", format!("ccu/{n}/scene/{s}/store"), format!("CCU CAM {n} · SCENE {s} STORE"))
                    .write("/api/ccu", format!(r#"{{"cam": {n}, "scene": {s}, "store": true}}"#)),
            );
        }
        v.push(Param::text("ccu", format!("ccu/{n}/name"), format!("CCU CAM {n} · NAME")).read("/api/ccu", format!("/cams/{i}/name")).write("/api/ccu", format!(r#"{{"cam": {n}, "name": $v}}"#)));
    }
    for (i, r) in RCPS.iter().enumerate() {
        v.push(
            Param::number("ccu", format!("ccu/rcp/{}/cam", r.to_lowercase()), format!("CCU RCP {r} · CAM"), 1.0, CAMS as f64, "", 1.0)
                .read("/api/ccu", format!("/rcps/{i}/cam"))
                .write("/api/ccu", format!(r#"{{"rcp": "{r}", "pick": $v}}"#)),
        );
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every parameter's read pointer finds a value, and every write template makes a body that parses.
    #[test]
    fn every_parameter_reads_and_writes() {
        let st = serde_json::to_value(crate::engine::Engine::new(Default::default()).reply()).unwrap();
        for p in params() {
            if let Some((_, ptr)) = &p.get {
                assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            }
            let sample = match &p.kind {
                wbs_plugin::params::Kind::Number { min, .. } => serde_json::json!(min),
                wbs_plugin::params::Kind::Bool => serde_json::json!(true),
                wbs_plugin::params::Kind::Text => serde_json::json!("WIDE"),
                _ => serde_json::Value::Null,
            };
            let (_, body) = p.body(&sample).unwrap();
            crate::types::parse(&body).unwrap_or_else(|e| panic!("{}: {e}", p.path));
        }
        assert_eq!(params().len(), CAMS * (CONTROLS.len() + SWITCHES.len() + 2 + 2 * SCENES) + RCPS.len());
    }

    /// The plugin's GET answers /api/ccu only.
    #[test]
    fn routes() {
        assert!(CcuPlugin.get("/api/ccu", "").is_some());
        assert!(CcuPlugin.get(&format!("{}x", "/api/ccu"), "").is_none());
        assert_eq!(CcuPlugin.endpoints().iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["/api/ccu"]);
    }
}
