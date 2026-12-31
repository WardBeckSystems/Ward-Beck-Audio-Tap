// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the VIDEO ROUTER for the Tap host: its routes, its three devices and its IS-12 parameters.
//!
//! Routes: GET/POST /api/vrouter, GET/POST /api/vrouter/fabric, and GET /api/vrouter/keys: the keys alone, for the
//! parameter registry. Why /keys: the registry reads its GET paths all the time, and a read of /api/vrouter keeps the
//! lists awake (lazy: they are read only while a face looks).
//!
//! Why a separate file: the connection to the host is one job, apart from the bucket (lib.rs). The host calls `plug`.

use serde_json::json;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin. Why: the host finds the routes, the devices and the start through the `Plugin` trait.
struct VideoRouter;

impl Plugin for VideoRouter {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "vrouter"
    }
    fn start(&self) {
        crate::start();
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/vrouter" => Some(Ok(json_reply(&crate::status()))),
            "/api/vrouter/fabric" => Some(Ok(json_reply(&crate::fabric_status()))),
            "/api/vrouter/keys" => Some(Ok(json_reply(&keys()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/vrouter" => Some(loads_object(body).and_then(|fields| crate::post(&fields)).map(|reply| json_reply(&reply))),
            "/api/vrouter/fabric" => Some(loads_object(body).and_then(|fields| crate::fabric_post(&fields)).map(|reply| json_reply(&reply))),
            _ => None,
        }
    }
}

/// GET /api/vrouter/keys: FOLLOW, SCHEDULE, the presets, the agent and which salvos are stored. Never wakes the lists.
pub(crate) fn keys() -> serde_json::Value {
    let state = crate::lock();
    let stored: Vec<bool> = (0..crate::salvo::SALVOS).map(|index| state.salvos.get(index).is_some_and(Option::is_some)).collect();
    json!({ "follow": state.follow, "schedule_s": state.schedule_seconds, "dest": state.destination, "source": state.source, "agent": state.agent, "stored": stored })
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&VideoRouter);
    wbs_plugin::params::declare(params());
}

/// The IS-12 parameters: FOLLOW, SCHEDULE, the two presets, TAKE, and STORE / FIRE of each salvo.
///
/// Why: each control of the faces is an IS-12 parameter (issue #185); IS-07, Ember+, OSC (Open Sound Control) and LOGIC reach them too.
pub fn params() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    const MODULE: &str = "vrouter";
    const PATH: &str = "/api/vrouter";
    const KEYS_PATH: &str = "/api/vrouter/keys";
    let mut parameters = vec![
        Parameter::boolean(MODULE, "vrouter/follow", "X740 · FOLLOW").read(KEYS_PATH, "/follow").write(PATH, r#"{"follow": $v}"#),
        Parameter::number(MODULE, "vrouter/schedule_s", "X741 · SCHEDULE", 0.0, crate::SCHEDULE_MAXIMUM_SECONDS, "s", 1.0).read(KEYS_PATH, "/schedule_s").write(PATH, r#"{"schedule_s": $v}"#),
        Parameter::text(MODULE, "vrouter/dest", "X740 · DESTINATION").read(KEYS_PATH, "/dest").write(PATH, r#"{"dest": $v}"#),
        Parameter::text(MODULE, "vrouter/source", "X740 · SOURCE").read(KEYS_PATH, "/source").write(PATH, r#"{"source": $v}"#),
        Parameter::action(MODULE, "vrouter/take", "X740 · TAKE").write(PATH, r#"{"take": true}"#).on_air(),
        Parameter::text(MODULE, "vrouter/fabric/agent", "X742 · AGENT").read(KEYS_PATH, "/agent").write("/api/vrouter/fabric", r#"{"agent": $v}"#),
    ];
    for number in 1..=crate::salvo::SALVOS {
        parameters.push(Parameter::boolean(MODULE, format!("vrouter/salvo/{number}/stored"), format!("X741 · SALVO {number} · STORED")).read(KEYS_PATH, format!("/stored/{}", number - 1)));
        parameters.push(Parameter::action(MODULE, format!("vrouter/salvo/{number}/store"), format!("X741 · SALVO {number} · STORE")).write(PATH, format!(r#"{{"store": {number}}}"#)));
        parameters.push(Parameter::action(MODULE, format!("vrouter/salvo/{number}/fire"), format!("X741 · SALVO {number} · FIRE")).write(PATH, format!(r#"{{"fire": {number}}}"#)).on_air());
    }
    parameters
}

#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    /// Each parameter's read pointer finds a value in GET /api/vrouter/keys, and the endpoints are catalogued.
    #[test]
    fn every_parameter_reads_a_value() {
        let read_keys = super::keys();
        for parameter in super::params() {
            if let Some((path, ptr)) = &parameter.get {
                assert_eq!(path, "/api/vrouter/keys");
                assert!(read_keys.pointer(ptr).is_some(), "{} reads nothing at {ptr}", parameter.path);
            }
        }
        let catalogued: Vec<String> = super::VideoRouter.endpoints().into_iter().map(|catalogued| catalogued.path).collect();
        for wanted in ["/api/vrouter", "/api/vrouter/fabric", "/api/vrouter/keys"] {
            assert!(catalogued.iter().any(|found| found == wanted), "{wanted} not in {catalogued:?}");
        }
        assert_eq!(super::VideoRouter.devices().len(), 3);
    }
}
