// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! CONDITIONING's plugin for the Tap host: the route /api/conditioning, the units as devices, every control a parameter.

use crate::model::{CC_CONTROLS, CC_UNITS, CLIPS, FRC_DELAY, FS_CONTROLS, FS_UNITS, MODES, RATES, REFERENCES, SIMDS};
use wbs_plugin::params::Param;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin. Why: the host finds the routes, the devices and the start through the `Plugin` trait.
struct CondPlugin;

impl Plugin for CondPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "conditioning"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/conditioning").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/conditioning").then(|| {
            serde_json::from_str::<serde_json::Value>(body).map_err(|e| e.to_string()).and_then(|v| crate::post(&v)).map(|v| json_reply(&v))
        })
    }
}

/// Registers the plugin and its parameters. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&CondPlugin);
    wbs_plugin::params::declare(params());
}

/// The template that sets `key` of `unit` to the parameter's value.
fn set(unit: &str, key: &str) -> String {
    format!(r#"{{"unit": "{unit}", "set": {{"{key}": $v}}}}"#)
}

/// Gives every control as a parameter: `conditioning/fs1/gain`, `conditioning/cc2/gamut_clip`,
/// `conditioning/frc/rate`, `conditioning/simd`. Why: issue #185: each control an IS-12 parameter.
pub fn params() -> Vec<Param> {
    const M: &str = "conditioning";
    const API: &str = "/api/conditioning";
    let mut v = Vec::new();
    for i in 0..FS_UNITS {
        let u = format!("fs{}", i + 1);
        let l = format!("FRAME SYNC {}", i + 1);
        for c in FS_CONTROLS {
            v.push(Param::number(M, format!("{M}/{u}/{}", c.key), format!("{l} · {}", c.label), c.min, c.max, c.unit, c.step).read(API, format!("/fs/{i}/unit/{}", c.key)).write(API, set(&u, c.key)));
        }
        v.push(Param::boolean(M, format!("{M}/{u}/bypass"), format!("{l} · BYPASS")).read(API, format!("/fs/{i}/unit/bypass")).write(API, set(&u, "bypass")).on_air());
        v.push(Param::options(M, format!("{M}/{u}/reference"), format!("{l} · REFERENCE"), REFERENCES).read(API, format!("/fs/{i}/unit/reference")).write(API, set(&u, "reference")));
        v.push(Param::number(M, format!("{M}/{u}/cc_channel"), format!("{l} · CHANNEL"), 1.0, 16.0, "", 1.0).read(API, format!("/fs/{i}/unit/cc_channel")).write(API, set(&u, "cc_channel")));
    }
    for i in 0..CC_UNITS {
        let u = format!("cc{}", i + 1);
        let l = format!("COLOUR CORRECT {}", i + 1);
        for c in CC_CONTROLS {
            v.push(Param::number(M, format!("{M}/{u}/{}", c.key), format!("{l} · {}", c.label), c.min, c.max, c.unit, c.step).read(API, format!("/cc/{i}/unit/{}", c.key)).write(API, set(&u, c.key)));
        }
        v.push(Param::boolean(M, format!("{M}/{u}/bypass"), format!("{l} · BYPASS")).read(API, format!("/cc/{i}/unit/bypass")).write(API, set(&u, "bypass")).on_air());
        v.push(Param::boolean(M, format!("{M}/{u}/gamut_clip"), format!("{l} · GAMUT CLIP")).read(API, format!("/cc/{i}/unit/gamut_clip")).write(API, set(&u, "gamut_clip")));
        v.push(Param::options(M, format!("{M}/{u}/clip"), format!("{l} · CLIP"), CLIPS).read(API, format!("/cc/{i}/unit/clip")).write(API, set(&u, "clip")));
        v.push(Param::number(M, format!("{M}/{u}/cc_channel"), format!("{l} · CHANNEL"), 1.0, 16.0, "", 1.0).read(API, format!("/cc/{i}/unit/cc_channel")).write(API, set(&u, "cc_channel")));
    }
    v.push(Param::options(M, format!("{M}/frc/rate"), "FRAME RATE · TARGET RATE", RATES).read(API, "/frc/unit/rate").write(API, set("frc", "rate")).on_air());
    v.push(Param::options(M, format!("{M}/frc/mode"), "FRAME RATE · MODE", MODES).read(API, "/frc/unit/mode").write(API, set("frc", "mode")));
    v.push(
        Param::number(M, format!("{M}/frc/delay_ms"), "FRAME RATE · DELAY", FRC_DELAY.min, FRC_DELAY.max, FRC_DELAY.unit, FRC_DELAY.step)
            .read(API, "/frc/unit/delay_ms")
            .write(API, set("frc", "delay_ms")),
    );
    v.push(Param::boolean(M, format!("{M}/frc/restart"), "FRAME RATE · RESTART NEEDED").read(API, "/frc/restart"));
    v.push(Param::options(M, format!("{M}/simd"), "COLOUR CORRECT · SIMD", SIMDS).read(API, "/links/simd").write(API, r#"{"links": {"simd": $v}}"#));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every read pointer finds a value; every write template makes a body that parses.
    #[test]
    fn every_parameter_reads_and_writes() {
        let st = serde_json::to_value(crate::engine::Engine::new(Default::default()).reply()).unwrap();
        for p in params() {
            if let Some((_, ptr)) = &p.get {
                assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            }
            let sample = match &p.kind {
                wbs_plugin::params::Kind::Number { min, .. } => serde_json::json!(min),
                wbs_plugin::params::Kind::Bool => serde_json::json!(true),
                wbs_plugin::params::Kind::Enum(o) => serde_json::json!(o[0]),
                _ => continue,
            };
            if p.set.is_none() {
                continue;
            }
            let (_, body) = p.body(&sample).unwrap();
            crate::types::parse(&body).unwrap_or_else(|e| panic!("{}: {e}", p.path));
        }
    }

    /// The plugin answers /api/conditioning only.
    #[test]
    fn routes() {
        assert!(CondPlugin.get("/api/conditioning", "").is_some());
        assert!(CondPlugin.get(&format!("{}x", "/api/conditioning"), "").is_none());
        assert_eq!(CondPlugin.endpoints().iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["/api/conditioning"]);
    }
}
