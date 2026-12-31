// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! CONDITIONING's plugin for the Tap host: the routes /api/conditioning, /api/conditioning/scaler and /api/conditioning/dynamic_range, the units as devices, every control a parameter.

use crate::model::{CC_CONTROLS, CC_UNITS, CLIPS, FRAME_RATE_CONVERTER_DELAY, FRAME_SYNC_CONTROLS, FRAME_SYNC_UNITS, MODES, RATES, REFERENCES, SIMDS};
use wbs_plugin::params::Parameter;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin. Why: the host finds the routes, the devices and the start through the `Plugin` trait.
struct ConditioningPlugin;

impl Plugin for ConditioningPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "conditioning"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
        crate::scaler::start();
        crate::dynamic::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        if path == "/api/conditioning/scaler" {
            return Some(Ok(json_reply(&crate::scaler::status())));
        }
        if path == "/api/conditioning/dynamic_range" {
            return Some(Ok(json_reply(&crate::dynamic::status())));
        }
        (path == "/api/conditioning").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        let read = || serde_json::from_str::<serde_json::Value>(body).map_err(|error| error.to_string());
        if path == "/api/conditioning/scaler" {
            return Some(read().and_then(|body_value| crate::scaler::post(&body_value)).map(|body_value| json_reply(&body_value)));
        }
        if path == "/api/conditioning/dynamic_range" {
            return Some(read().and_then(|body_value| crate::dynamic::post(&body_value)).map(|body_value| json_reply(&body_value)));
        }
        (path == "/api/conditioning").then(|| read().and_then(|body_value| crate::post(&body_value)).map(|body_value| json_reply(&body_value)))
    }
}

/// Registers the plugin and its parameters. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&ConditioningPlugin);
    wbs_plugin::params::declare(params());
}

/// The template that sets `key` of `unit` to the parameter's value.
fn set(unit: &str, key: &str) -> String {
    format!(r#"{{"unit": "{unit}", "set": {{"{key}": $v}}}}"#)
}

/// Gives every control as a parameter: `conditioning/fs1/gain`, `conditioning/cc2/gamut_clip`,
/// `conditioning/frc/rate`, `conditioning/simd`. Why: issue #185: each control an IS-12 parameter.
pub fn params() -> Vec<Parameter> {
    const MODULE: &str = "conditioning";
    const API: &str = "/api/conditioning";
    let mut parameters = Vec::new();
    for index in 0..FRAME_SYNC_UNITS {
        let unit = format!("fs{}", index + 1);
        let label = format!("FRAME SYNC {}", index + 1);
        for control in FRAME_SYNC_CONTROLS {
            parameters.push(Parameter::number(MODULE, format!("{MODULE}/{unit}/{}", control.key), format!("{label} · {}", control.label), control.minimum, control.maximum, control.unit, control.step).read(API, format!("/fs/{index}/unit/{}", control.key)).write(API, set(&unit, control.key)));
        }
        parameters.push(Parameter::boolean(MODULE, format!("{MODULE}/{unit}/bypass"), format!("{label} · BYPASS")).read(API, format!("/fs/{index}/unit/bypass")).write(API, set(&unit, "bypass")).on_air());
        parameters.push(Parameter::options(MODULE, format!("{MODULE}/{unit}/reference"), format!("{label} · REFERENCE"), REFERENCES).read(API, format!("/fs/{index}/unit/reference")).write(API, set(&unit, "reference")));
        parameters.push(Parameter::number(MODULE, format!("{MODULE}/{unit}/cc_channel"), format!("{label} · CHANNEL"), 1.0, 16.0, "", 1.0).read(API, format!("/fs/{index}/unit/cc_channel")).write(API, set(&unit, "cc_channel")));
    }
    for index in 0..CC_UNITS {
        let unit = format!("cc{}", index + 1);
        let label = format!("COLOUR CORRECT {}", index + 1);
        for control in CC_CONTROLS {
            parameters.push(Parameter::number(MODULE, format!("{MODULE}/{unit}/{}", control.key), format!("{label} · {}", control.label), control.minimum, control.maximum, control.unit, control.step).read(API, format!("/cc/{index}/unit/{}", control.key)).write(API, set(&unit, control.key)));
        }
        parameters.push(Parameter::boolean(MODULE, format!("{MODULE}/{unit}/bypass"), format!("{label} · BYPASS")).read(API, format!("/cc/{index}/unit/bypass")).write(API, set(&unit, "bypass")).on_air());
        parameters.push(Parameter::boolean(MODULE, format!("{MODULE}/{unit}/gamut_clip"), format!("{label} · GAMUT CLIP")).read(API, format!("/cc/{index}/unit/gamut_clip")).write(API, set(&unit, "gamut_clip")));
        parameters.push(Parameter::options(MODULE, format!("{MODULE}/{unit}/clip"), format!("{label} · CLIP"), CLIPS).read(API, format!("/cc/{index}/unit/clip")).write(API, set(&unit, "clip")));
        parameters.push(Parameter::number(MODULE, format!("{MODULE}/{unit}/cc_channel"), format!("{label} · CHANNEL"), 1.0, 16.0, "", 1.0).read(API, format!("/cc/{index}/unit/cc_channel")).write(API, set(&unit, "cc_channel")));
    }
    parameters.push(Parameter::options(MODULE, format!("{MODULE}/frc/rate"), "FRAME RATE · TARGET RATE", RATES).read(API, "/frc/unit/rate").write(API, set("frc", "rate")).on_air());
    parameters.push(Parameter::options(MODULE, format!("{MODULE}/frc/mode"), "FRAME RATE · MODE", MODES).read(API, "/frc/unit/mode").write(API, set("frc", "mode")));
    parameters.push(
        Parameter::number(MODULE, format!("{MODULE}/frc/delay_ms"), "FRAME RATE · DELAY", FRAME_RATE_CONVERTER_DELAY.minimum, FRAME_RATE_CONVERTER_DELAY.maximum, FRAME_RATE_CONVERTER_DELAY.unit, FRAME_RATE_CONVERTER_DELAY.step)
            .read(API, "/frc/unit/delay_ms")
            .write(API, set("frc", "delay_ms")),
    );
    parameters.push(Parameter::number(MODULE, format!("{MODULE}/frc/alignment_milliseconds"), "FRAME RATE · AUDIO DELAY (MILLISECONDS)", 0.0, 1000.0, "ms", 1.0).read(API, "/frc/alignment_milliseconds"));
    parameters.push(Parameter::boolean(MODULE, format!("{MODULE}/frc/restart"), "FRAME RATE · RESTART NEEDED").read(API, "/frc/restart"));
    parameters.push(Parameter::boolean(MODULE, format!("{MODULE}/cc_restart"), "COLOUR CORRECTOR · RESTART NEEDED").read(API, "/cc_restart"));
    parameters.push(Parameter::action(MODULE, format!("{MODULE}/apply"), "APPLY · RESTART WHAT WAITS").write(API, r#"{"apply": true}"#).on_air());
    parameters.push(Parameter::options(MODULE, format!("{MODULE}/simd"), "COLOUR CORRECT · SIMD", SIMDS).read(API, "/links/simd").write(API, r#"{"links": {"simd": $v}}"#));
    scaler_parameters(&mut parameters);
    dynamic_range_parameters(&mut parameters);
    parameters
}

/// SCALER 1-2 as parameters: `conditioning/sc1/ratio`, `conditioning/sc2/recall_3`.
fn scaler_parameters(parameters: &mut Vec<Parameter>) {
    use crate::scaler::{PRESETS, RASTERS, RATES, RATIOS, SCANS, UNITS};
    const MODULE: &str = "conditioning";
    const API: &str = "/api/conditioning/scaler";
    for index in 0..UNITS {
        let unit = format!("sc{}", index + 1);
        let label = format!("SCALER {}", index + 1);
        parameters.push(Parameter::boolean(MODULE, format!("{MODULE}/{unit}/engaged"), format!("{label} · ENGAGE")).read(API, format!("/units/{index}/engaged")).write(API, set(&unit, "engaged")).on_air());
        for (key, name, options) in [("ratio", "RATIO", RATIOS), ("raster", "RASTER", RASTERS), ("rate", "RATE", RATES), ("scan", "SCAN", SCANS)] {
            parameters.push(Parameter::options(MODULE, format!("{MODULE}/{unit}/{key}"), format!("{label} · {name}"), options).read(API, format!("/units/{index}/{key}")).write(API, set(&unit, key)).on_air());
        }
        for (key, name) in [("left", "X"), ("top", "Y"), ("width", "WIDTH"), ("height", "HEIGHT")] {
            parameters.push(Parameter::number(MODULE, format!("{MODULE}/{unit}/{key}"), format!("{label} · {name}"), 0.0, 8192.0, "", 2.0).read(API, format!("/units/{index}/{key}")).write(API, set(&unit, key)).on_air());
        }
        for preset in 1..=PRESETS {
            parameters.push(Parameter::action(MODULE, format!("{MODULE}/{unit}/recall_{preset}"), format!("{label} · RECALL {preset}")).write(API, format!(r#"{{"unit": "{unit}", "recall": {preset}}}"#)).on_air());
        }
    }
}

/// DYNAMIC RANGE 1-2 as parameters: `conditioning/dr1/direction`, `conditioning/dr2/recall_3`.
fn dynamic_range_parameters(parameters: &mut Vec<Parameter>) {
    use crate::dynamic::{DIRECTIONS, GAIN, KNEE, PEAK, PRESETS, TABLES, UNITS};
    const MODULE: &str = "conditioning";
    const API: &str = "/api/conditioning/dynamic_range";
    for index in 0..UNITS {
        let unit = format!("dr{}", index + 1);
        let label = format!("DYNAMIC RANGE {}", index + 1);
        parameters.push(Parameter::boolean(MODULE, format!("{MODULE}/{unit}/engaged"), format!("{label} · ENGAGE")).read(API, format!("/units/{index}/engaged")).write(API, set(&unit, "engaged")).on_air());
        for (key, name, options) in [("direction", "DIRECTION", DIRECTIONS), ("table", "TABLE", TABLES)] {
            parameters.push(Parameter::options(MODULE, format!("{MODULE}/{unit}/{key}"), format!("{label} · {name}"), options).read(API, format!("/units/{index}/{key}")).write(API, set(&unit, key)).on_air());
        }
        for (key, name, range, suffix, step) in [("gain", "GAIN", GAIN, "dB", 0.5), ("knee", "KNEE", KNEE, "", 0.05), ("peak", "SOURCE PEAK", PEAK, "cd/m²", 100.0)] {
            parameters.push(Parameter::number(MODULE, format!("{MODULE}/{unit}/{key}"), format!("{label} · {name}"), range.0, range.1, suffix, step).read(API, format!("/units/{index}/{key}")).write(API, set(&unit, key)).on_air());
        }
        for preset in 1..=PRESETS {
            parameters.push(Parameter::action(MODULE, format!("{MODULE}/{unit}/recall_{preset}"), format!("{label} · RECALL {preset}")).write(API, format!(r#"{{"unit": "{unit}", "recall": {preset}}}"#)).on_air());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every read pointer finds a value; every write template makes a body that parses.
    #[test]
    fn every_parameter_reads_and_writes() {
        let state = serde_json::to_value(crate::engine::Engine::new(Default::default()).reply()).unwrap();
        let scaler = crate::scaler::status();
        let dynamic_range = crate::dynamic::status();
        for parameter in params() {
            let scaled = parameter.path.starts_with("conditioning/sc1/") || parameter.path.starts_with("conditioning/sc2/");
            let ranged = parameter.path.starts_with("conditioning/dr1/") || parameter.path.starts_with("conditioning/dr2/");
            if let Some((_, pointer)) = &parameter.get {
                assert!(if scaled { &scaler } else if ranged { &dynamic_range } else { &state }.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
            let sample = match &parameter.kind {
                wbs_plugin::params::Kind::Number { min, .. } => serde_json::json!(min),
                wbs_plugin::params::Kind::Bool => serde_json::json!(true),
                wbs_plugin::params::Kind::Enum(options) => serde_json::json!(options[0]),
                _ => continue,
            };
            if parameter.set.is_none() {
                continue;
            }
            let (_, body) = parameter.body(&sample).unwrap();
            let read = if scaled { crate::scaler::parse(&body).map(drop) } else if ranged { crate::dynamic::parse(&body).map(drop) } else { crate::types::parse(&body).map(drop) };
            read.unwrap_or_else(|error| panic!("{}: {error}", parameter.path));
        }
    }

    /// The plugin answers its three routes only.
    #[test]
    fn routes() {
        assert!(ConditioningPlugin.get("/api/conditioning", "").is_some());
        assert!(ConditioningPlugin.get(&format!("{}x", "/api/conditioning"), "").is_none());
        assert_eq!(ConditioningPlugin.endpoints().iter().map(|endpoint| endpoint.path.as_str()).collect::<Vec<_>>(), ["/api/conditioning/scaler", "/api/conditioning/dynamic_range", "/api/conditioning"]);
    }
}
