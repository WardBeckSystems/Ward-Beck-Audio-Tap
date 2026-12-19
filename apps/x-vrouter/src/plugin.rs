// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the VIDEO ROUTER for the Tap host: its routes, its three devices and its IS-12 parameters.
//!
//! Routes: GET/POST /api/vrouter, GET/POST /api/vrouter/fabric, and GET /api/vrouter/keys: the keys alone, for the
//! parameter registry. Why /keys: the registry reads its GET paths all the time, and a read of /api/vrouter keeps the
//! lists awake (lazy: they are read only while a face looks).
//!
//! Why a separate file: the connection to the host is one job, apart from the bucket (lib.rs). The host calls `plug`.

use serde_json::json;
use wbs_plugin::reply::loads_obj;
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
            "/api/vrouter" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            "/api/vrouter/fabric" => Some(loads_obj(body).and_then(|d| crate::fabric_post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// GET /api/vrouter/keys: FOLLOW, SCHEDULE, the presets, the agent and which salvos are stored. Never wakes the lists.
pub(crate) fn keys() -> serde_json::Value {
    let s = crate::lock();
    let stored: Vec<bool> = (0..crate::salvo::SALVOS).map(|i| s.salvos.get(i).is_some_and(Option::is_some)).collect();
    json!({ "follow": s.follow, "schedule_s": s.schedule_s, "dest": s.dest, "source": s.source, "agent": s.agent, "stored": stored })
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&VideoRouter);
    wbs_plugin::params::declare(params());
}

/// The IS-12 parameters: FOLLOW, SCHEDULE, the two presets, TAKE, and STORE / FIRE of each salvo.
///
/// Why: each control of the faces is an IS-12 parameter (issue #185); IS-07, Ember+, OSC and LOGIC reach them too.
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    const M: &str = "vrouter";
    const P: &str = "/api/vrouter";
    const K: &str = "/api/vrouter/keys";
    let mut v = vec![
        Param::boolean(M, "vrouter/follow", "X740 · FOLLOW").read(K, "/follow").write(P, r#"{"follow": $v}"#),
        Param::number(M, "vrouter/schedule_s", "X741 · SCHEDULE", 0.0, crate::SCHEDULE_MAX_S, "s", 1.0).read(K, "/schedule_s").write(P, r#"{"schedule_s": $v}"#),
        Param::text(M, "vrouter/dest", "X740 · DESTINATION").read(K, "/dest").write(P, r#"{"dest": $v}"#),
        Param::text(M, "vrouter/source", "X740 · SOURCE").read(K, "/source").write(P, r#"{"source": $v}"#),
        Param::action(M, "vrouter/take", "X740 · TAKE").write(P, r#"{"take": true}"#).on_air(),
        Param::text(M, "vrouter/fabric/agent", "X742 · AGENT").read(K, "/agent").write("/api/vrouter/fabric", r#"{"agent": $v}"#),
    ];
    for n in 1..=crate::salvo::SALVOS {
        v.push(Param::boolean(M, format!("vrouter/salvo/{n}/stored"), format!("X741 · SALVO {n} · STORED")).read(K, format!("/stored/{}", n - 1)));
        v.push(Param::action(M, format!("vrouter/salvo/{n}/store"), format!("X741 · SALVO {n} · STORE")).write(P, format!(r#"{{"store": {n}}}"#)));
        v.push(Param::action(M, format!("vrouter/salvo/{n}/fire"), format!("X741 · SALVO {n} · FIRE")).write(P, format!(r#"{{"fire": {n}}}"#)).on_air());
    }
    v
}

#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    /// Each parameter's read pointer finds a value in GET /api/vrouter/keys, and the endpoints are catalogued.
    #[test]
    fn every_parameter_reads_a_value() {
        let k = super::keys();
        for p in super::params() {
            if let Some((path, ptr)) = &p.get {
                assert_eq!(path, "/api/vrouter/keys");
                assert!(k.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            }
        }
        let e: Vec<String> = super::VideoRouter.endpoints().into_iter().map(|e| e.path).collect();
        for p in ["/api/vrouter", "/api/vrouter/fabric", "/api/vrouter/keys"] {
            assert!(e.iter().any(|x| x == p), "{p} not in {e:?}");
        }
        assert_eq!(super::VideoRouter.devices().len(), 3);
    }
}
