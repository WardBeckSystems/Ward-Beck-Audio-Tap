// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The A/V PLAYER's plugin for the Tap host: /api/avplayer, the two outputs as devices, every control a parameter.
//!
//! Why a separate file: the connection to the host is one job. The host calls `plug`.

use crate::player::{player, DECK, LOOP};
use wbs_plugin::params::Parameter;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

const MODULE: &str = "avplayer";
const API: &str = "/api/avplayer";

/// The plugin. Why: the host finds the route and the devices through the trait.
struct PlayerPlugin;

impl Plugin for PlayerPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "avplayer"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let player = player();
        [DECK, LOOP]
            .into_iter()
            .map(|channel| wbs_plugin::Device {
                id: format!("player-{}", channel + 1),
                label: crate::output::LABELS[channel].into(),
                kind: "player".into(),
                on: player.channels[channel].on_air(),
                writes: vec![crate::output::engine_flow(channel), crate::output::PICTURE_FLOWS[channel].into(), crate::output::SOUND_FLOWS[channel].into()],
                endpoints: vec![API.into()],
                ..Default::default()
            })
            .collect()
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/avplayer").then(|| Ok(json_reply(&crate::api::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/avplayer").then(|| loads_object(body).and_then(|request| crate::api::post(&request)).map(|reply| json_reply(&reply)))
    }
}

/// The application, as it declares itself (`wbs_plugin::shape`).
static APPLICATION: wbs_plugin::shape::App = wbs_plugin::shape::App { name: "A/V PLAYER", model: "X794", domain: wbs_plugin::shape::Domain::Playout, flows: &["wbs-avplayer-"] };

/// The signal path of an engine flow: its origin is the file on air, or nothing while the player is stopped.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    let number: usize = flow.strip_prefix("wbs-avplayer-")?.parse().ok()?;
    (1..=2).contains(&number).then(|| hop_of(&player(), number))
}

/// The path of output `number` (from 1) of `player`. Why a separate function: a test reads it from a player of its own.
pub(crate) fn hop_of(player: &crate::player::Player, number: usize) -> wbs_plugin::path::Hop {
    let on_air = player.position(player.slots[number - 1].on_air).map(|position| player.references.shown(&player.items[position].file).to_string());
    wbs_plugin::path::Hop::new()
        .origin(on_air.map_or_else(|| format!("silence: player {number} is stopped"), |file| format!("media file: {file}")))
        .step("A/V PLAYER: the sound of the file on air, stereo 48 kHz, on the frames of its picture".to_string())
}

/// Registers the plugin and its parameters. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&PlayerPlugin);
    wbs_plugin::path::provide(hop);
    wbs_plugin::shape::declare(&APPLICATION);
    wbs_plugin::params::declare(parameters());
}

/// Gives every control as a parameter: `avplayer/play`, `avplayer/loop`, `avplayer/loop_player/play`.
pub fn parameters() -> Vec<Parameter> {
    let body = |key: &str, value: &str| format!(r#"{{"{key}": {value}}}"#);
    let mut parameters = Vec::new();
    for (key, label) in [("play", "PLAY"), ("next", "NEXT"), ("stop", "STOP")] {
        parameters.push(Parameter::action(MODULE, format!("{MODULE}/{key}"), format!("A/V PLAYER · {label}")).write(API, body(key, "true")).on_air());
    }
    parameters.push(Parameter::number(MODULE, format!("{MODULE}/cue_number"), "A/V PLAYER · CUE (ENTRY)", 0.0, 500.0, "", 1.0).read(API, "/deck/cued/number").write(API, body("cue_number", "$v")));
    for (key, label) in [("auto", "AUTO"), ("loop", "LOOP"), ("repeat", "REPEAT PLAYLIST"), ("match", "MATCH -23 LUFS")] {
        parameters.push(Parameter::boolean(MODULE, format!("{MODULE}/{key}"), format!("A/V PLAYER · {label}")).read(API, format!("/{key}")).write(API, body(key, "$v")));
    }
    let formats = crate::timeline::format_names();
    parameters.push(Parameter::options(MODULE, format!("{MODULE}/format"), "A/V PLAYER · FORMAT", &formats).read(API, "/format").write(API, body("format", "$v")));
    for (part, pointer, label) in [("", "deck", "A/V PLAYER"), ("loop_player/", "loop_player", "A/V LOOP PLAYER")] {
        parameters.push(Parameter::text(MODULE, format!("{MODULE}/{part}state"), format!("{label} · STATE")).read(API, format!("/{pointer}/state")));
        parameters.push(Parameter::text(MODULE, format!("{MODULE}/{part}name"), format!("{label} · ON AIR")).read(API, format!("/{pointer}/name")));
        parameters.push(Parameter::text(MODULE, format!("{MODULE}/{part}cued"), format!("{label} · CUED")).read(API, format!("/{pointer}/cued/name")));
        parameters.push(Parameter::number(MODULE, format!("{MODULE}/{part}remaining"), format!("{label} · REMAINING"), 0.0, crate::media::LONGEST_FILE_SECONDS, "s", 0.04).read(API, format!("/{pointer}/remaining")));
    }
    for (key, label) in [("loop_play", "PLAY"), ("loop_stop", "STOP")] {
        parameters.push(Parameter::action(MODULE, format!("{MODULE}/loop_player/{}", label.to_lowercase()), format!("A/V LOOP PLAYER · {label}")).write(API, body(key, "true")).on_air());
    }
    parameters
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every read pointer finds a value in a reply, and the route is in the catalogue.
    #[test]
    fn every_parameter_reads() {
        let reply = crate::api::status();
        for parameter in parameters() {
            if let Some((_, pointer)) = &parameter.get {
                assert!(reply.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
        }
        assert_eq!(PlayerPlugin.endpoints().iter().map(|endpoint| endpoint.path.as_str()).collect::<Vec<_>>(), ["/api/avplayer"]);
    }
}
