// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The VISION MIXER's settings in vmix.json, beside the Tap log.
//!
//! Why a separate file: the settings file is one job. lib.rs calls `load` once and `save` after each POST. Kept: the
//! link, the source names and ids, the auxiliary names and receivers, the transition, the keyers' set-up, the presets and
//! the macros, the AUDIO FOLLOW's settings (also in the STATEBASE, follow_thread.rs), the CHROMA KEYER (chroma.rs). Not kept: what is on air (FlowXer
//! keeps that; the readback brings it).

use crate::engine::{Bank, Keyer, Kind, Macro, Preset, Vmix, BOX_CENTRE, BOX_SIZE, KEYERS, LIVE, MIX_EFFECTS};
use crate::flowxer::Link;
use crate::follow::AudioFollow;
use serde_json::{json, Value};

/// The path of vmix.json. Why: every Tap setting file is in the folder of the log.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("vmix.json")
}

/// A keyer's set-up as JSON (not ON: that is on air).
fn key_json(keyer: &Keyer) -> Value {
    json!({"tie": keyer.tie, "mode": keyer.mode, "fill": keyer.fill, "clip": keyer.clip, "gain": keyer.gain, "rate": keyer.rate,
        "box_on": keyer.box_on, "box_x": keyer.box_horizontal, "box_y": keyer.box_vertical, "box_size": keyer.box_size, "fly": keyer.fly})
}
/// Reads a keyer's set-up.
fn key_from(keyer: &mut Keyer, saved: &Value) {
    keyer.tie = saved["tie"].as_bool().unwrap_or(false);
    keyer.mode = saved["mode"].as_u64().unwrap_or(0).min(2) as usize;
    keyer.fill = saved["fill"].as_u64().unwrap_or(0).min(crate::engine::SOURCES as u64) as usize;
    keyer.clip = saved["clip"].as_f64().unwrap_or(0.5).clamp(0.0, 1.0);
    keyer.gain = saved["gain"].as_f64().unwrap_or(0.5).clamp(0.0, 1.0);
    keyer.rate = saved["rate"].as_u64().unwrap_or(25).clamp(1, 999) as u32;
    keyer.box_on = saved["box_on"].as_bool().unwrap_or(false);
    keyer.box_horizontal = saved["box_x"].as_f64().unwrap_or(0.5).clamp(BOX_CENTRE.0, BOX_CENTRE.1);
    keyer.box_vertical = saved["box_y"].as_f64().unwrap_or(0.5).clamp(BOX_CENTRE.0, BOX_CENTRE.1);
    keyer.box_size = saved["box_size"].as_f64().unwrap_or(0.5).clamp(BOX_SIZE.0, BOX_SIZE.1);
    keyer.fly = saved["fly"].as_bool().unwrap_or(false);
}

/// Gives the settings as JSON (JavaScript Object Notation). Why: `save` writes it; the tests read it back.
pub fn to_json(mixer: &Vmix, link: &Link, follow: &AudioFollow) -> Value {
    // the delegated M/E also at the top level, as a file from before the four M/Es holds its one
    let mut saved = bank_json(&mixer.bank(mixer.mix_effect));
    saved["mix_effects"] = (0..MIX_EFFECTS).map(|index| bank_json(&mixer.bank(index))).collect();
    let rest = json!({
        "link": {"base": link.base, "token": link.token, "enabled": link.enabled},
        "panel": mixer.panel, "fps": mixer.fps,
        "sources": mixer.sources.iter().map(|source| json!({"id": source.id, "name": source.name, "sender": source.sender})).collect::<Vec<_>>(),
        "auxes": mixer.auxes.iter().map(|auxiliary| json!({"name": auxiliary.name, "receiver": auxiliary.receiver, "source": auxiliary.source})).collect::<Vec<_>>(),
        "macros": mixer.macros.iter().map(|recorded| recorded.steps.iter().map(|(waited, body)| json!([waited, body])).collect::<Vec<_>>()).collect::<Vec<_>>(),
        "follow": follow.settings_json(),
        "video_follow": mixer.video_follow.json(),
        "chroma": mixer.chroma.json(),
    });
    if let (Some(saved), Value::Object(rest)) = (saved.as_object_mut(), rest) {
        saved.extend(rest);
    }
    saved
}

/// Gives what one M/E keeps.
fn bank_json(bank: &Bank) -> Value {
    json!({
        "trans": {"kind": bank.trans.kind.name(), "rate": bank.trans.rate, "pattern": bank.trans.pattern, "reverse": bank.trans.reverse, "flip_flop": bank.trans.flip_flop, "bkgd": bank.trans.bkgd},
        "keyers": bank.keyers.iter().map(key_json).collect::<Vec<_>>(),
        "dsks": bank.dsks.iter().map(key_json).collect::<Vec<_>>(),
        "presets": bank.presets.iter().map(|preset| preset.as_ref().map_or(Value::Null, |preset| json!({"pgm": preset.program_source, "pvw": preset.preview_source, "kind": preset.kind.name(), "rate": preset.rate, "keys": preset.keys,
            "chroma": preset.chroma.as_ref().map(|keyers| keyers.iter().enumerate().map(|(index, keyer)| keyer.json(index + 1)).collect::<Vec<_>>())}))).collect::<Vec<_>>(),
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

/// Gives a saved source number, or `default` for one that the mixer does not have. Why: a recall of the preset uses the
/// number as a place in the list of the sources.
fn source_of(saved: &Value, default: usize) -> usize {
    saved.as_u64().and_then(|number| usize::try_from(number).ok()).filter(|number| *number <= crate::engine::SOURCES).unwrap_or(default)
}

/// Reads what one M/E keeps into the delegated M/E.
fn bank_from(mixer: &mut Vmix, value: &Value) {
    let transition = &value["trans"];
    mixer.trans.kind = transition["kind"].as_str().and_then(Kind::parse).unwrap_or(Kind::Mix);
    mixer.trans.rate = transition["rate"].as_u64().unwrap_or(25).clamp(1, 999) as u32;
    mixer.trans.pattern = transition["pattern"].as_u64().map(|code| code as u16).filter(|code| crate::engine::PATTERNS.iter().any(|pattern| pattern.0 == *code)).unwrap_or(1);
    mixer.trans.reverse = transition["reverse"].as_bool().unwrap_or(false);
    mixer.trans.flip_flop = transition["flip_flop"].as_bool().unwrap_or(false);
    mixer.trans.bkgd = transition["bkgd"].as_bool().unwrap_or(true);
    for (keyer, stored) in mixer.keyers.iter_mut().zip(value["keyers"].as_array().into_iter().flatten()) { key_from(keyer, stored); }
    for (keyer, stored) in mixer.dsks.iter_mut().zip(value["dsks"].as_array().into_iter().flatten()) { key_from(keyer, stored); }
    for (preset, stored) in mixer.presets.iter_mut().zip(value["presets"].as_array().into_iter().flatten()) {
        if stored.is_object() {
            let mut keys = [false; KEYERS];
            for (keyer, on) in keys.iter_mut().zip(stored["keys"].as_array().into_iter().flatten()) { *keyer = on.as_bool().unwrap_or(false); }
            let chroma = stored["chroma"].as_array().map(|saved| {
                let mut keyers = crate::chroma::Chroma::default().keyers;
                for (keyer, saved) in keyers.iter_mut().zip(saved) { keyer.restore(saved); }
                keyers
            });
            *preset = Some(Preset {
                program_source: source_of(&stored["pgm"], 1), preview_source: source_of(&stored["pvw"], 2),
                kind: stored["kind"].as_str().and_then(Kind::parse).unwrap_or(Kind::Mix), rate: stored["rate"].as_u64().unwrap_or(25).clamp(1, 999) as u32, keys, chroma,
            });
        }
    }
}

/// Reads the settings from JSON over the defaults; anything missing or wrong keeps its default.
pub fn from_json(value: &Value) -> (Vmix, Link, AudioFollow) {
    let mut mixer = Vmix::default();
    let mut link = Link::default();
    if let Some(base) = value["link"]["base"].as_str().filter(|base| base.starts_with("http://")) {
        link.base = base.into();
    }
    link.token = value["link"]["token"].as_str().unwrap_or("").into();
    link.enabled = value["link"]["enabled"].as_bool().unwrap_or(true);
    if let Some(number) = value["panel"].as_str().and_then(|panel| panel.strip_prefix("me-")).and_then(|number| number.parse::<usize>().ok()) {
        mixer.delegate(number.clamp(1, MIX_EFFECTS) - 1);
    }
    mixer.fps = value["fps"].as_u64().filter(|rate| (1..=120).contains(rate)).unwrap_or(50) as u32;
    let saved = value["sources"].as_array().map(Vec::as_slice).unwrap_or_default();
    // a file written with the earlier default identifiers, which FlowXer does not know: those take today's defaults
    let earlier_defaults = saved.iter().enumerate().any(|(position, one)| {
        let identifier = one["id"].as_str().unwrap_or("");
        identifier.starts_with("in-") && identifier == earlier_identifier(position + 1) || identifier.starts_with("still-")
    });
    for (position, (source, stored)) in mixer.sources.iter_mut().zip(saved).enumerate() {
        if let Some(identifier) = stored["id"].as_str() {
            if !(earlier_defaults && identifier == earlier_identifier(position + 1)) {
                source.id = identifier.into();
            }
        }
        if let Some(text) = stored["name"].as_str() { source.name = text.into(); }
        if let Some(text) = stored["sender"].as_str() { source.sender = text.into(); }
    }
    for (auxiliary, stored) in mixer.auxes.iter_mut().zip(value["auxes"].as_array().into_iter().flatten()) {
        if let Some(text) = stored["name"].as_str() { auxiliary.name = text.into(); }
        if let Some(text) = stored["receiver"].as_str() { auxiliary.receiver = text.into(); }
        auxiliary.source = stored["source"].as_u64().unwrap_or(0).min(crate::engine::SOURCES as u64) as usize;
    }
    bank_from(&mut mixer, value);
    // then each M/E (the delegated one among them, the same as above)
    let panel_at = mixer.mix_effect;
    for (index, stored) in value["mix_effects"].as_array().into_iter().flatten().take(MIX_EFFECTS).enumerate() {
        mixer.delegate(index);
        bank_from(&mut mixer, stored);
    }
    mixer.delegate(panel_at);
    for (recorded, stored) in mixer.macros.iter_mut().zip(value["macros"].as_array().into_iter().flatten()) {
        *recorded = Macro { steps: stored.as_array().into_iter().flatten().filter_map(|step| Some((step[0].as_u64()?, step[1].clone()))).filter(|(_, body)| body.is_object()).collect() };
    }
    mixer.video_follow = crate::video_follow::Table::from_json(&value["video_follow"]);
    mixer.chroma = crate::chroma::Chroma::from_json(&value["chroma"]);
    (mixer, link, AudioFollow::from_settings(&value["follow"]))
}

/// Reads vmix.json (missing or bad: the defaults). Why: the settings stay after a restart.
pub fn load() -> (Vmix, Link, AudioFollow) {
    // a file of an earlier version has the default file mode: write it again for its owner only
    if let Ok(contents) = std::fs::read_to_string(path()) {
        let _ = wbs_common::guard::write_private(&path(), &contents);
    }
    let saved = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or(Value::Null);
    from_json(&saved)
}

/// Writes vmix.json; an error is ignored. Why: after each POST.
pub fn save(mixer: &Vmix, link: &Link, follow: &AudioFollow) {
    // the file holds the FlowXer token: only its owner can read it
    let _ = wbs_common::guard::write_private(&path(), &to_json(mixer, link, follow).to_string());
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

    /// A preset of a damaged file, with sources that are not there, is recalled without a panic.
    #[test]
    fn a_preset_with_a_source_that_is_not_there() {
        let saved = json!({"presets": [{"pgm": 999, "pvw": u64::MAX, "rate": 0}]});
        let mut mixer = crate::engine::Vmix::default();
        super::bank_from(&mut mixer, &saved);
        let preset = mixer.presets[0].clone().unwrap();
        assert_eq!((preset.program_source, preset.preview_source, preset.rate), (1, 2, 1));
        mixer.apply(json!({"preset": 1}).as_object().unwrap()).unwrap();
        mixer.shares();
    }

    /// What is saved comes back the same.
    #[test]
    fn round_trip() {
        let mut mixer = crate::engine::Vmix::default();
        mixer.apply(json!({"source": 3, "name": "jib", "id": "cam-jib"}).as_object().unwrap()).unwrap();
        mixer.apply(json!({"chroma": {"key": 2, "on": true, "hue": 230}}).as_object().unwrap()).unwrap();
        mixer.apply(json!({"store": true, "preset": 4}).as_object().unwrap()).unwrap();
        mixer.apply(json!({"trans": "wipe", "pattern": 201, "key": 2, "tie": true, "fill": 19}).as_object().unwrap()).unwrap();
        mixer.apply(json!({"video_follow": {"source": 40, "channel": 12, "delay_ms": 80}}).as_object().unwrap()).unwrap();
        mixer.macros[1].steps.push((120, json!({"cut": true})));
        let link = crate::flowxer::Link { base: "http://10.0.0.5:9610/api/v1".into(), token: "x".into(), enabled: false };
        let mut follow = crate::follow::AudioFollow::default();
        follow.apply(json!({"gpi": 2, "source": "presence-5", "camera_b": 3}).as_object().unwrap()).unwrap();
        let (back, kept_link, kept_follow) = super::from_json(&super::to_json(&mixer, &link, &follow));
        assert_eq!(kept_follow.gpis, follow.gpis);
        assert_eq!(kept_link, link);
        assert_eq!(back.sources[2].name, "JIB");
        assert_eq!(back.presets[3], mixer.presets[3]);
        assert_eq!((back.trans.pattern, back.keyers[1].tie, back.keyers[1].fill), (201, true, 19));
        assert_eq!(back.macros[1], mixer.macros[1]);
        assert_eq!(back.video_follow, mixer.video_follow);
        assert_eq!(back.chroma, mixer.chroma);
    }
}
