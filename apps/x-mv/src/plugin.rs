// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the MULTIVIEWER for the Tap host: GET/POST /api/mv, GET /api/mv/keys (for the parameter registry:
//! it never wakes the reader), its three devices and its IS-12 parameters.
//!
//! Why a separate file: the connection to the host is one job, apart from the bucket (lib.rs). The host calls `plug`.

use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin. Why: the host finds the routes, the devices and the start through the `Plugin` trait.
struct Multiviewer;

impl Plugin for Multiviewer {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "mv"
    }
    fn start(&self) {
        crate::start();
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/mv" => Some(Ok(json_reply(&crate::status()))),
            "/api/mv/keys" => Some(Ok(json_reply(&crate::keys()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/mv").then(|| loads_object(body).and_then(|fields| crate::post(&fields)).map(|answer| json_reply(&answer)))
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&Multiviewer);
    wbs_plugin::params::declare(params());
}

/// The IS-12 parameters: HEAD, TILE, LAYOUT, STORE / RECALL 1-8 (and which are stored), TSL (Television Systems Limited tally protocol) ON, TSL PORT, the address.
///
/// Why: each control of the faces is an IS-12 parameter (issue #185); IS-07, Ember+, OSC (Open Sound Control) and LOGIC reach them too.
pub fn params() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    const MODULE: &str = "mv";
    const POST_PATH: &str = "/api/mv";
    const KEYS_PATH: &str = "/api/mv/keys";
    let mut parameters = vec![
        Parameter::number(MODULE, "mv/head", "X745 · HEAD", 1.0, 4.0, "", 1.0).read(KEYS_PATH, "/head").write(POST_PATH, r#"{"head": $v}"#),
        Parameter::text(MODULE, "mv/layout", "X745 · LAYOUT").read(KEYS_PATH, "/layout").write(POST_PATH, r#"{"layout": $v}"#),
        Parameter::number(MODULE, "mv/tile", "X746 · TILE", 1.0, crate::multiviewer::MAXIMUM_INPUTS as f64, "", 1.0).read(KEYS_PATH, "/tile").write(POST_PATH, r#"{"tile": $v}"#),
        Parameter::boolean(MODULE, "mv/tsl", "X747 · TSL ON").read(KEYS_PATH, "/tsl").write(POST_PATH, r#"{"tsl": $v}"#),
        Parameter::number(MODULE, "mv/tsl_port", "X747 · TSL PORT", 1024.0, 65534.0, "", 1.0).read(KEYS_PATH, "/tsl_port").write(POST_PATH, r#"{"tsl_port": $v}"#),
        Parameter::text(MODULE, "mv/url", "X745 · MULTIVIEWER").read(KEYS_PATH, "/url").write(POST_PATH, r#"{"url": $v}"#),
    ];
    for memory in 1..=crate::MEMORIES {
        parameters.push(Parameter::boolean(MODULE, format!("mv/memory/{memory}/stored"), format!("X745 · MEMORY {memory} · STORED")).read(KEYS_PATH, format!("/memories/{}", memory - 1)));
        parameters.push(Parameter::action(MODULE, format!("mv/memory/{memory}/store"), format!("X745 · MEMORY {memory} · STORE")).write(POST_PATH, format!(r#"{{"store": {memory}}}"#)));
        parameters.push(Parameter::action(MODULE, format!("mv/memory/{memory}/recall"), format!("X745 · MEMORY {memory} · RECALL")).write(POST_PATH, format!(r#"{{"recall": {memory}}}"#)));
    }
    parameters
}

#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    /// Each parameter's read pointer finds a key in GET /api/mv/keys, and the endpoints are catalogued.
    #[test]
    fn every_parameter_reads_a_key() {
        let keys = crate::keys();
        for parameter in super::params() {
            if let Some((path, pointer)) = &parameter.get {
                assert_eq!(path, "/api/mv/keys");
                assert!(keys.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
        }
        let endpoint_paths: Vec<String> = super::Multiviewer.endpoints().into_iter().map(|endpoint| endpoint.path).collect();
        assert!(endpoint_paths.iter().any(|endpoint_path| endpoint_path == "/api/mv") && endpoint_paths.iter().any(|endpoint_path| endpoint_path == "/api/mv/keys"), "{endpoint_paths:?}");
        assert_eq!(super::Multiviewer.devices().len(), 3);
    }
}
