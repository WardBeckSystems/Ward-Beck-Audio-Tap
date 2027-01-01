// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of TALLY for the Tap host: /api/tally, the devices and the parameters.
//!
//! Why a separate file: the connection to the host is one job. The host calls `plug`.

use crate::{CAMERAS, DESTINATIONS, LAMPS, SOURCES};
use wbs_plugin::params::Parameter;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin. Why: the host finds the routes, the devices and the start through the trait.
struct TallyPlugin;

impl Plugin for TallyPlugin {
    wbs_plugin::endpoints!();
    fn quiet_post(&self, path: &str, body: &str) -> bool {
        // a held TEST is repeated each second by the page: the repeats stay out of the log (XTM (Ward-Beck XTM console) #449)
        (path == "/api/tally/lamps" && crate::lamps::quiet(body)) || (path.starts_with("/api/tally") && body.contains("\"holder\""))
    }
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
        match path {
            "/api/tally" => Some(Ok(json_reply(&crate::status()))),
            "/api/tally/tsl" => Some(Ok(json_reply(&crate::control::status()))),
            "/api/tally/lamps" => Some(Ok(json_reply(&crate::lamps::status()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/tally" => Some(loads_object(body).and_then(|request| crate::post(&request)).map(|reply| json_reply(&reply))),
            "/api/tally/tsl" => Some(loads_object(body).and_then(|request| crate::control::post(&request)).map(|reply| json_reply(&reply))),
            "/api/tally/lamps" => Some(loads_object(body).and_then(|request| crate::lamps::post(&request)).map(|reply| json_reply(&reply))),
            _ => None,
        }
    }
}

/// Registers the plugin and its parameters. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&TallyPlugin);
    wbs_plugin::params::declare(params());
}

const MODULE: &str = "xtally";
const API: &str = "/api/tally";

/// Every control of the bucket as a parameter (IS-12, IS-07, LOGIC, the API (Application Programming Interface) card). Why: #185.
pub fn params() -> Vec<Parameter> {
    let mut parameters = vec![
        Parameter::options(MODULE, "tally/mode", "TALLY · MODE", &["live", "reh"]).read(API, "/mode").write(API, r#"{"mode": $v}"#).on_air(),
        Parameter::boolean(MODULE, "tally/test", "TALLY · TEST ALL").read(API, "/test").write(API, r#"{"test": $v}"#).on_air(),
    ];
    for lamp in 1..=LAMPS {
        // a held TEST of one lamp: a momentary key, so Ember+ releases it when its connection closes (XTM #449)
        parameters.push(Parameter::boolean(MODULE, format!("tally/lamp/{lamp}/test"), format!("TALLY · LAMP {lamp} · TEST"))
            .read(API, format!("/lamps/{}/test", lamp - 1)).write(API, format!(r#"{{"test_lamp": {lamp}, "on": $v}}"#)).on_air().momentary().without_undo());
        parameters.push(Parameter::number(MODULE, format!("tally/lamp/{lamp}/source"), format!("TALLY · LAMP {lamp} · SOURCE"), 0.0, SOURCES as f64, "", 1.0)
            .read(API, format!("/map/{}", lamp - 1)).write(API, format!(r#"{{"lamp": {lamp}, "source": $v}}"#)));
        parameters.push(Parameter::number(MODULE, format!("tally/lamp/{lamp}/camera"), format!("TALLY · LAMP {lamp} · PTZ CAMERA"), 0.0, CAMERAS as f64, "", 1.0)
            .read(API, format!("/cams/{}", lamp - 1)).write(API, format!(r#"{{"lamp": {lamp}, "camera": $v}}"#)));
        parameters.push(Parameter::number(MODULE, format!("tally/lamp/{lamp}/show"), format!("TALLY · LAMP {lamp} · SHOW"), 0.0, crate::SHOW_SLOTS as f64, "", 1.0)
            .read(API, format!("/shows/{}", lamp - 1)).write(API, format!(r#"{{"lamp": {lamp}, "show": $v}}"#)));
    }
    for destination in 1..=DESTINATIONS {
        let index = destination - 1;
        let parameter_path = |suffix: &str| format!("tally/tsl/{destination}/{suffix}");
        let label = |suffix: &str| format!("TSL OUT {destination} · {suffix}");
        parameters.push(Parameter::boolean(MODULE, parameter_path("on"), label("ON")).read(API, format!("/dests/{index}/on")).write(API, format!(r#"{{"dest": {destination}, "on": $v}}"#)));
        parameters.push(Parameter::options(MODULE, parameter_path("version"), label("VERSION"), &["3.1", "5"]).read(API, format!("/dests/{index}/version")).write(API, format!(r#"{{"dest": {destination}, "version": $v}}"#)));
        parameters.push(Parameter::options(MODULE, parameter_path("proto"), label("PROTOCOL"), &["udp", "tcp"]).read(API, format!("/dests/{index}/proto")).write(API, format!(r#"{{"dest": {destination}, "proto": $v}}"#)));
        parameters.push(Parameter::number(MODULE, parameter_path("address"), label("ADDRESS"), 0.0, 65534.0, "", 1.0).read(API, format!("/dests/{index}/address")).write(API, format!(r#"{{"dest": {destination}, "address": $v}}"#)));
        parameters.push(Parameter::number(MODULE, parameter_path("port"), label("PORT"), 1.0, 65535.0, "", 1.0).read(API, format!("/dests/{index}/port")).write(API, format!(r#"{{"dest": {destination}, "port": $v}}"#)));
        parameters.push(Parameter::text(MODULE, parameter_path("host"), label("HOST")).read(API, format!("/dests/{index}/host")).write(API, format!(r#"{{"dest": {destination}, "host": $v}}"#)));
        parameters.push(Parameter::text(MODULE, parameter_path("name"), label("NAME")).read(API, format!("/dests/{index}/name")).write(API, format!(r#"{{"dest": {destination}, "name": $v}}"#)));
        parameters.push(Parameter::boolean(MODULE, parameter_path("ok"), label("SENDING")).read(API, format!("/dests/{index}/ok")));
    }
    // the held TEST of each lamp device (X749)
    for device in 1..=crate::lamps::DEVICES {
        parameters.push(Parameter::boolean(MODULE, format!("tally/device/{device}/test"), format!("TALLY LAMP {device} · TEST"))
            .read("/api/tally/lamps", format!("/tested/{}", device - 1)).write("/api/tally/lamps", format!(r#"{{"test": {device}, "on": $v}}"#)).on_air().momentary().without_undo());
    }
    parameters
}

#[cfg(test)]
mod tests {
    /// Every parameter reads a value in GET, every write is JSON (JavaScript Object Notation), every path once.
    #[test]
    fn parameters_read_and_write() {
        let (master, lamp_devices) = (crate::status(), crate::lamps::status());
        let mut seen = std::collections::HashSet::new();
        for parameter in super::params() {
            assert!(seen.insert(parameter.path.clone()), "{} twice", parameter.path);
            if let Some((route, pointer)) = &parameter.get {
                let status = if route == "/api/tally/lamps" { &lamp_devices } else { &master };
                assert!(status.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
            if let Some((_, body)) = &parameter.set {
                assert!(serde_json::from_str::<serde_json::Value>(&body.replace("$v", "1")).is_ok(), "{}", parameter.path);
            }
        }
    }
}
