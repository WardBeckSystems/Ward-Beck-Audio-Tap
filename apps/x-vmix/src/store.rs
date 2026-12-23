// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The VISION MIXER's settings in vmix.json, beside the Tap log.
//!
//! Why a separate file: the settings file is one job. lib.rs calls `load` once and `save` after each POST. Kept: the
//! link, the source names and ids, the aux names and receivers, the transition, the keyers' set-up, the presets and
//! the macros, the AUDIO FOLLOW's settings (also in the STATEBASE, follow_thread.rs). Not kept: what is on air (FlowXer
//! keeps that; the readback brings it).

use crate::engine::{Keyer, Kind, Macro, Preset, Vmix, KEYERS, LIVE};
use crate::flowxer::Link;
use crate::follow::AudioFollow;
use serde_json::{json, Value};

/// The path of vmix.json. Why: every Tap setting file is in the folder of the log.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("vmix.json")
}

/// A keyer's set-up as JSON (not ON: that is on air).
fn key_json(k: &Keyer) -> Value {
    json!({"tie": k.tie, "mode": k.mode, "fill": k.fill, "clip": k.clip, "gain": k.gain, "rate": k.rate})
}
/// Reads a keyer's set-up.
fn key_from(k: &mut Keyer, v: &Value) {
    k.tie = v["tie"].as_bool().unwrap_or(false);
    k.mode = v["mode"].as_u64().unwrap_or(0).min(2) as usize;
    k.fill = v["fill"].as_u64().unwrap_or(0).min(crate::engine::SOURCES as u64) as usize;
    k.clip = v["clip"].as_f64().unwrap_or(0.5).clamp(0.0, 1.0);
    k.gain = v["gain"].as_f64().unwrap_or(0.5).clamp(0.0, 1.0);
    k.rate = v["rate"].as_u64().unwrap_or(25).clamp(1, 999) as u32;
}

/// Gives the settings as JSON. Why: `save` writes it; the tests read it back.
pub fn to_json(m: &Vmix, link: &Link, follow: &AudioFollow) -> Value {
    json!({
        "link": {"base": link.base, "token": link.token, "enabled": link.enabled},
        "panel": m.panel, "fps": m.fps,
        "sources": m.sources.iter().map(|s| json!({"id": s.id, "name": s.name, "sender": s.sender})).collect::<Vec<_>>(),
        "auxes": m.auxes.iter().map(|a| json!({"name": a.name, "receiver": a.receiver, "source": a.source})).collect::<Vec<_>>(),
        "trans": {"kind": m.trans.kind.name(), "rate": m.trans.rate, "pattern": m.trans.pattern, "reverse": m.trans.reverse, "flip_flop": m.trans.flip_flop, "bkgd": m.trans.bkgd},
        "keyers": m.keyers.iter().map(key_json).collect::<Vec<_>>(),
        "dsks": m.dsks.iter().map(key_json).collect::<Vec<_>>(),
        "presets": m.presets.iter().map(|p| p.as_ref().map_or(Value::Null, |p| json!({"pgm": p.pgm, "pvw": p.pvw, "kind": p.kind.name(), "rate": p.rate, "keys": p.keys}))).collect::<Vec<_>>(),
        "macros": m.macros.iter().map(|mc| mc.steps.iter().map(|(t, b)| json!([t, b])).collect::<Vec<_>>()).collect::<Vec<_>>(),
        "follow": follow.settings_json(),
    })
}

/// The identifier a source started with before the FlowXer names (`in-<n>`, `still-<n>`, `clip-<n>`). Why: a saved
/// vmix.json may still hold them.
fn earlier_identifier(number: usize) -> String {
    match number {
        number if number <= LIVE => format!("in-{number}"),
        number if number <= LIVE + 2 => format!("still-{}", number - LIVE),
        number => format!("clip-{}", number - LIVE - 2),
    }
}

/// Reads the settings from JSON over the defaults; anything missing or wrong keeps its default.
pub fn from_json(v: &Value) -> (Vmix, Link, AudioFollow) {
    let mut m = Vmix::default();
    let mut link = Link::default();
    if let Some(b) = v["link"]["base"].as_str().filter(|b| b.starts_with("http://")) {
        link.base = b.into();
    }
    link.token = v["link"]["token"].as_str().unwrap_or("").into();
    link.enabled = v["link"]["enabled"].as_bool().unwrap_or(true);
    if let Some(p) = v["panel"].as_str().filter(|p| p.starts_with("me-")) {
        m.panel = p.into();
    }
    m.fps = v["fps"].as_u64().filter(|f| (1..=120).contains(f)).unwrap_or(50) as u32;
    let saved = v["sources"].as_array().map(Vec::as_slice).unwrap_or_default();
    // a file written with the earlier default identifiers, which FlowXer does not know: those take today's defaults
    let earlier_defaults = saved.iter().enumerate().any(|(position, one)| {
        let identifier = one["id"].as_str().unwrap_or("");
        identifier.starts_with("in-") && identifier == earlier_identifier(position + 1) || identifier.starts_with("still-")
    });
    for (position, (s, j)) in m.sources.iter_mut().zip(saved).enumerate() {
        if let Some(identifier) = j["id"].as_str() {
            if !(earlier_defaults && identifier == earlier_identifier(position + 1)) {
                s.id = identifier.into();
            }
        }
        if let Some(x) = j["name"].as_str() { s.name = x.into(); }
        if let Some(x) = j["sender"].as_str() { s.sender = x.into(); }
    }
    for (a, j) in m.auxes.iter_mut().zip(v["auxes"].as_array().into_iter().flatten()) {
        if let Some(x) = j["name"].as_str() { a.name = x.into(); }
        if let Some(x) = j["receiver"].as_str() { a.receiver = x.into(); }
        a.source = j["source"].as_u64().unwrap_or(0).min(crate::engine::SOURCES as u64) as usize;
    }
    let t = &v["trans"];
    m.trans.kind = t["kind"].as_str().and_then(Kind::parse).unwrap_or(Kind::Mix);
    m.trans.rate = t["rate"].as_u64().unwrap_or(25).clamp(1, 999) as u32;
    m.trans.pattern = t["pattern"].as_u64().map(|p| p as u16).filter(|p| crate::engine::PATTERNS.iter().any(|x| x.0 == *p)).unwrap_or(1);
    m.trans.reverse = t["reverse"].as_bool().unwrap_or(false);
    m.trans.flip_flop = t["flip_flop"].as_bool().unwrap_or(false);
    m.trans.bkgd = t["bkgd"].as_bool().unwrap_or(true);
    for (k, j) in m.keyers.iter_mut().zip(v["keyers"].as_array().into_iter().flatten()) { key_from(k, j); }
    for (k, j) in m.dsks.iter_mut().zip(v["dsks"].as_array().into_iter().flatten()) { key_from(k, j); }
    for (p, j) in m.presets.iter_mut().zip(v["presets"].as_array().into_iter().flatten()) {
        if j.is_object() {
            let mut keys = [false; KEYERS];
            for (k, b) in keys.iter_mut().zip(j["keys"].as_array().into_iter().flatten()) { *k = b.as_bool().unwrap_or(false); }
            *p = Some(Preset {
                pgm: j["pgm"].as_u64().unwrap_or(1) as usize, pvw: j["pvw"].as_u64().unwrap_or(2) as usize,
                kind: j["kind"].as_str().and_then(Kind::parse).unwrap_or(Kind::Mix), rate: j["rate"].as_u64().unwrap_or(25) as u32, keys,
            });
        }
    }
    for (mc, j) in m.macros.iter_mut().zip(v["macros"].as_array().into_iter().flatten()) {
        *mc = Macro { steps: j.as_array().into_iter().flatten().filter_map(|s| Some((s[0].as_u64()?, s[1].clone()))).filter(|(_, b)| b.is_object()).collect() };
    }
    (m, link, AudioFollow::from_settings(&v["follow"]))
}

/// Reads vmix.json (missing or bad: the defaults). Why: the settings stay after a restart.
pub fn load() -> (Vmix, Link, AudioFollow) {
    let v = std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null);
    from_json(&v)
}

/// Writes vmix.json; an error is ignored. Why: after each POST.
pub fn save(m: &Vmix, link: &Link, follow: &AudioFollow) {
    let _ = std::fs::write(path(), to_json(m, link, follow).to_string());
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    /// A vmix.json with the earlier default identifiers takes FlowXer's; a name someone set stays.
    #[test]
    fn earlier_identifiers_become_flowxer_identifiers() {
        let mut sources: Vec<serde_json::Value> = (1..=28).map(|number| json!({"id": super::earlier_identifier(number)})).collect();
        sources[2] = json!({"id": "cam-jib"});
        let (mixer, ..) = super::from_json(&json!({"sources": sources}));
        let identifier = |number: usize| mixer.sources[number - 1].id.clone();
        assert_eq!([identifier(1), identifier(3), identifier(25), identifier(27), identifier(28)], ["cam-1", "cam-jib", "clip-1", "clip-3", "clip-4"]);
    }

    /// What is saved comes back the same.
    #[test]
    fn round_trip() {
        let mut m = crate::engine::Vmix::default();
        m.apply(json!({"source": 3, "name": "jib", "id": "cam-jib"}).as_object().unwrap()).unwrap();
        m.apply(json!({"store": true, "preset": 4}).as_object().unwrap()).unwrap();
        m.apply(json!({"trans": "wipe", "pattern": 201, "key": 2, "tie": true, "fill": 19}).as_object().unwrap()).unwrap();
        m.macros[1].steps.push((120, json!({"cut": true})));
        let link = crate::flowxer::Link { base: "http://10.0.0.5:9610/api/v1".into(), token: "x".into(), enabled: false };
        let mut follow = crate::follow::AudioFollow::default();
        follow.apply(json!({"gpi": 2, "source": "presence-5", "camera_b": 3}).as_object().unwrap()).unwrap();
        let (b, l, kept_follow) = super::from_json(&super::to_json(&m, &link, &follow));
        assert_eq!(kept_follow.gpis, follow.gpis);
        assert_eq!(l, link);
        assert_eq!(b.sources[2].name, "JIB");
        assert_eq!(b.presets[3], m.presets[3]);
        assert_eq!((b.trans.pattern, b.keyers[1].tie, b.keyers[1].fill), (201, true, 19));
        assert_eq!(b.macros[1], m.macros[1]);
    }
}
