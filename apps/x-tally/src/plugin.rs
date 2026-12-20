// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of TALLY for the Tap host: /api/tally, the devices and the parameters.
//!
//! Why a separate file: the connection to the host is one job. The host calls `plug`.

use crate::{CAMERAS, DESTS, LAMPS, SOURCES};
use wbs_plugin::params::Param;
use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin. Why: the host finds the routes, the devices and the start through the trait.
struct TallyPlugin;

impl Plugin for TallyPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "xtally"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/tally").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/tally").then(|| loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v)))
    }
}

/// Registers the plugin and its parameters. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&TallyPlugin);
    wbs_plugin::params::declare(params());
}

const M: &str = "xtally";
const API: &str = "/api/tally";

/// Every control of the bucket as a parameter (IS-12, IS-07, LOGIC, the API card). Why: #185.
pub fn params() -> Vec<Param> {
    let mut v = vec![
        Param::options(M, "tally/mode", "TALLY · MODE", &["live", "reh"]).read(API, "/mode").write(API, r#"{"mode": $v}"#).on_air(),
        Param::boolean(M, "tally/test", "TALLY · TEST ALL").read(API, "/test").write(API, r#"{"test": $v}"#).on_air(),
    ];
    for l in 1..=LAMPS {
        v.push(Param::number(M, format!("tally/lamp/{l}/source"), format!("TALLY · LAMP {l} · SOURCE"), 0.0, SOURCES as f64, "", 1.0)
            .read(API, format!("/map/{}", l - 1)).write(API, format!(r#"{{"lamp": {l}, "source": $v}}"#)));
        v.push(Param::number(M, format!("tally/lamp/{l}/camera"), format!("TALLY · LAMP {l} · PTZ CAMERA"), 0.0, CAMERAS as f64, "", 1.0)
            .read(API, format!("/cams/{}", l - 1)).write(API, format!(r#"{{"lamp": {l}, "camera": $v}}"#)));
    }
    for d in 1..=DESTS {
        let i = d - 1;
        let p = |s: &str| format!("tally/tsl/{d}/{s}");
        let l = |s: &str| format!("TSL OUT {d} · {s}");
        v.push(Param::boolean(M, p("on"), l("ON")).read(API, format!("/dests/{i}/on")).write(API, format!(r#"{{"dest": {d}, "on": $v}}"#)));
        v.push(Param::options(M, p("version"), l("VERSION"), &["3.1", "5"]).read(API, format!("/dests/{i}/version")).write(API, format!(r#"{{"dest": {d}, "version": $v}}"#)));
        v.push(Param::options(M, p("proto"), l("PROTOCOL"), &["udp", "tcp"]).read(API, format!("/dests/{i}/proto")).write(API, format!(r#"{{"dest": {d}, "proto": $v}}"#)));
        v.push(Param::number(M, p("address"), l("ADDRESS"), 0.0, 65534.0, "", 1.0).read(API, format!("/dests/{i}/address")).write(API, format!(r#"{{"dest": {d}, "address": $v}}"#)));
        v.push(Param::number(M, p("port"), l("PORT"), 1.0, 65535.0, "", 1.0).read(API, format!("/dests/{i}/port")).write(API, format!(r#"{{"dest": {d}, "port": $v}}"#)));
        v.push(Param::text(M, p("host"), l("HOST")).read(API, format!("/dests/{i}/host")).write(API, format!(r#"{{"dest": {d}, "host": $v}}"#)));
        v.push(Param::boolean(M, p("ok"), l("SENDING")).read(API, format!("/dests/{i}/ok")));
    }
    v
}

#[cfg(test)]
mod tests {
    /// Every parameter reads a value in GET, every write is JSON, every path once.
    #[test]
    fn parameters_read_and_write() {
        let st = crate::status();
        let mut seen = std::collections::HashSet::new();
        for p in super::params() {
            assert!(seen.insert(p.path.clone()), "{} twice", p.path);
            if let Some((_, ptr)) = &p.get {
                assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            }
            if let Some((_, b)) = &p.set {
                assert!(serde_json::from_str::<serde_json::Value>(&b.replace("$v", "1")).is_ok(), "{}", p.path);
            }
        }
    }
}
