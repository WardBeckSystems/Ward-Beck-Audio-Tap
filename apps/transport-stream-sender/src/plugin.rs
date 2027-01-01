// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The output's plugin for the Tap host: the route /api/transport-stream-output, its device and its parameters.

use wbs_plugin::params::Parameter;
use wbs_plugin::{json_reply, Plugin, RouteResult};

const API: &str = "/api/transport-stream-output";
const CUE_API: &str = "/api/transport-stream-output/cue";
const MODULE: &str = "transport-stream-output";

struct TransportStreamOutputPlugin;

impl Plugin for TransportStreamOutputPlugin {
    wbs_plugin::endpoints!();
    /// The name is written out here, and the path in `get` too. Why: the build step (wbs-plugin-build) reads the first
    /// text in quotes after the start of this function as the name of the plugin, and gives GET only to a path that a
    /// get function names. With a constant here the endpoint list was filed under another word, and the host listed
    /// no endpoints.
    fn name(&self) -> &'static str {
        "transport-stream-output"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let status = crate::status();
        let reads = status["settings"]["streams"].as_array().into_iter().flatten().filter_map(|stream| stream["flow"].as_str().map(String::from)).collect();
        vec![wbs_plugin::Device {
            id: MODULE.into(),
            label: "TRANSPORT STREAM OUTPUT".into(),
            kind: "transmitter".into(),
            on: status["settings"]["enabled"] == true,
            reads,
            endpoints: vec![API.into(), CUE_API.into()],
            extra: serde_json::json!({"address": status["settings"]["address"]}),
            ..Default::default()
        }]
    }
    fn start(&self) {
        crate::worker::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/transport-stream-output").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        let work = match path {
            API => crate::post,
            CUE_API => crate::insert_cue,
            _ => return None,
        };
        Some(serde_json::from_str::<serde_json::Value>(body).map_err(|error| error.to_string()).and_then(|body| work(&body)).map(|reply| json_reply(&reply)))
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&TransportStreamOutputPlugin);
    wbs_plugin::params::declare(params());
}

/// Every switch, address and counter as a parameter. Why: the control protocols read them from the tree.
pub fn params() -> Vec<Parameter> {
    let setting = |key: &str| format!(r#"{{"{key}": $v}}"#);
    let mut list = vec![
        Parameter::boolean(MODULE, "transport-stream-output/enabled", "TRANSPORT STREAM OUT · SEND").read(API, "/settings/enabled").write(API, setting("enabled")).on_air(),
        Parameter::boolean(MODULE, "transport-stream-output/forward_error_correction", "TRANSPORT STREAM OUT · FEC").read(API, "/settings/forward_error_correction").write(API, setting("forward_error_correction")),
        Parameter::text(MODULE, "transport-stream-output/address", "TRANSPORT STREAM OUT · ADDRESS").read(API, "/settings/address").write(API, setting("address")),
        Parameter::number(MODULE, "transport-stream-output/program_number", "TRANSPORT STREAM OUT · PROGRAMME", 1.0, 65535.0, "", 1.0).read(API, "/settings/program_number").write(API, setting("program_number")),
        Parameter::boolean(MODULE, "transport-stream-output/on_air", "TRANSPORT STREAM OUT · ON AIR").read(API, "/on_air"),
    ];
    for name in ["late_units", "dropped_units", "refused_units", "send_errors"] {
        let label = format!("TRANSPORT STREAM OUT · {}", name.replace('_', " ").to_uppercase());
        list.push(Parameter::number(MODULE, format!("transport-stream-output/counters/{name}"), label, 0.0, 1e12, "", 1.0).read(API, format!("/counters/{name}")));
    }
    for (name, words) in [("passed", "SPLICE CUES PASSED"), ("inserted", "SPLICE CUES INSERTED"), ("dropped", "SPLICE CUES DROPPED")] {
        list.push(Parameter::number(MODULE, format!("transport-stream-output/cues/{name}"), format!("TRANSPORT STREAM OUT · {words}"), 0.0, 1e12, "", 1.0).read(API, format!("/cues/{name}")));
    }
    list.push(Parameter::text(MODULE, "transport-stream-output/cues/last", "TRANSPORT STREAM OUT · LAST SPLICE CUE").read(API, "/cues/last"));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host lists the endpoints of the plugin under its own name (WardBeckSystems/WBSps.ca-Site-building-tools#199).
    /// The paths are not written out here. Why: the build step reads this file too.
    #[test]
    fn the_endpoints_are_listed_under_the_name_of_the_plugin() {
        let listed: Vec<(String, bool, bool)> = TransportStreamOutputPlugin.endpoints().into_iter().map(|endpoint| (endpoint.path, endpoint.get, endpoint.post)).collect();
        assert_eq!(listed, [(API.to_string(), true, true), (CUE_API.to_string(), false, true)]);
        assert_eq!(TransportStreamOutputPlugin.name(), MODULE);
    }
}
