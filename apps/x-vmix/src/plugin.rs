// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the VISION MIXER for the Tap host: /api/vmix, /api/vmix/tally, the device and the parameters.
//!
//! Why a separate file: the connection to the host is one job. The host calls `plug`.

use crate::engine::{AUXES, DSKS, KEYERS, KEY_MODES, MACROS, MEDIA, PRESETS, SCENES, SOURCES};
use wbs_plugin::params::Param;
use wbs_plugin::reply::loads_obj;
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
        (path == "/api/vmix").then(|| loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v)))
    }
}

/// Registers the plugin and its parameters. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&VmixPlugin);
    wbs_plugin::params::declare(params());
}

const M: &str = "vmix";
const API: &str = "/api/vmix";

/// Gives every control of the bucket as a parameter (IS-12 property, IS-07 tally, LOGIC block, the API card).
///
/// Why: #185: "each control an IS-12 parameter". The bus picks and the transition keys can take a picture off air,
/// so they are `on_air` (LOGIC needs ARM).
pub fn params() -> Vec<Param> {
    let n = SOURCES as f64;
    let mut v = vec![
        // X730
        Param::number(M, "vmix/pgm", "VISION MIXER · PGM", 1.0, n, "", 1.0).read(API, "/pgm").write(API, r#"{"pgm": $v}"#).on_air(),
        Param::number(M, "vmix/pvw", "VISION MIXER · PST", 1.0, n, "", 1.0).read(API, "/pvw").write(API, r#"{"pvw": $v}"#),
        // X731
        Param::action(M, "vmix/cut", "M/E · CUT").write(API, r#"{"cut": true}"#).on_air(),
        Param::action(M, "vmix/auto", "M/E · AUTO").write(API, r#"{"auto": true}"#).on_air(),
        Param::number(M, "vmix/lever", "M/E · T-BAR", 0.0, 1.0, "", 0.01).read(API, "/trans/lever").write(API, r#"{"lever": $v}"#).on_air(),
        Param::options(M, "vmix/trans", "M/E · TRANSITION", &["mix", "wipe", "sting"]).read(API, "/trans/kind").write(API, r#"{"trans": $v}"#),
        Param::number(M, "vmix/rate", "M/E · RATE", 1.0, 999.0, "frames", 1.0).read(API, "/trans/rate").write(API, r#"{"rate": $v}"#),
        Param::number(M, "vmix/pattern", "M/E · WIPE PATTERN", 1.0, 201.0, "SMPTE", 1.0).read(API, "/trans/pattern").write(API, r#"{"pattern": $v}"#),
        Param::boolean(M, "vmix/reverse", "M/E · REVERSE").read(API, "/trans/reverse").write(API, r#"{"reverse": $v}"#),
        Param::boolean(M, "vmix/flip_flop", "M/E · FLIP FLOP").read(API, "/trans/flip_flop").write(API, r#"{"flip_flop": $v}"#),
        Param::boolean(M, "vmix/bkgd", "M/E · NEXT BKGD").read(API, "/trans/bkgd").write(API, r#"{"bkgd": $v}"#),
        // X735
        Param::boolean(M, "vmix/store", "PRESETS · STORE").read(API, "/store").write(API, r#"{"store": $v}"#),
        Param::number(M, "vmix/scene", "SCENE", 1.0, SCENES as f64, "", 1.0).read(API, "/scene").write(API, r#"{"scene": $v}"#),
        Param::action(M, "vmix/scene/recall", "SCENE · RECALL").write(API, r#"{"scene_recall": true}"#).on_air(),
        Param::action(M, "vmix/scene/store", "SCENE · STORE").write(API, r#"{"scene_store": true}"#),
        Param::boolean(M, "vmix/online", "VISION MIXER · FLOWXER ONLINE").read(API, "/online"),
    ];
    // X732
    for k in 1..=KEYERS {
        let p = |s: &str| format!("vmix/key/{k}/{s}");
        let l = |s: &str| format!("KEY {k} · {s}");
        let i = k - 1;
        v.push(Param::boolean(M, p("on"), l("ON")).read(API, format!("/keyers/{i}/on")).write(API, format!(r#"{{"key": {k}, "on": $v}}"#)).on_air());
        v.push(Param::boolean(M, p("tie"), l("TIE")).read(API, format!("/keyers/{i}/tie")).write(API, format!(r#"{{"key": {k}, "tie": $v}}"#)));
        v.push(Param::options(M, p("mode"), l("MODE"), &KEY_MODES).read(API, format!("/keyers/{i}/mode")).write(API, format!(r#"{{"key": {k}, "mode": $v}}"#)));
        v.push(Param::number(M, p("fill"), l("FILL"), 0.0, SOURCES as f64, "", 1.0).read(API, format!("/keyers/{i}/fill")).write(API, format!(r#"{{"key": {k}, "fill": $v}}"#)));
        v.push(Param::number(M, p("clip"), l("CLIP"), 0.0, 1.0, "", 0.01).read(API, format!("/keyers/{i}/clip")).write(API, format!(r#"{{"key": {k}, "clip": $v}}"#)));
        v.push(Param::number(M, p("gain"), l("GAIN"), 0.0, 1.0, "", 0.01).read(API, format!("/keyers/{i}/gain")).write(API, format!(r#"{{"key": {k}, "gain": $v}}"#)));
    }
    // X733
    for d in 1..=DSKS {
        let p = |s: &str| format!("vmix/dsk/{d}/{s}");
        let l = |s: &str| format!("DSK {d} · {s}");
        let i = d - 1;
        v.push(Param::boolean(M, p("on"), l("ON AIR")).read(API, format!("/dsks/{i}/on")));
        v.push(Param::action(M, p("cut"), l("CUT")).write(API, format!(r#"{{"dsk": {d}, "cut": true}}"#)).on_air());
        v.push(Param::action(M, p("auto"), l("AUTO")).write(API, format!(r#"{{"dsk": {d}, "auto": true}}"#)).on_air());
        v.push(Param::boolean(M, p("tie"), l("TIE")).read(API, format!("/dsks/{i}/tie")).write(API, format!(r#"{{"dsk": {d}, "tie": $v}}"#)));
        v.push(Param::number(M, p("rate"), l("RATE"), 1.0, 999.0, "frames", 1.0).read(API, format!("/dsks/{i}/rate")).write(API, format!(r#"{{"dsk": {d}, "rate": $v}}"#)));
        v.push(Param::number(M, p("fill"), l("FILL"), 0.0, SOURCES as f64, "", 1.0).read(API, format!("/dsks/{i}/fill")).write(API, format!(r#"{{"dsk": {d}, "fill": $v}}"#)));
    }
    // X734
    for a in 1..=AUXES {
        v.push(Param::number(M, format!("vmix/aux/{a}/source"), format!("AUX {a} · SOURCE"), 0.0, SOURCES as f64, "", 1.0)
            .read(API, format!("/auxes/{}/source", a - 1)).write(API, format!(r#"{{"aux": {a}, "source": $v}}"#)).on_air());
    }
    // X735
    for p in 1..=PRESETS {
        v.push(Param::action(M, format!("vmix/preset/{p}"), format!("ME PRESET {p}")).write(API, format!(r#"{{"preset": {p}}}"#)).on_air());
    }
    for m in 1..=MACROS {
        v.push(Param::action(M, format!("vmix/macro/{m}/play"), format!("MACRO {m} · PLAY")).write(API, format!(r#"{{"macro": {m}, "play": true}}"#)).on_air());
    }
    // X736
    for p in 1..=MEDIA {
        let i = p - 1;
        let name = if p <= 2 { format!("STILL {p}") } else { format!("CLIP {}", p - 2) };
        v.push(Param::boolean(M, format!("vmix/player/{p}/playing"), format!("{name} · PLAYING")).read(API, format!("/players/{i}/playing")));
        v.push(Param::action(M, format!("vmix/player/{p}/play"), format!("{name} · PLAY")).write(API, format!(r#"{{"player": {p}, "do": "play"}}"#)).on_air());
        v.push(Param::boolean(M, format!("vmix/player/{p}/loop"), format!("{name} · LOOP")).read(API, format!("/players/{i}/looped")).write(API, format!(r#"{{"player": {p}, "loop": $v}}"#)));
        v.push(Param::action(M, format!("vmix/player/{p}/cue"), format!("{name} · CUE")).write(API, format!(r#"{{"player": {p}, "do": "cue"}}"#)));
        v.push(Param::action(M, format!("vmix/player/{p}/stop"), format!("{name} · STOP")).write(API, format!(r#"{{"player": {p}, "do": "stop"}}"#)));
    }
    v.extend(follow_parameters());
    v
}

/// The AUDIO FOLLOW's parameters (X737, XTM.WBSps.ca#225 / #226): the module's keys and, for each GPI
/// (General Purpose Interface), its lamp, its detector pick, its knobs and its two cameras.
///
/// Why: "every setting an IS-12 parameter, every lamp an IS-07 tally". AUTO-FOLLOW cuts the programme, so it is
/// `on_air` (LOGIC needs ARM); the picks only say what a later cut takes.
fn follow_parameters() -> Vec<Param> {
    use crate::follow::{Detector, ATTACK_RANGE, GPIS, HOLD_OFF_RANGE, PTZ_PRESETS, RELEASE_RANGE, THRESHOLD_RANGE, WIDE_AFTER_RANGE};
    let sources = SOURCES as f64;
    let mut list = vec![
        Param::boolean(M, "vmix/follow/auto", "AUDIO FOLLOW · AUTO-FOLLOW").read(API, "/follow/auto_follow").write(API, r#"{"auto_follow": $v}"#).on_air(),
        Param::options(M, "vmix/follow/set", "AUDIO FOLLOW · CAMERA SET", &["A", "B"]).read(API, "/follow/set").write(API, r#"{"follow_set": $v}"#),
        Param::options(M, "vmix/follow/take", "AUDIO FOLLOW · TAKE", &["cut", "auto"]).read(API, "/follow/take").write(API, r#"{"follow_take": $v}"#),
        Param::number(M, "vmix/follow/wide", "AUDIO FOLLOW · WIDE", 0.0, sources, "", 1.0).read(API, "/follow/wide").write(API, r#"{"wide": $v}"#),
        Param::number(M, "vmix/follow/wide_after", "AUDIO FOLLOW · WIDE AFTER", WIDE_AFTER_RANGE.0, WIDE_AFTER_RANGE.1, "s", 0.5).read(API, "/follow/wide_after_s").write(API, r#"{"wide_after_s": $v}"#),
        Param::number(M, "vmix/follow/followed", "AUDIO FOLLOW · FOLLOWED GPI", 0.0, GPIS as f64, "", 1.0).read(API, "/follow/followed"),
    ];
    let words: Vec<String> = Detector::every().into_iter().map(Detector::word).collect();
    let word_list: Vec<&str> = words.iter().map(String::as_str).collect();
    for number in 1..=GPIS {
        let index = number - 1;
        let path = |setting: &str| format!("vmix/gpi/{number}/{setting}");
        let label = |setting: &str| format!("GPI {number} · {setting}");
        let read = |key: &str| format!("/follow/gpis/{index}/{key}");
        let write = |key: &str| format!(r#"{{"gpi": {number}, "{key}": $v}}"#);
        list.push(Param::boolean(M, path("on"), label("ON")).read(API, read("on")));
        list.push(Param::options(M, path("source"), label("SOURCE"), &word_list).read(API, read("source")).write(API, write("source")));
        list.push(Param::number(M, path("threshold"), label("THRESHOLD"), THRESHOLD_RANGE.0, THRESHOLD_RANGE.1, "dB", 1.0).read(API, read("threshold_db")).write(API, write("threshold_db")));
        list.push(Param::number(M, path("attack"), label("ATTACK"), ATTACK_RANGE.0, ATTACK_RANGE.1, "ms", 10.0).read(API, read("attack_ms")).write(API, write("attack_ms")));
        list.push(Param::number(M, path("release"), label("RELEASE"), RELEASE_RANGE.0, RELEASE_RANGE.1, "ms", 10.0).read(API, read("release_ms")).write(API, write("release_ms")));
        list.push(Param::number(M, path("hold_off"), label("HOLD-OFF"), HOLD_OFF_RANGE.0, HOLD_OFF_RANGE.1, "s", 0.1).read(API, read("hold_off_s")).write(API, write("hold_off_s")));
        list.push(Param::number(M, path("camera_a"), label("CAMERA SET A"), 0.0, sources, "", 1.0).read(API, read("camera_a")).write(API, write("camera_a")));
        list.push(Param::number(M, path("camera_b"), label("CAMERA SET B"), 0.0, sources, "", 1.0).read(API, read("camera_b")).write(API, write("camera_b")));
        list.push(Param::number(M, path("preset"), label("PTZ PRESET"), 0.0, PTZ_PRESETS as f64, "", 1.0).read(API, read("preset")).write(API, write("preset")));
    }
    list
}

#[cfg(test)]
mod tests {
    /// Every parameter's read pointer finds a value in GET; every path is unique.
    #[test]
    fn every_parameter_reads_a_value() {
        let st = crate::status();
        let ps = super::params();
        let mut seen = std::collections::HashSet::new();
        for p in &ps {
            assert!(seen.insert(p.path.clone()), "{} twice", p.path);
            if let Some((_, ptr)) = &p.get {
                assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            }
        }
        assert!(ps.len() > 80);
    }

    /// Each write template is JSON once the value goes in.
    #[test]
    fn every_write_is_json() {
        for p in super::params() {
            if let Some((_, b)) = &p.set {
                let t = b.replace("$v", "1");
                assert!(serde_json::from_str::<serde_json::Value>(&t).is_ok(), "{}: {t}", p.path);
            }
        }
    }
}
