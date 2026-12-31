// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The receiver's plugin for the Tap host: the route /api/transport-stream, its device and its parameters.
//!
//! Why a separate file: the connection to the host is one job, apart from the receiver. The host calls `plug`.

use wbs_plugin::params::Parameter;
use wbs_plugin::{json_reply, Plugin, RouteResult};

const API: &str = "/api/transport-stream";
const MODULE: &str = "transport-stream";

struct TransportStreamPlugin;

impl Plugin for TransportStreamPlugin {
    wbs_plugin::endpoints!();
    /// The name is written out here, and the path in `get` too. Why: the build step (wbs-plugin-build) reads the first
    /// text in quotes after the start of this function as the name of the plugin, and gives GET only to a path that a
    /// get function names. With a constant here the endpoint list was filed under another word, and the host listed
    /// no endpoints.
    fn name(&self) -> &'static str {
        "transport-stream"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let status = crate::status();
        let writes = status["streams"].as_array().into_iter().flatten().filter_map(|stream| stream["flow"].as_str().map(String::from)).collect();
        vec![wbs_plugin::Device {
            id: MODULE.into(),
            label: "TRANSPORT STREAM INPUT".into(),
            kind: "receiver".into(),
            on: status["settings"]["enabled"] == true,
            writes,
            endpoints: vec![API.into()],
            extra: serde_json::json!({"address": status["settings"]["address"]}),
            ..Default::default()
        }]
    }
    fn start(&self) {
        crate::worker::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/transport-stream").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == API).then(|| serde_json::from_str::<serde_json::Value>(body).map_err(|error| error.to_string()).and_then(|body| crate::post(&body)).map(|reply| json_reply(&reply)))
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&TransportStreamPlugin);
    wbs_plugin::params::declare(params());
}

/// Every setting, lamp and counter as a parameter. Why: the control protocols read them from the tree.
pub fn params() -> Vec<Parameter> {
    let setting = |key: &str| format!(r#"{{"{key}": $v}}"#);
    let mut list = vec![
        Parameter::boolean(MODULE, "transport-stream/enabled", "TRANSPORT STREAM · RECEIVE").read(API, "/settings/enabled").write(API, setting("enabled")).on_air(),
        Parameter::boolean(MODULE, "transport-stream/forward_error_correction", "TRANSPORT STREAM · FEC").read(API, "/settings/forward_error_correction").write(API, setting("forward_error_correction")),
        Parameter::text(MODULE, "transport-stream/address", "TRANSPORT STREAM · ADDRESS").read(API, "/settings/address").write(API, setting("address")),
        Parameter::text(MODULE, "transport-stream/second_address", "TRANSPORT STREAM · SECOND ADDRESS").read(API, "/settings/second_address").write(API, setting("second_address")),
        Parameter::number(MODULE, "transport-stream/program", "TRANSPORT STREAM · PROGRAMME", 0.0, 65535.0, "", 1.0).read(API, "/settings/program").write(API, setting("program")),
        Parameter::number(MODULE, "transport-stream/offset", "TRANSPORT STREAM · OFFSET", 0.0, 5000.0, "ms", 1.0).read(API, "/settings/offset_milliseconds").write(API, setting("offset_milliseconds")),
        Parameter::boolean(MODULE, "transport-stream/online", "TRANSPORT STREAM · ONLINE").read(API, "/online"),
        Parameter::boolean(MODULE, "transport-stream/locked", "TRANSPORT STREAM · LOCK").read(API, "/locked"),
        Parameter::action(MODULE, "transport-stream/reset", "TRANSPORT STREAM · RESET COUNTERS").write(API, r#"{"reset": true}"#),
    ];
    let counters = ["synchronisation_losses", "synchronisation_byte_errors", "program_association_errors", "continuity_errors", "program_map_errors", "packet_identifier_errors", "transport_errors", "checksum_errors", "clock_errors", "presentation_time_errors", "scrambled_packets"];
    let protection = ["path_one_missing", "path_two_missing", "recovered", "lost"];
    for (group, names) in [("counters", &counters[..]), ("protection", &protection[..])] {
        for name in names {
            let label = format!("TRANSPORT STREAM · {}", name.replace('_', " ").to_uppercase());
            list.push(Parameter::number(MODULE, format!("transport-stream/{group}/{name}"), label, 0.0, 1e12, "", 1.0).read(API, format!("/{group}/{name}")));
        }
    }
    for (name, words) in [("cues", "SPLICE CUES"), ("damaged", "DAMAGED SPLICE CUES"), ("heartbeats", "SPLICE HEARTBEATS")] {
        list.push(Parameter::number(MODULE, format!("transport-stream/cues/{name}"), format!("TRANSPORT STREAM · {words}"), 0.0, 1e12, "", 1.0).read(API, format!("/cues/{name}")));
    }
    list.push(Parameter::text(MODULE, "transport-stream/cues/last", "TRANSPORT STREAM · LAST SPLICE CUE").read(API, "/cues/last"));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host lists the endpoints of the plugin under its own name (WardBeckSystems/WBSps.ca-Site-building-tools#199).
    /// The paths are not written out here. Why: the build step reads this file too.
    #[test]
    fn the_endpoints_are_listed_under_the_name_of_the_plugin() {
        let listed: Vec<(String, bool, bool)> = TransportStreamPlugin.endpoints().into_iter().map(|endpoint| (endpoint.path, endpoint.get, endpoint.post)).collect();
        assert_eq!(listed, [(API.to_string(), true, true)]);
        assert_eq!(TransportStreamPlugin.name(), MODULE);
    }
}
