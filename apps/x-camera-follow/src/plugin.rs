// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Plugin for CAMERA FOLLOW: its two routes and its parameters.
//!
//! Why a separate file: the connection to the host is one job. The host calls `plug`.

use crate::director::MICROPHONES;
use crate::microphones::FADERS;
use crate::settings::{DEVICES, MIXERS, HOLD_RANGE, MINIMUM_SHOT_RANGE, MIX_EFFECTS, WIDE_EVERY_RANGE};
use wbs_plugin::params::Parameter;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

const MODULE: &str = "x-camera-follow";

struct CameraFollowPlugin;

impl Plugin for CameraFollowPlugin {
    wbs_plugin::endpoints!();
    /// The name is written out here. Why: the build step (wbs-plugin-build) reads the first text in quotes after the
    /// start of this function as the name of the plugin. With a constant here the endpoint list was filed under the
    /// next text in quotes, and the host listed no endpoints.
    fn name(&self) -> &'static str {
        "x-camera-follow"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        vec![wbs_plugin::Device {
            id: "x754".into(),
            label: "X754 CAMERA FOLLOW".into(),
            kind: "camera-director".into(),
            on: crate::status()["auto"] == true,
            endpoints: vec!["/api/camera-follow".into()],
            ..Default::default()
        }]
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/camera-follow" => Some(Ok(json_reply(&crate::status()))),
            "/api/camera-follow/log" => Some(Ok(json_reply(&crate::log_json()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/camera-follow").then(|| loads_object(body).and_then(|request| crate::post(&request)).map(|reply| json_reply(&reply)))
    }
    /// "Still there" is a report, not a change.
    fn quiet_post(&self, path: &str, body: &str) -> bool {
        path == crate::ROUTE && loads_object(body).is_ok_and(|request| request.contains_key("controller") && !request.contains_key("auto"))
    }
}

/// The parameters: of each microphone its signal connection, signal on, level and speech; then what is on air; then the
/// controls.
fn parameters() -> Vec<Parameter> {
    let read = |parameter: Parameter, pointer: String| parameter.read(crate::ROUTE, pointer);
    let mut list = Vec::new();
    for place in 0..MICROPHONES {
        let number = place + 1;
        let path = |key: &str| format!("camera-follow/microphone/{number}/{key}");
        let label = |words: &str| format!("CAMERA FOLLOW · MICROPHONE {number} · {words}");
        let pointer = |key: &str| format!("/microphones/{place}/{key}");
        list.push(read(Parameter::boolean(MODULE, path("signal_connected"), label("SIGNAL CONNECTION")), pointer("signal_connected")));
        list.push(read(Parameter::boolean(MODULE, path("signal_on"), label("SIGNAL ON")), pointer("signal_on")));
        list.push(read(Parameter::number(MODULE, path("level"), label("LEVEL"), -120.0, 0.0, "dBFS", 0.1), pointer("level_decibels")));
        list.push(read(Parameter::boolean(MODULE, path("talking"), label("TALKING")), pointer("talking")));
        list.push(read(Parameter::boolean(MODULE, path("open"), label("OPEN")), pointer("open")));
    }
    let source = |path: &str, label: &str, key: &str| read(Parameter::number(MODULE, format!("camera-follow/{path}"), format!("CAMERA FOLLOW · {label}"), 0.0, 65535.0, "", 1.0), format!("/{key}"));
    list.push(read(Parameter::boolean(MODULE, "camera-follow/connected", "CAMERA FOLLOW · SWITCHER CONNECTED"), "/connected".into()));
    list.push(source("program", "PROGRAMME", "program"));
    list.push(source("preview", "PREVIEW", "preview"));
    list.push(read(Parameter::boolean(MODULE, "camera-follow/auto", "CAMERA FOLLOW · AUTO"), "/auto".into()).write(crate::ROUTE, r#"{"auto": $v}"#).on_air());
    let control = |key: &str, words: &str, (minimum, maximum): (f64, f64), unit: &'static str, step: f64| {
        read(Parameter::number(MODULE, format!("camera-follow/{key}"), format!("CAMERA FOLLOW · {words}"), minimum, maximum, unit, step), format!("/{key}")).write(crate::ROUTE, format!(r#"{{"{key}": $v}}"#))
    };
    list.push(control("minimum_shot_seconds", "MINIMUM SHOT", MINIMUM_SHOT_RANGE, "s", 0.5));
    list.push(control("hold_seconds", "HOLD AFTER SPEECH", HOLD_RANGE, "s", 0.5));
    list.push(control("wide_every_seconds", "WIDE EVERY", WIDE_EVERY_RANGE, "s", 1.0));
    list.push(read(Parameter::boolean(MODULE, "camera-follow/two_talkers_wide", "CAMERA FOLLOW · TWO TALKERS WIDE"), "/two_talkers_wide".into()).write(crate::ROUTE, r#"{"two_talkers_wide": $v}"#));
    list.push(control("wide", "WIDE SHOT", (0.0, 65535.0), "", 1.0));
    list.push(control("slate", "SLATE", (0.0, 65535.0), "", 1.0));
    list.push(read(Parameter::options(MODULE, "camera-follow/mixer", "CAMERA FOLLOW · MIXER", &MIXERS), "/mixer".into()).write(crate::ROUTE, r#"{"mixer": $v}"#));
    list.push(control("device", "SWITCHER", (0.0, DEVICES as f64), "", 1.0));
    list.push(control("mix_effect", "MIX EFFECT", (1.0, MIX_EFFECTS as f64), "", 1.0));
    for place in 0..MICROPHONES {
        let number = place + 1;
        for (key, words, maximum) in [("input", "INPUT", 65535.0), ("fader", "FADER", FADERS as f64)] {
            list.push(read(Parameter::number(MODULE, format!("camera-follow/microphone/{number}/{key}"), format!("CAMERA FOLLOW · MICROPHONE {number} · {words}"), 0.0, maximum, "", 1.0), format!("/microphones/{place}/{key}"))
                .write(crate::ROUTE, format!(r#"{{"microphone": {number}, "{key}": $v}}"#)));
        }
    }
    list
}

/// Registers the plugin and its parameters. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&CameraFollowPlugin);
    wbs_plugin::params::declare(parameters());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host lists the endpoints of the plugin under its own name. The paths are not written out here. Why: the
    /// build step reads this file, and a path in a test would count as one that POST answers.
    #[test]
    fn the_endpoints_are_listed_under_the_name_of_the_plugin() {
        let listed: Vec<(String, bool, bool)> = CameraFollowPlugin.endpoints().into_iter().map(|endpoint| (endpoint.path, endpoint.get, endpoint.post)).collect();
        assert_eq!(listed, [(crate::ROUTE.to_string(), true, true), (format!("{}/log", crate::ROUTE), true, false)]);
        assert_eq!(CameraFollowPlugin.name(), MODULE);
    }
}
