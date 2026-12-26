// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of LIGHTING for the Tap host: the route /api/lighting, the device and the parameters (each control of
//! X780 / X781 / X782 is a parameter: IS-12, IS-07, LOGIC and the API (Application Programming Interface) card read them from the registry).

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin.
struct LightingPlugin;

impl Plugin for LightingPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "lighting"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
    }
    fn check(&self) -> Result<String, String> {
        Ok(crate::check_line())
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/lighting").then(|| Ok(json_reply(&crate::get())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/lighting").then(|| loads_obj(body).and_then(|fields| crate::post(&fields)).map(|answer| json_reply(&answer)))
    }
}

/// Registers the plugin and its parameters. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&LightingPlugin);
    wbs_plugin::params::declare(params());
}

/// The parameters: SACN (Streaming Architecture for Control Networks) on, protocol, universe, priority, destination, network interface; the armed scene, GO, BACK, fade, master; and the four
/// faders of each floor (the floors of the saved desk at the start).
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    const MODULE: &str = "lighting";
    const API: &str = "/api/lighting";
    let write_body = |key: &str| format!(r#"{{"{key}": $v}}"#);
    let st = crate::get();
    let scenes: Vec<String> = st["scenes"].as_array().into_iter().flatten().filter_map(|scene| scene["name"].as_str().map(String::from)).collect();
    let scene_references: Vec<&str> = scenes.iter().map(|name| name.as_str()).collect();
    let protocols: Vec<&str> = crate::PROTOCOLS.to_vec();
    let mut parameters = vec![
        Param::boolean(MODULE, "lighting/enabled", "LIGHTING SACN · ON").read(API, "/enabled").write(API, write_body("enabled")),
        Param::number(MODULE, "lighting/universe", "LIGHTING SACN · UNIVERSE", 1.0, wbs_sacn::UNIVERSE_MAXIMUM as f64, "", 1.0).read(API, "/universe").write(API, write_body("universe")),
        Param::number(MODULE, "lighting/priority", "LIGHTING SACN · PRIORITY", 0.0, wbs_sacn::PRIORITY_MAXIMUM as f64, "", 1.0).read(API, "/priority").write(API, write_body("priority")),
        Param::text(MODULE, "lighting/dest", "LIGHTING SACN · DESTINATION").read(API, "/dest").write(API, write_body("dest")),
        Param::options(MODULE, "lighting/armed", "LIGHT SCENES · SCENE", &scene_references).read(API, "/armed_name").write(API, write_body("armed")),
        Param::action(MODULE, "lighting/go", "LIGHT SCENES · CUE GO").write(API, r#"{"go": true}"#),
        Param::action(MODULE, "lighting/back", "LIGHT SCENES · CUE BACK").write(API, r#"{"back": true}"#),
        Param::number(MODULE, "lighting/fade", "LIGHT SCENES · FADE", 0.0, 60.0, "s", 0.1).read(API, "/fade_s").write(API, write_body("fade_s")),
        Param::number(MODULE, "lighting/master", "LIGHT SCENES · MASTER", 0.0, 1.0, "", 0.001).read(API, "/master").write(API, write_body("master")),
    ];
    for (floor_index, floor) in st["floors"].as_array().into_iter().flatten().enumerate() {
        let name = floor["name"].as_str().unwrap_or("FLOOR");
        for (index, channel) in crate::CHANNELS.iter().enumerate() {
            parameters.push(
                Param::number(MODULE, format!("lighting/floor/{}/{}", floor_index + 1, channel.to_lowercase()), format!("LIGHT CHANNELS · {name} · {channel}"), 0.0, 1.0, "", 0.001)
                    .read(API, format!("/floors/{floor_index}/channels/{index}/level"))
                    .write(API, format!(r#"{{"floor": {floor_index}, "ch": {index}, "level": $v}}"#)),
            );
        }
    }
    // after the floors, so that the object ids of the parameters before it stay as they were
    parameters.push(Param::options(MODULE, "lighting/protocol", "sACN OUT · PROTOCOL", &protocols).read(API, "/protocol").write(API, write_body("protocol")));
    parameters.push(Param::text(MODULE, "lighting/interface", "LIGHTING SACN · INTERFACE").read(API, "/interface").write(API, write_body("interface")));
    parameters
}

#[cfg(test)]
mod tests {
    /// Each parameter with a read finds a value; every write is JSON (JavaScript Object Notation) once $v is filled; 11 + 2 floors × 4 faders.
    #[test]
    fn every_parameter_reads_and_writes() {
        let st = crate::get();
        let parameters = super::params();
        assert_eq!(parameters.len(), 11 + 8);
        for parameter in parameters {
            if let Some((_, ptr)) = parameter.get.as_ref() {
                assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", parameter.path);
            }
            let (_, body) = parameter.set.as_ref().unwrap();
            assert!(serde_json::from_str::<serde_json::Value>(&body.replace("$v", "1")).is_ok(), "{}", parameter.path);
        }
    }
}
