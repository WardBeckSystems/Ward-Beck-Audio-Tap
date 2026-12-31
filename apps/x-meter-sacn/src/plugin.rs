// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of METERS AS sACN for the Tap host: the route /api/meter-sacn, the device, and the parameters (IS-07,
//! IS-12, LOGIC and the API (Application Programming Interface) card read them from the registry).

use wbs_plugin::reply::loads_object;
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
        (path == "/api/meter-sacn").then(|| loads_object(body).and_then(|fields| crate::post(&fields)).map(|reply| json_reply(&reply)))
    }
}

/// Registers the plugin and its parameters. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&MeterSacnPlugin);
    wbs_plugin::params::declare(params());
}

/// The parameters: enable, start universe, start address, fixture mode, unlit level, priority, destination, the
/// scale, law, colours and level of the lamps, the network interface, every flow, the universe limit and re-address.
pub fn params() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    const MODULE: &str = "meter-sacn";
    const PATH: &str = "/api/meter-sacn";
    let write_body = |key: &str| format!(r#"{{"{key}": $v}}"#);
    vec![
        Parameter::boolean(MODULE, "meter-sacn/enabled", "METERS SACN · ON").read(PATH, "/enabled").write(PATH, write_body("enabled")),
        Parameter::number(MODULE, "meter-sacn/universe", "METERS SACN · UNIVERSE", 1.0, wbs_sacn::UNIVERSE_MAXIMUM as f64, "", 1.0).read(PATH, "/universe").write(PATH, write_body("universe")),
        Parameter::number(MODULE, "meter-sacn/address", "METERS SACN · ADDRESS", 1.0, 512.0, "", 1.0).read(PATH, "/address").write(PATH, write_body("address")),
        Parameter::options(MODULE, "meter-sacn/mode", "METERS SACN · FIXTURE", &crate::Mode::NAMES).read(PATH, "/mode").write(PATH, write_body("mode")),
        Parameter::number(MODULE, "meter-sacn/unlit", "METERS SACN · UNLIT", 0.0, 100.0, "%", 1.0).read(PATH, "/unlit").write(PATH, write_body("unlit")),
        Parameter::number(MODULE, "meter-sacn/priority", "METERS SACN · PRIORITY", 0.0, wbs_sacn::PRIORITY_MAXIMUM as f64, "", 1.0).read(PATH, "/priority").write(PATH, write_body("priority")),
        Parameter::text(MODULE, "meter-sacn/dest", "METERS SACN · DESTINATION").read(PATH, "/dest").write(PATH, write_body("dest")),
        Parameter::options(MODULE, "meter-sacn/scale", "METERS SACN · SCALE", &crate::Scale::NAMES).read(PATH, "/scale").write(PATH, write_body("scale")),
        Parameter::options(MODULE, "meter-sacn/law", "METERS SACN · LAW", &crate::Law::NAMES).read(PATH, "/law").write(PATH, write_body("law")),
        Parameter::options(MODULE, "meter-sacn/colours", "METERS SACN · COLOURS", &crate::settings::COLOURS).read(PATH, "/colours").write(PATH, write_body("colours")),
        Parameter::number(MODULE, "meter-sacn/level", "METERS SACN · LEVEL", 0.0, 100.0, "%", 1.0).read(PATH, "/level").write(PATH, write_body("level")),
        // last, so that the object ids of the parameters before it stay as they were
        Parameter::text(MODULE, "meter-sacn/interface", "METERS SACN · INTERFACE").read(PATH, "/interface").write(PATH, write_body("interface")),
        Parameter::boolean(MODULE, "meter-sacn/every_flow", "METERS SACN · EVERY FLOW").read(PATH, "/every_flow").write(PATH, write_body("every_flow")),
        Parameter::number(MODULE, "meter-sacn/max_universes", "METERS SACN · UNIVERSE LIMIT", 1.0, 1024.0, "", 1.0).read(PATH, "/max_universes").write(PATH, write_body("max_universes")),
        Parameter::action(MODULE, "meter-sacn/readdress", "METERS SACN · RE-ADDRESS").write(PATH, r#"{"readdress": true}"#),
    ]
}

#[cfg(test)]
mod tests {
    /// Each parameter reads a value in GET, and its write body is JSON (JavaScript Object Notation) once $v is filled.
    #[test]
    fn every_parameter_reads_and_writes() {
        let status = crate::get();
        for parameter in super::params() {
            // an action has nothing to read
            if let Some((_, pointer)) = parameter.get.as_ref() {
                assert!(status.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
            let (_, body) = parameter.set.as_ref().unwrap();
            assert!(serde_json::from_str::<serde_json::Value>(&body.replace("$v", "1")).is_ok(), "{}", parameter.path);
        }
    }
}
