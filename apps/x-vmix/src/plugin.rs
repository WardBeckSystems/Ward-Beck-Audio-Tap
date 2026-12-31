// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the VISION MIXER for the Tap host: /api/vmix, /api/vmix/tally, the device and the parameters.
//!
//! Why a separate file: the connection to the host is one job. The host calls `plug`.

use crate::engine::{AUXES, BOX_CENTRE, BOX_PRESETS, BOX_SIZE, DSKS, INPUTS, KEYERS, KEY_MODES, MACROS, MEDIA, MIX_EFFECTS, PRESETS, SCENES, SOURCES};
use wbs_plugin::params::Parameter;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin. Why: the host finds the routes, the device and the start through the trait.
struct VmixPlugin;

impl Plugin for VmixPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "vmix"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/vmix" => Some(Ok(json_reply(&crate::status()))),
            "/api/vmix/tally" => Some(Ok(json_reply(&crate::tally_status()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/vmix").then(|| loads_object(body).and_then(|keys| crate::post(&keys)).map(|reply| json_reply(&reply)))
    }
}

/// Registers the plugin and its parameters. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&VmixPlugin);
    wbs_plugin::params::declare(params());
}

const MODULE: &str = "vmix";
const API: &str = "/api/vmix";

/// Gives every control of the bucket as a parameter (IS-12 property, IS-07 tally, LOGIC block, the API (Application Programming Interface) card).
///
/// Why: #185: "each control an IS-12 parameter". The bus picks and the transition keys can take a picture off air,
/// so they are `on_air` (LOGIC needs ARM).
pub fn params() -> Vec<Parameter> {
    let highest_source = SOURCES as f64;
    let mut parameters = vec![
        Parameter::number(MODULE, "vmix/me", "M/E · PANEL ON", 1.0, MIX_EFFECTS as f64, "", 1.0).read(API, "/me").write(API, r#"{"delegate": $v}"#),
        // X730
        Parameter::number(MODULE, "vmix/pgm", "VISION MIXER · PGM", 1.0, highest_source, "", 1.0).read(API, "/pgm").write(API, r#"{"pgm": $v}"#).on_air(),
        Parameter::number(MODULE, "vmix/pvw", "VISION MIXER · PST", 1.0, highest_source, "", 1.0).read(API, "/pvw").write(API, r#"{"pvw": $v}"#),
        // X731
        Parameter::action(MODULE, "vmix/cut", "M/E · CUT").write(API, r#"{"cut": true}"#).on_air(),
        Parameter::action(MODULE, "vmix/auto", "M/E · AUTO").write(API, r#"{"auto": true}"#).on_air(),
        Parameter::number(MODULE, "vmix/lever", "M/E · T-BAR", 0.0, 1.0, "", 0.01).read(API, "/trans/lever").write(API, r#"{"lever": $v}"#).on_air(),
        Parameter::options(MODULE, "vmix/trans", "M/E · TRANSITION", &["mix", "wipe", "sting"]).read(API, "/trans/kind").write(API, r#"{"trans": $v}"#),
        Parameter::number(MODULE, "vmix/rate", "M/E · RATE", 1.0, 999.0, "frames", 1.0).read(API, "/trans/rate").write(API, r#"{"rate": $v}"#),
        Parameter::number(MODULE, "vmix/pattern", "M/E · WIPE PATTERN", 1.0, 204.0, "SMPTE", 1.0).read(API, "/trans/pattern").write(API, r#"{"pattern": $v}"#),
        Parameter::boolean(MODULE, "vmix/reverse", "M/E · REVERSE").read(API, "/trans/reverse").write(API, r#"{"reverse": $v}"#),
        Parameter::boolean(MODULE, "vmix/flip_flop", "M/E · FLIP FLOP").read(API, "/trans/flip_flop").write(API, r#"{"flip_flop": $v}"#),
        Parameter::boolean(MODULE, "vmix/bkgd", "M/E · NEXT BKGD").read(API, "/trans/bkgd").write(API, r#"{"bkgd": $v}"#),
        // X735
        Parameter::boolean(MODULE, "vmix/store", "PRESETS · STORE").read(API, "/store").write(API, r#"{"store": $v}"#),
        Parameter::number(MODULE, "vmix/scene", "SCENE", 1.0, SCENES as f64, "", 1.0).read(API, "/scene").write(API, r#"{"scene": $v}"#),
        Parameter::action(MODULE, "vmix/scene/recall", "SCENE · RECALL").write(API, r#"{"scene_recall": true}"#).on_air(),
        Parameter::action(MODULE, "vmix/scene/store", "SCENE · STORE").write(API, r#"{"scene_store": true}"#),
        Parameter::boolean(MODULE, "vmix/video_follow/enabled", "VIDEO FOLLOW · ON").read(API, "/video_follow/enabled").write(API, r#"{"video_follow": {"enabled": $v}}"#).on_air(),
        Parameter::boolean(MODULE, "vmix/online", "VISION MIXER · FLOWXER ONLINE").read(API, "/online"),
    ];
    // X732
    for keyer in 1..=KEYERS {
        let parameter_path = |suffix: &str| format!("vmix/key/{keyer}/{suffix}");
        let label = |suffix: &str| format!("KEY {keyer} · {suffix}");
        let index = keyer - 1;
        parameters.push(Parameter::boolean(MODULE, parameter_path("on"), label("ON")).read(API, format!("/keyers/{index}/on")).write(API, format!(r#"{{"key": {keyer}, "on": $v}}"#)).on_air());
        parameters.push(Parameter::boolean(MODULE, parameter_path("tie"), label("TIE")).read(API, format!("/keyers/{index}/tie")).write(API, format!(r#"{{"key": {keyer}, "tie": $v}}"#)));
        parameters.push(Parameter::options(MODULE, parameter_path("mode"), label("MODE"), &KEY_MODES).read(API, format!("/keyers/{index}/mode")).write(API, format!(r#"{{"key": {keyer}, "mode": $v}}"#)));
        parameters.push(Parameter::number(MODULE, parameter_path("fill"), label("FILL"), 0.0, SOURCES as f64, "", 1.0).read(API, format!("/keyers/{index}/fill")).write(API, format!(r#"{{"key": {keyer}, "fill": $v}}"#)));
        parameters.push(Parameter::number(MODULE, parameter_path("clip"), label("CLIP"), 0.0, 1.0, "", 0.01).read(API, format!("/keyers/{index}/clip")).write(API, format!(r#"{{"key": {keyer}, "clip": $v}}"#)));
        parameters.push(Parameter::number(MODULE, parameter_path("gain"), label("GAIN"), 0.0, 1.0, "", 0.01).read(API, format!("/keyers/{index}/gain")).write(API, format!(r#"{{"key": {keyer}, "gain": $v}}"#)));
        // X759: the keyer's box
        parameters.push(Parameter::boolean(MODULE, parameter_path("box/on"), label("BOX ON")).read(API, format!("/keyers/{index}/box/on")).write(API, format!(r#"{{"key": {keyer}, "box": {{"on": $v}}}}"#)).on_air());
        for (setting, name, (lowest, highest)) in [("x", "BOX X", BOX_CENTRE), ("y", "BOX Y", BOX_CENTRE), ("size", "BOX SIZE", BOX_SIZE)] {
            parameters.push(Parameter::number(MODULE, parameter_path(&format!("box/{setting}")), label(name), lowest, highest, "", 0.01).read(API, format!("/keyers/{index}/box/{setting}")).write(API, format!(r#"{{"key": {keyer}, "box": {{"{setting}": $v}}}}"#)).on_air());
        }
        parameters.push(Parameter::boolean(MODULE, parameter_path("fly"), label("FLY")).read(API, format!("/keyers/{index}/fly")).write(API, format!(r#"{{"key": {keyer}, "fly": $v}}"#)));
        for preset in BOX_PRESETS {
            parameters.push(Parameter::action(MODULE, parameter_path(&format!("box/{}", preset.replace('-', "_"))), label(&format!("BOX {}", preset.to_uppercase()))).write(API, format!(r#"{{"key": {keyer}, "box_preset": "{preset}"}}"#)).on_air());
        }
    }
    // X733
    for downstream in 1..=DSKS {
        let parameter_path = |suffix: &str| format!("vmix/dsk/{downstream}/{suffix}");
        let label = |suffix: &str| format!("DSK {downstream} · {suffix}");
        let index = downstream - 1;
        parameters.push(Parameter::boolean(MODULE, parameter_path("on"), label("ON AIR")).read(API, format!("/dsks/{index}/on")));
        parameters.push(Parameter::action(MODULE, parameter_path("cut"), label("CUT")).write(API, format!(r#"{{"dsk": {downstream}, "cut": true}}"#)).on_air());
        parameters.push(Parameter::action(MODULE, parameter_path("auto"), label("AUTO")).write(API, format!(r#"{{"dsk": {downstream}, "auto": true}}"#)).on_air());
        parameters.push(Parameter::boolean(MODULE, parameter_path("tie"), label("TIE")).read(API, format!("/dsks/{index}/tie")).write(API, format!(r#"{{"dsk": {downstream}, "tie": $v}}"#)));
        parameters.push(Parameter::number(MODULE, parameter_path("rate"), label("RATE"), 1.0, 999.0, "frames", 1.0).read(API, format!("/dsks/{index}/rate")).write(API, format!(r#"{{"dsk": {downstream}, "rate": $v}}"#)));
        parameters.push(Parameter::number(MODULE, parameter_path("fill"), label("FILL"), 0.0, SOURCES as f64, "", 1.0).read(API, format!("/dsks/{index}/fill")).write(API, format!(r#"{{"dsk": {downstream}, "fill": $v}}"#)));
    }
    // X734
    for auxiliary in 1..=AUXES {
        parameters.push(Parameter::number(MODULE, format!("vmix/aux/{auxiliary}/source"), format!("AUX {auxiliary} · SOURCE"), 0.0, SOURCES as f64, "", 1.0)
            .read(API, format!("/auxes/{}/source", auxiliary - 1)).write(API, format!(r#"{{"aux": {auxiliary}, "source": $v}}"#)).on_air());
    }
    // X735
    for preset in 1..=PRESETS {
        parameters.push(Parameter::action(MODULE, format!("vmix/preset/{preset}"), format!("ME PRESET {preset}")).write(API, format!(r#"{{"preset": {preset}}}"#)).on_air());
    }
    for macro_number in 1..=MACROS {
        parameters.push(Parameter::action(MODULE, format!("vmix/macro/{macro_number}/play"), format!("MACRO {macro_number} · PLAY")).write(API, format!(r#"{{"macro": {macro_number}, "play": true}}"#)).on_air());
    }
    // X736
    for player in 1..=MEDIA {
        let index = player - 1;
        let name = if player <= 2 { format!("STILL {player}") } else { format!("CLIP {}", player - 2) };
        parameters.push(Parameter::boolean(MODULE, format!("vmix/player/{player}/playing"), format!("{name} · PLAYING")).read(API, format!("/players/{index}/playing")));
        parameters.push(Parameter::action(MODULE, format!("vmix/player/{player}/play"), format!("{name} · PLAY")).write(API, format!(r#"{{"player": {player}, "do": "play"}}"#)).on_air());
        parameters.push(Parameter::boolean(MODULE, format!("vmix/player/{player}/loop"), format!("{name} · LOOP")).read(API, format!("/players/{index}/looped")).write(API, format!(r#"{{"player": {player}, "loop": $v}}"#)));
        parameters.push(Parameter::action(MODULE, format!("vmix/player/{player}/cue"), format!("{name} · CUE")).write(API, format!(r#"{{"player": {player}, "do": "cue"}}"#)));
        parameters.push(Parameter::action(MODULE, format!("vmix/player/{player}/stop"), format!("{name} · STOP")).write(API, format!(r#"{{"player": {player}, "do": "stop"}}"#)));
    }
    parameters.extend(follow_parameters());
    parameters.extend(chroma_parameters());
    parameters
}

/// The CHROMA KEYER's parameters (X743, XTM.WBSps.ca#271): the link, the video delay and, for each keyer, its
/// switch, its lamp and every setting. The switch and the mask view change the picture, so they are `on_air`.
///
/// Why: the control protocols and their presets hold the key settings like any other control.
fn chroma_parameters() -> Vec<Parameter> {
    use crate::chroma::{LATENCY_MAXIMUM, NUMBERS};
    let mut list = vec![
        Parameter::boolean(MODULE, "vmix/chroma/enabled", "CHROMA KEYER · LINK").read(API, "/chroma/enabled").write(API, r#"{"chroma": {"link": {"enabled": $v}}}"#).on_air(),
        Parameter::boolean(MODULE, "vmix/chroma/online", "CHROMA KEYER · ONLINE").read(API, "/chroma/online"),
        Parameter::number(MODULE, "vmix/chroma/latency", "CHROMA KEYER · VIDEO LATENCY", 0.0, LATENCY_MAXIMUM, "ms", 1.0).read(API, "/chroma/latency_milliseconds").write(API, r#"{"chroma": {"latency_milliseconds": $v}}"#),
    ];
    for keyer in 1..=KEYERS {
        let index = keyer - 1;
        let path = |setting: &str| format!("vmix/chroma/{keyer}/{setting}");
        let label = |setting: &str| format!("CHROMA KEY {keyer} · {}", setting.to_uppercase().replace('_', " "));
        let read = |setting: &str| format!("/chroma/keyers/{index}/{setting}");
        let write = |setting: &str| format!(r#"{{"chroma": {{"key": {keyer}, "{setting}": $v}}}}"#);
        list.push(Parameter::boolean(MODULE, path("on"), label("on")).read(API, read("on")).write(API, write("on")).on_air());
        list.push(Parameter::boolean(MODULE, path("confirmed"), label("confirmed")).read(API, read("confirmed")));
        list.push(Parameter::boolean(MODULE, path("show_mask"), label("show_mask")).read(API, read("show_mask")).write(API, write("show_mask")).on_air());
        for (setting, lowest, highest, _) in NUMBERS {
            let step = if highest > 1.0 { 1.0 } else { 0.01 };
            list.push(Parameter::number(MODULE, path(setting), label(setting), lowest, highest, "", step).read(API, read(setting)).write(API, write(setting)));
        }
    }
    list
}

/// The AUDIO FOLLOW's parameters (X737, XTM.WBSps.ca#225 / #226): the module's keys and, for each GPI
/// (General Purpose Interface), its lamp, its detector pick, its knobs and its two cameras.
///
/// Why: "every setting an IS-12 parameter, every lamp an IS-07 tally". AUTO-FOLLOW cuts the programme, so it is
/// `on_air` (LOGIC needs ARM); the picks only say what a later cut takes.
fn follow_parameters() -> Vec<Parameter> {
    use crate::follow::{Detector, ATTACK_RANGE, GPIS, HOLD_OFF_RANGE, PTZ_PRESETS, RELEASE_RANGE, THRESHOLD_RANGE, WIDE_AFTER_RANGE};
    let sources = INPUTS as f64;
    let mut list = vec![
        Parameter::boolean(MODULE, "vmix/follow/auto", "AUDIO FOLLOW · AUTO-FOLLOW").read(API, "/follow/auto_follow").write(API, r#"{"auto_follow": $v}"#).on_air(),
        Parameter::options(MODULE, "vmix/follow/set", "AUDIO FOLLOW · CAMERA SET", &["A", "B"]).read(API, "/follow/set").write(API, r#"{"follow_set": $v}"#),
        Parameter::options(MODULE, "vmix/follow/take", "AUDIO FOLLOW · TAKE", &["cut", "auto"]).read(API, "/follow/take").write(API, r#"{"follow_take": $v}"#),
        Parameter::number(MODULE, "vmix/follow/wide", "AUDIO FOLLOW · WIDE", 0.0, sources, "", 1.0).read(API, "/follow/wide").write(API, r#"{"wide": $v}"#),
        Parameter::number(MODULE, "vmix/follow/wide_after", "AUDIO FOLLOW · WIDE AFTER", WIDE_AFTER_RANGE.0, WIDE_AFTER_RANGE.1, "s", 0.5).read(API, "/follow/wide_after_s").write(API, r#"{"wide_after_s": $v}"#),
        Parameter::number(MODULE, "vmix/follow/followed", "AUDIO FOLLOW · FOLLOWED GPI", 0.0, GPIS as f64, "", 1.0).read(API, "/follow/followed"),
    ];
    let words: Vec<String> = Detector::every().into_iter().map(Detector::word).collect();
    let word_list: Vec<&str> = words.iter().map(String::as_str).collect();
    for number in 1..=GPIS {
        let index = number - 1;
        let path = |setting: &str| format!("vmix/gpi/{number}/{setting}");
        let label = |setting: &str| format!("GPI {number} · {setting}");
        let read = |key: &str| format!("/follow/gpis/{index}/{key}");
        let write = |key: &str| format!(r#"{{"gpi": {number}, "{key}": $v}}"#);
        list.push(Parameter::boolean(MODULE, path("on"), label("ON")).read(API, read("on")));
        list.push(Parameter::options(MODULE, path("source"), label("SOURCE"), &word_list).read(API, read("source")).write(API, write("source")));
        list.push(Parameter::number(MODULE, path("threshold"), label("THRESHOLD"), THRESHOLD_RANGE.0, THRESHOLD_RANGE.1, "dB", 1.0).read(API, read("threshold_db")).write(API, write("threshold_db")));
        list.push(Parameter::number(MODULE, path("attack"), label("ATTACK"), ATTACK_RANGE.0, ATTACK_RANGE.1, "ms", 10.0).read(API, read("attack_ms")).write(API, write("attack_ms")));
        list.push(Parameter::number(MODULE, path("release"), label("RELEASE"), RELEASE_RANGE.0, RELEASE_RANGE.1, "ms", 10.0).read(API, read("release_ms")).write(API, write("release_ms")));
        list.push(Parameter::number(MODULE, path("hold_off"), label("HOLD-OFF"), HOLD_OFF_RANGE.0, HOLD_OFF_RANGE.1, "s", 0.1).read(API, read("hold_off_s")).write(API, write("hold_off_s")));
        list.push(Parameter::number(MODULE, path("camera_a"), label("CAMERA SET A"), 0.0, sources, "", 1.0).read(API, read("camera_a")).write(API, write("camera_a")));
        list.push(Parameter::number(MODULE, path("camera_b"), label("CAMERA SET B"), 0.0, sources, "", 1.0).read(API, read("camera_b")).write(API, write("camera_b")));
        list.push(Parameter::number(MODULE, path("preset"), label("PTZ PRESET"), 0.0, PTZ_PRESETS as f64, "", 1.0).read(API, read("preset")).write(API, write("preset")));
    }
    list
}

#[cfg(test)]
mod tests {
    /// Every parameter's read pointer finds a value in GET; every path is unique.
    #[test]
    fn every_parameter_reads_a_value() {
        let status = crate::status();
        let parameters = super::params();
        let mut seen = std::collections::HashSet::new();
        for parameter in &parameters {
            assert!(seen.insert(parameter.path.clone()), "{} twice", parameter.path);
            if let Some((_, pointer)) = &parameter.get {
                assert!(status.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
        }
        assert!(parameters.len() > 80);
    }

    /// Each write template is JSON (JavaScript Object Notation) once the value goes in.
    #[test]
    fn every_write_is_json() {
        for parameter in super::params() {
            if let Some((_, body)) = &parameter.set {
                let text = body.replace("$v", "1");
                assert!(serde_json::from_str::<serde_json::Value>(&text).is_ok(), "{}: {text}", parameter.path);
            }
        }
    }
}
