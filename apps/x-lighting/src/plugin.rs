// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of LIGHTING for the Tap host: the route /api/lighting, the device and the parameters (each control of
//! X780 / X781 / X782 is a parameter: IS-12, IS-07, LOGIC and the API card read them from the registry).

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
        (path == "/api/lighting").then(|| loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v)))
    }
}

/// Registers the plugin and its parameters. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&LightingPlugin);
    wbs_plugin::params::declare(params());
}

/// The parameters: SACN on, universe, priority, destination; the armed scene, GO, BACK, fade, master; and the four
/// faders of each floor (the floors of the saved desk at the start).
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    const M: &str = "lighting";
    const P: &str = "/api/lighting";
    let w = |k: &str| format!(r#"{{"{k}": $v}}"#);
    let st = crate::get();
    let scenes: Vec<String> = st["scenes"].as_array().into_iter().flatten().filter_map(|s| s["name"].as_str().map(String::from)).collect();
    let scene_refs: Vec<&str> = scenes.iter().map(|s| s.as_str()).collect();
    let mut v = vec![
        Param::boolean(M, "lighting/enabled", "LIGHTING SACN · ON").read(P, "/enabled").write(P, w("enabled")),
        Param::number(M, "lighting/universe", "LIGHTING SACN · UNIVERSE", 1.0, wbs_sacn::UNIVERSE_MAXIMUM as f64, "", 1.0).read(P, "/universe").write(P, w("universe")),
        Param::number(M, "lighting/priority", "LIGHTING SACN · PRIORITY", 0.0, wbs_sacn::PRIORITY_MAXIMUM as f64, "", 1.0).read(P, "/priority").write(P, w("priority")),
        Param::text(M, "lighting/dest", "LIGHTING SACN · DESTINATION").read(P, "/dest").write(P, w("dest")),
        Param::options(M, "lighting/armed", "LIGHT SCENES · SCENE", &scene_refs).read(P, "/armed_name").write(P, w("armed")),
        Param::action(M, "lighting/go", "LIGHT SCENES · CUE GO").write(P, r#"{"go": true}"#),
        Param::action(M, "lighting/back", "LIGHT SCENES · CUE BACK").write(P, r#"{"back": true}"#),
        Param::number(M, "lighting/fade", "LIGHT SCENES · FADE", 0.0, 60.0, "s", 0.1).read(P, "/fade_s").write(P, w("fade_s")),
        Param::number(M, "lighting/master", "LIGHT SCENES · MASTER", 0.0, 1.0, "", 0.001).read(P, "/master").write(P, w("master")),
    ];
    for (f, fl) in st["floors"].as_array().into_iter().flatten().enumerate() {
        let name = fl["name"].as_str().unwrap_or("FLOOR");
        for (k, c) in crate::CHANNELS.iter().enumerate() {
            v.push(
                Param::number(M, format!("lighting/floor/{}/{}", f + 1, c.to_lowercase()), format!("LIGHT CHANNELS · {name} · {c}"), 0.0, 1.0, "", 0.001)
                    .read(P, format!("/floors/{f}/channels/{k}/level"))
                    .write(P, format!(r#"{{"floor": {f}, "ch": {k}, "level": $v}}"#)),
            );
        }
    }
    v
}

#[cfg(test)]
mod tests {
    /// Each parameter with a read finds a value; every write is JSON once $v is filled; 9 + 2 floors × 4 faders.
    #[test]
    fn every_parameter_reads_and_writes() {
        let st = crate::get();
        let ps = super::params();
        assert_eq!(ps.len(), 9 + 8);
        for p in ps {
            if let Some((_, ptr)) = p.get.as_ref() {
                assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            }
            let (_, body) = p.set.as_ref().unwrap();
            assert!(serde_json::from_str::<serde_json::Value>(&body.replace("$v", "1")).is_ok(), "{}", p.path);
        }
    }
}
