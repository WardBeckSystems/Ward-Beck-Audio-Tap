// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of METERS AS sACN for the Tap host: the route /api/meter-sacn, the device, and the parameters (IS-07,
//! IS-12, LOGIC and the API card read them from the registry).

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin.
struct MeterSacnPlugin;

impl Plugin for MeterSacnPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "meter-sacn"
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
        match path {
            "/api/meter-sacn" => Some(Ok(json_reply(&crate::get()))),
            "/api/meter-sacn/flows" => Some(Ok(json_reply(&crate::flows()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/meter-sacn").then(|| loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v)))
    }
}

/// Registers the plugin and its parameters. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&MeterSacnPlugin);
    wbs_plugin::params::declare(params());
}

/// The parameters: enable, start universe, start address, fixture mode, unlit level, priority, destination, and the
/// scale, law, colours and level of the lamps.
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    const M: &str = "meter-sacn";
    const P: &str = "/api/meter-sacn";
    let w = |k: &str| format!(r#"{{"{k}": $v}}"#);
    vec![
        Param::boolean(M, "meter-sacn/enabled", "METERS SACN · ON").read(P, "/enabled").write(P, w("enabled")),
        Param::number(M, "meter-sacn/universe", "METERS SACN · UNIVERSE", 1.0, wbs_sacn::UNIVERSE_MAXIMUM as f64, "", 1.0).read(P, "/universe").write(P, w("universe")),
        Param::number(M, "meter-sacn/address", "METERS SACN · ADDRESS", 1.0, 512.0, "", 1.0).read(P, "/address").write(P, w("address")),
        Param::options(M, "meter-sacn/mode", "METERS SACN · FIXTURE", &crate::Mode::NAMES).read(P, "/mode").write(P, w("mode")),
        Param::number(M, "meter-sacn/unlit", "METERS SACN · UNLIT", 0.0, 100.0, "%", 1.0).read(P, "/unlit").write(P, w("unlit")),
        Param::number(M, "meter-sacn/priority", "METERS SACN · PRIORITY", 0.0, wbs_sacn::PRIORITY_MAXIMUM as f64, "", 1.0).read(P, "/priority").write(P, w("priority")),
        Param::text(M, "meter-sacn/dest", "METERS SACN · DESTINATION").read(P, "/dest").write(P, w("dest")),
        Param::options(M, "meter-sacn/scale", "METERS SACN · SCALE", &crate::Scale::NAMES).read(P, "/scale").write(P, w("scale")),
        Param::options(M, "meter-sacn/law", "METERS SACN · LAW", &crate::Law::NAMES).read(P, "/law").write(P, w("law")),
        Param::options(M, "meter-sacn/colours", "METERS SACN · COLOURS", &crate::settings::COLOURS).read(P, "/colours").write(P, w("colours")),
        Param::number(M, "meter-sacn/level", "METERS SACN · LEVEL", 0.0, 100.0, "%", 1.0).read(P, "/level").write(P, w("level")),
    ]
}

#[cfg(test)]
mod tests {
    /// Each parameter reads a value in GET, and its write body is JSON once $v is filled.
    #[test]
    fn every_parameter_reads_and_writes() {
        let st = crate::get();
        for p in super::params() {
            let (_, ptr) = p.get.as_ref().unwrap();
            assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            let (_, body) = p.set.as_ref().unwrap();
            assert!(serde_json::from_str::<serde_json::Value>(&body.replace("$v", "1")).is_ok(), "{}", p.path);
        }
    }
}
