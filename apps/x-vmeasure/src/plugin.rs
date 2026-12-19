// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the VIDEO MEASURE bucket for the Tap host: the route, the two devices and the parameters (each
//! control and each readout of the X775 and X776 one IS-12 property, IS-07 tally, LOGIC block and API card line).
//!
//! Why a separate file: the connection to the host is one job, apart from the bucket (lib.rs). The host calls `plug`.

use wbs_plugin::params::Param;
use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The VIDEO MEASURE plugin.
struct VmPlugin;

impl Plugin for VmPlugin {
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
        (path == "/api/vmeasure").then(|| loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v)))
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&VmPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives every control and readout of the two modules as a parameter. Why: IS-12, IS-07, the API card and LOGIC.
pub fn params() -> Vec<Param> {
    use crate::scopes::{LAYOUTS, MODES};
    const M: &str = "vmeasure";
    const P: &str = "/api/vmeasure";
    let ro = |path: &str, label: &str, max: f64, unit: &'static str, ptr: &str| Param::number(M, path, label, 0.0, max, unit, 0.1).read(P, ptr);
    vec![
        // X775 VIDEO INPUT METER
        Param::text(M, "vmeasure/meter/source", "X775 VIDEO INPUT METER · SOURCE").read(P, "/meter/source").write(P, r#"{"meter": {"source": $v}}"#),
        ro("vmeasure/meter/avg_luma", "X775 VIDEO INPUT METER · AVG LUMA", 110.0, "%", "/meter/avg_luma"),
        ro("vmeasure/meter/edits", "X775 VIDEO INPUT METER · EDITS", 1e9, "", "/meter/edits"),
        ro("vmeasure/meter/edit_tempo", "X775 VIDEO INPUT METER · EDIT TEMPO", 600.0, "/min", "/meter/edit_tempo"),
        ro("vmeasure/meter/below_pct", "X775 VIDEO INPUT METER · BELOW LEGAL", 100.0, "%", "/meter/below_pct"),
        ro("vmeasure/meter/above_pct", "X775 VIDEO INPUT METER · ABOVE LEGAL", 100.0, "%", "/meter/above_pct"),
        Param::number(M, "vmeasure/meter/sens", "X775 VIDEO INPUT METER · SENS", crate::SENS.0, crate::SENS.1, "%", 1.0).read(P, "/meter/sens").write(P, r#"{"meter": {"sens": $v}}"#),
        Param::action(M, "vmeasure/meter/reset", "X775 VIDEO INPUT METER · RESET").write(P, r#"{"meter": {"reset": true}}"#),
        // X776 SCOPE SETUP
        Param::options(M, "vmeasure/scope/mode", "X776 SCOPE SETUP · MODE", MODES).read(P, "/scope/mode").write(P, r#"{"scope": {"mode": $v}}"#),
        Param::options(M, "vmeasure/scope/layout", "X776 SCOPE SETUP · SPLIT", LAYOUTS).read(P, "/scope/layout").write(P, r#"{"scope": {"layout": $v}}"#),
        Param::text(M, "vmeasure/scope/source", "X776 SCOPE SETUP · SOURCE").read(P, "/scope/source").write(P, r#"{"scope": {"source": $v}}"#),
    ]
}

#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    /// Checks that each parameter's read pointer finds a value in GET.
    #[test]
    fn every_parameter_reads_a_value() {
        let st = crate::status();
        for p in super::params() {
            if let Some((_, ptr)) = p.get.as_ref() {
                assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            }
        }
    }

    /// Checks each write template makes a JSON body for /api/vmeasure.
    #[test]
    fn every_template_is_a_body() {
        use serde_json::json;
        for p in super::params().into_iter().filter(|p| p.set.is_some()) {
            let v = match &p.kind {
                wbs_plugin::params::Kind::Enum(o) => json!(o[0]),
                wbs_plugin::params::Kind::Number { min, .. } => json!(min),
                _ => json!(""),
            };
            let (path, body) = p.body(&v).unwrap_or_else(|e| panic!("{}: {e}", p.path));
            assert_eq!(path, "/api/vmeasure");
            assert!(body.is_object());
        }
    }

    /// Checks the route and the two devices.
    #[test]
    fn route_and_devices() {
        let pl = super::VmPlugin;
        assert!(matches!(pl.get("/api/vmeasure", ""), Some(Ok(_))));
        assert!(pl.get("/api/other", "").is_none());
        let ids: Vec<String> = pl.devices().into_iter().map(|d| d.id).collect();
        assert_eq!(ids, ["meter", "scope"]);
    }
}
