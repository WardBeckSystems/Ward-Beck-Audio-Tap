// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What a snapshot holds, and the part of the console that each setting belongs to (XTM (Ward-Beck XTM console) #253).
//!
//! Why a separate file: a recall scope and a recall safe both speak of parts of the console. This file is the one
//! place that says which parameter of the registry is in which part, and which is never in a snapshot.
//!
//! A snapshot holds only the audio console's own modules (`MODULES`). It never holds:
//! - momentary keys (solo, PFL (pre-fader listen), AFL (after-fader listen), push, talk), which a console does not store,
//!   and each parameter that its module declares as momentary (the REHEARSE of an AutoFader, XTM #446),
//! - the console's listen settings (the mode of SOLO, the place of PFL), which belong to the room and not to a scene,
//! - any parameter that its module marked `without_undo`: what is not in the change log is of the moment,
//! - names,
//! - the A / B letter of an equaliser as a value (`pair`): a snapshot keeps both settings and the letter together, in
//!   its `pairs` (recall.rs), so that one write sets them with no click,
//! - test noise, a whole matrix preset key and the bank-wide `all_*` keys, which would overwrite the single settings,
//! - the announcement settings of the transmitters (NMOS (Networked Media Open Specifications), RAVENNA (RAVENNA audio-over-IP technology), SAP (Session Announcement Protocol)).

use wbs_plugin::params::{Kind, Parameter};

/// The parts of the console, as a recall scope or a recall safe names them.
pub const PARTS: [&str; 6] = ["faders", "mutes", "routes", "eq", "buses", "monitor"];

/// The modules whose settings are in a snapshot.
pub const MODULES: [&str; 10] = ["faders", "a566", "premix", "pods", "matrix", "racks", "stage", "cinema", "headphones", "dist"];

/// The last path words that are never in a snapshot. `replay` and `replay_set`: a recall must never put strips on the
/// playback of the recorder, bring them back to their microphones, or change the set (XTM #430).
const NEVER: [&str; 17] = ["replay", "replay_set", "solo", "pfl", "afl", "listen_clear", "solo_in_place", "pfl_point", "push", "talk", "name", "preset", "noise", "noise_level", "ravenna", "sap", "pair"];

/// Tells if the last path word assigns a signal (an input pick, a bus assignment). Why: it is a route.
fn is_route_word(word: &str) -> bool {
    // `input_pick`, `trims_linked` and `fall_back`: which of the two inputs of a strip is heard (XTM #429).
    matches!(word, "input" | "pick" | "source" | "ext" | "src" | "a" | "b" | "in1" | "in2" | "pre" | "input_pick" | "trims_linked" | "fall_back")
        || word.strip_prefix('m').is_some_and(|number| !number.is_empty() && number.chars().all(|character| character.is_ascii_digit()))
}

/// Tells if a number parameter is a fader, which a fade can move: a level in decibels. Why: only faders move over a
/// fade time; a switch, a route, an equaliser or a knob (the headphone level) changes at once.
pub fn fades(parameter: &Parameter) -> bool {
    matches!(parameter.kind, Kind::Number { unit: "dB", .. }) && is_level_word(parameter.path.rsplit('/').next().unwrap_or(""))
}

/// Tells if the last path word names a level. Why: a level belongs to the faders part, whatever its unit.
fn is_level_word(word: &str) -> bool {
    matches!(word, "level" | "fader" | "fader1" | "fader2")
}

/// Tells if a parameter of the monitor (`headphones/<second>/…/<last>`) stays out of each snapshot: the control room
/// (which loudspeakers play, their level and trims), the HEAR pre-selects and the listening checks (XTM (Ward-Beck XTM
/// console) #436), and SOLO ASSIGN (XTM #452: which modules obey a solo is the room's). Why: a recall must never change
/// the loudspeakers, what the operator hears, or leave a check on.
fn leaves_out_of_monitor(second: &str, last: &str) -> bool {
    second == "control_room" || matches!(last, "preselect" | "cut_left" | "cut_right" | "invert_right" | "solo_assign" | "solo_in")
}

/// Gives the part of the console that `parameter` belongs to, or None when no snapshot holds it.
pub fn part_of(parameter: &Parameter) -> Option<&'static str> {
    // A key that is on only while somebody holds it (`momentary`) is never stored, whatever its name.
    if !MODULES.contains(&parameter.module) || parameter.kind == Kind::Action || parameter.momentary || parameter.set.is_none() || parameter.get.is_none() || parameter.without_undo {
        return None;
    }
    let words: Vec<&str> = parameter.path.split('/').collect();
    let last = *words.last()?;
    if NEVER.contains(&last) || last.starts_with("all_") || (parameter.module == "dist" && last == "nmos") {
        return None;
    }
    let second = words.get(1).copied().unwrap_or("");
    if parameter.module == "headphones" && leaves_out_of_monitor(second, last) {
        return None;
    }
    // A bus assignment: `faders/3/sub/2`, `a566/1/2/bus/3`.
    let assigns = words.len() > 2 && matches!(words[words.len() - 2], "sub" | "bus") && last.chars().all(|character| character.is_ascii_digit());
    Some(match parameter.module {
        "headphones" => "monitor",
        "racks" => "eq",
        "dist" if last == "on" => "routes",
        "matrix" if matches!(last, "on" | "channels") || second == "in" => "routes",
        _ if assigns || is_route_word(last) => "routes",
        _ if matches!(last, "filt" | "comp" | "ins") => "eq",
        // The bus masters: the sub groups, the auxiliary masters, the pre-mix masters.
        "faders" if matches!(second, "group" | "aux" | "master") => "buses",
        "a566" if words.contains(&"bus") => "buses",
        "premix" if second == "master" => "buses",
        _ => match parameter.kind {
            Kind::Bool => "mutes",
            Kind::Number { .. } if is_level_word(last) || matches!(last, "pan" | "sens" | "weight") => "faders",
            _ => "eq",
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a settable number or boolean parameter for a test.
    fn parameter(module: &'static str, path: &str, boolean: bool) -> Parameter {
        let made = if boolean { Parameter::boolean(module, path, path) } else { Parameter::number(module, path, path, -80.0, 10.0, "dB", 0.1) };
        made.read("/api/x", "/x").write("/api/x", r#"{"x": $v}"#)
    }

    #[test]
    fn each_setting_has_its_part() {
        let part = |module, path, boolean| part_of(&parameter(module, path, boolean));
        assert_eq!(part("faders", "faders/1/level", false), Some("faders"));
        assert_eq!(part("faders", "faders/1/pan", false), Some("faders"));
        assert_eq!(part("faders", "faders/1/aux/2/level", false), Some("faders"));
        assert_eq!(part("faders", "faders/1/on", true), Some("mutes"));
        assert_eq!(part("faders", "faders/1/m1", true), Some("routes"));
        assert_eq!(part("faders", "faders/1/sub/3", true), Some("routes"));
        assert_eq!(part("faders", "faders/1/comp", false), Some("eq"));
        assert_eq!(part("faders", "faders/group/1/level", false), Some("buses"));
        assert_eq!(part("faders", "faders/aux/1/on", true), Some("buses"));
        // The rule of an auxiliary master for its sends before the fader (XTM #433): an option list, with the bus masters.
        let rule = Parameter::options("faders", "faders/aux/3/pre_rule", "M479 AUX 3 · PRE RULE", &["channel_on", "cut_when_closed", "cut_when_open"]).read("/api/x", "/x").write("/api/x", r#"{"x": $v}"#);
        assert_eq!(part_of(&rule), Some("buses"));
        assert!(!fades(&rule), "a rule changes at once");
        // The two inputs of a strip (XTM #429): the sources, the pick and its switches are routes, the trim is a fader
        // setting, and what is read only (the input in use, the tallies) is in no snapshot.
        let text = |path: &str| Parameter::text("faders", path, path).read("/api/x", "/x").write("/api/x", r#"{"x": $v}"#);
        assert_eq!(part_of(&text("faders/3/second/input")), Some("routes"));
        assert_eq!(part_of(&Parameter::options("faders", "faders/3/input_pick", "PICK", &["1", "2"]).read("/api/x", "/x").write("/api/x", r#"{"x": $v}"#)), Some("routes"));
        assert_eq!((part("faders", "faders/3/trims_linked", true), part("faders", "faders/3/fall_back", true)), (Some("routes"), Some("routes")));
        assert_eq!(part("faders", "faders/3/second/sens", false), Some("faders"));
        assert_eq!(part_of(&Parameter::options("faders", "faders/3/input_in_use", "IN USE", &["1", "2"]).read("/api/x", "/x")), None);
        assert_eq!(part_of(&Parameter::boolean("faders", "faders/3/second/on_air", "ON AIR").read("/api/x", "/x")), None);
        assert_eq!(part("matrix", "matrix/1/2/on", true), Some("routes"));
        assert_eq!(part("matrix", "matrix/1/2/level", false), Some("faders"));
        assert_eq!(part("headphones", "headphones/level", false), Some("monitor"));
        // The DIM DEPTH of Cue/HP is recalled with the monitor part, at once: it is no fader (XTM #437).
        assert_eq!(part("headphones", "headphones/dim_depth", false), Some("monitor"));
        assert!(!fades(&parameter("headphones", "headphones/dim_depth", false)));
        assert_eq!(part("racks", "racks/m425/lf_gain_db", false), Some("eq"));
    }

    #[test]
    fn momentary_keys_names_and_other_modules_are_in_no_snapshot() {
        let part = |module, path, boolean| part_of(&parameter(module, path, boolean));
        // SOLO CLEAR is a command: a snapshot must not store it as a mute, and REWINDLE must not list it.
        // The control room, the HEAR pre-selects and the checks are in no snapshot (XTM #436); MONO stays, as before.
        for path in ["headphones/control_room/loudspeaker", "headphones/control_room/level", "headphones/control_room/trim_a", "headphones/control_room/mute", "headphones/preselect", "headphones/cut_left", "headphones/cut_right", "headphones/invert_right"] {
            assert_eq!(part("headphones", path, true), None, "{path}");
        }
        assert_eq!((part("headphones", "headphones/solo_assign", false), part("headphones", "headphones/solo_in", true)), (None, None));
        assert_eq!(part("headphones", "headphones/mono", true), Some("monitor"));
        assert_eq!(part("faders", "faders/listen_clear", true), None);
        assert_eq!(part("faders", "faders/1/solo", true), None);
        assert_eq!(part("faders", "faders/1/push", true), None);
        assert_eq!((part("faders", "faders/1/pfl", true), part("faders", "faders/1/afl", true)), (None, None));
        // The mode of SOLO and the place of PFL are the room's: a recall must not turn solo in place on.
        assert_eq!((part("faders", "faders/solo_in_place", true), part("faders", "faders/pfl_point", false)), (None, None));
        // REPLAY: the switch, the set and the read-only playback of a strip are in no snapshot (XTM #430).
        assert_eq!((part("faders", "faders/replay", true), part("faders", "faders/5/replay_set", true)), (None, None));
        assert_eq!(part_of(&Parameter::boolean("faders", "faders/5/replay", "ON PLAYBACK").read("/api/faders", "/channels/4/replay")), None);
        // A parameter marked `without_undo` is of the moment, whatever its name.
        assert_eq!(part_of(&parameter("faders", "faders/1/on", true).without_undo()), None);
        assert_eq!(part("racks", "racks/m1/all_mute", true), None);
        // The A / B letter of an equaliser is in the snapshot's `pairs`, not a value of its own (XTM #445).
        assert_eq!(part("racks", "racks/m462b-11/pair", true), None);
        assert_eq!(part("coms", "coms/line/1/level", false), None);
        assert_eq!(part_of(&Parameter::boolean("faders", "faders/1/on", "ON")), None, "a value that cannot be set");
        // A key that its module declares as momentary: the REHEARSE of an AutoFader is in no snapshot, its DUCK is.
        assert_eq!(part_of(&parameter("pods", "pods/1/rehearse", true).momentary()), None);
        assert_eq!((part("pods", "pods/1/rehearse", true), part("pods", "pods/1/duck", true)), (Some("mutes"), Some("mutes")), "without the mark it would be stored");
    }
}
