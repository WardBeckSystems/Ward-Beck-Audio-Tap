// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the MULTIVIEWER for the Tap host: GET/POST /api/mv, GET /api/mv/keys (for the parameter registry:
//! it never wakes the reader), its three devices and its IS-12 parameters.
//!
//! Why a separate file: the connection to the host is one job, apart from the bucket (lib.rs). The host calls `plug`.

use wbs_plugin::reply::loads_obj;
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
        (path == "/api/mv").then(|| loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v)))
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&Multiviewer);
    wbs_plugin::params::declare(params());
}

/// The IS-12 parameters: HEAD, TILE, LAYOUT, STORE / RECALL 1-8 (and which are stored), TSL ON, TSL PORT, the address.
///
/// Why: each control of the faces is an IS-12 parameter (issue #185); IS-07, Ember+, OSC and LOGIC reach them too.
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    const M: &str = "mv";
    const P: &str = "/api/mv";
    const K: &str = "/api/mv/keys";
    let mut v = vec![
        Param::number(M, "mv/head", "X745 · HEAD", 1.0, 4.0, "", 1.0).read(K, "/head").write(P, r#"{"head": $v}"#),
        Param::text(M, "mv/layout", "X745 · LAYOUT").read(K, "/layout").write(P, r#"{"layout": $v}"#),
        Param::number(M, "mv/tile", "X746 · TILE", 1.0, crate::mv::MAX_INPUTS as f64, "", 1.0).read(K, "/tile").write(P, r#"{"tile": $v}"#),
        Param::boolean(M, "mv/tsl", "X747 · TSL ON").read(K, "/tsl").write(P, r#"{"tsl": $v}"#),
        Param::number(M, "mv/tsl_port", "X747 · TSL PORT", 1024.0, 65534.0, "", 1.0).read(K, "/tsl_port").write(P, r#"{"tsl_port": $v}"#),
        Param::text(M, "mv/url", "X745 · MULTIVIEWER").read(K, "/url").write(P, r#"{"url": $v}"#),
    ];
    for n in 1..=crate::MEMORIES {
        v.push(Param::boolean(M, format!("mv/memory/{n}/stored"), format!("X745 · MEMORY {n} · STORED")).read(K, format!("/memories/{}", n - 1)));
        v.push(Param::action(M, format!("mv/memory/{n}/store"), format!("X745 · MEMORY {n} · STORE")).write(P, format!(r#"{{"store": {n}}}"#)));
        v.push(Param::action(M, format!("mv/memory/{n}/recall"), format!("X745 · MEMORY {n} · RECALL")).write(P, format!(r#"{{"recall": {n}}}"#)));
    }
    v
}

#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    /// Each parameter's read pointer finds a key in GET /api/mv/keys, and the endpoints are catalogued.
    #[test]
    fn every_parameter_reads_a_key() {
        let k = crate::keys();
        for p in super::params() {
            if let Some((path, ptr)) = &p.get {
                assert_eq!(path, "/api/mv/keys");
                assert!(k.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            }
        }
        let e: Vec<String> = super::Multiviewer.endpoints().into_iter().map(|e| e.path).collect();
        assert!(e.iter().any(|x| x == "/api/mv") && e.iter().any(|x| x == "/api/mv/keys"), "{e:?}");
        assert_eq!(super::Multiviewer.devices().len(), 3);
    }
}
