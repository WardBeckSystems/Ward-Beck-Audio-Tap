// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the players of recordings to the Tap host: /api/recording-player.

use crate::request::{act, Failure};
use crate::{bank, COMPARE_FLOW, FLOW, PLAYERS};
use serde_json::json;
use wbs_plugin::path::Hop;
use wbs_plugin::reply::{json_error, Reply};
use wbs_plugin::{json_reply, Plugin, RouteResult};
use wbs_recording_player::Refused;

/// The players as a host plugin. Why: the host registers one value for each plugin.
struct RecordingPlayerPlugin;

/// Gives the state, with the names of the flows.
fn status() -> Reply {
    let mut status = json!(bank().status());
    for (number, player) in status["players"].as_array_mut().into_iter().flatten().enumerate() {
        player["flow"] = json!(format!("{FLOW}{}", number + 1));
        player["loudness_warning"] = json!(crate::loudness::warning(player["match"]["loudness"].as_f64()));
    }
    status["compare_flow"] = json!(COMPARE_FLOW);
    json_reply(&status)
}

fn post(body: &str) -> Reply {
    match act(bank(), body) {
        Ok(()) => status(),
        Err(Failure::Wrong(reason)) => json_error(400, &reason),
        Err(Failure::Refused(Refused::NotFound(reason))) => json_error(404, &reason),
        Err(Failure::Refused(Refused::NotPossible(reason))) => json_error(409, &reason),
    }
}

impl Plugin for RecordingPlayerPlugin {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "recording-player"
    }

    /// Starts the players, when the MXL (Media eXchange Layer) engine is up. A dry run (the tests of the host) has none.
    fn start(&self) {
        if !wbs_common::dry_run() {
            wbs_plugin::spawn_named("recording-start", || {
                std::thread::sleep(std::time::Duration::from_secs(3));
                crate::start();
            });
        }
    }

    /// Answers GET /api/recording-player.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/recording-player" => Some(Ok(status())),
            _ => None,
        }
    }

    /// Answers POST /api/recording-player.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/recording-player" => Some(Ok(post(body))),
            _ => None,
        }
    }
}

/// Gives where the sound of a flow of the players comes from.
fn hop(flow: &str) -> Option<Hop> {
    if flow == COMPARE_FLOW {
        return Some(Hop::new().origin("recording: comparison".to_string()).step("the comparison of two players of recordings: one of them is heard".to_string()));
    }
    let number: usize = flow.strip_prefix(FLOW)?.parse().ok()?;
    (1..=PLAYERS).contains(&number).then(|| Hop::new().origin(format!("recording: player {number}")).step(format!("player {number} of finished recordings and virtual clips")))
}

/// The application, as it declares itself (wbs_plugin::shape): with the playout. It has no model number yet.
static APP: wbs_plugin::shape::App = wbs_plugin::shape::App { name: "RECORDING PLAYER", model: "", domain: wbs_plugin::shape::Domain::Playout, flows: &[FLOW] };

/// Plugs the players into the host.
pub fn plug() {
    wbs_plugin::register(&RecordingPlayerPlugin);
    wbs_plugin::path::provide(hop);
    wbs_plugin::shape::declare(&APP);
}

#[cfg(test)]
mod tests {
    use super::hop;
    use crate::{COMPARE_FLOW, FLOW, PLAYERS};

    /// Why: the SDP (Session Description Protocol) text of a transmitter of a player's flow must name the player (the
    /// contract of host/tests/sdp_paths.rs). A flow of another application, and a player that does not exist, give none.
    #[test]
    fn each_flow_of_the_players_has_its_path() {
        for number in 1..=PLAYERS {
            let path = format!("{:?}", hop(&format!("{FLOW}{number}")).expect("a path for each player"));
            assert!(path.contains(&format!("recording: player {number}")), "{path}");
        }
        let comparison = format!("{:?}", hop(COMPARE_FLOW).expect("a path for the comparison"));
        assert!(comparison.contains("recording: comparison"), "{comparison}");
        assert!(hop(&format!("{FLOW}{}", PLAYERS + 1)).is_none());
        assert!(hop(&format!("{FLOW}0")).is_none());
        assert!(hop("wbs-other").is_none());
    }
}
