// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The players of finished recordings on the Tap port. The work is in utils/recording-player
//! (WardBeckSystems/WBSps.ca-Site-building-tools#155, #158 and #160). No page uses them yet.
//!
//! Four stereo players write the MXL (Media eXchange Layer) flows `wbs-recording-1` … `4`, and the comparison of two of them
//! writes `wbs-recording-compare`. A recording is named by its UUID (Universally Unique Identifier); where it is now is
//! asked with `GET /api/sprockets/asset`.
//!
//! ```text
//! GET  /api/recording-player     the players, the comparison and MATCH
//! POST /api/recording-player     {"action": …}, and the answer is the new state:
//!   load     player, uuid | clip (+ clips: those that are in it), first_sample?, last_sample?, tracks?, check_audio?
//!   play     players     all from one sample of the clock on
//!   stop     players     each keeps its place
//!   seek     places: [{player, sample}]     those that played start again together
//!   align    players: [first, second]     the second goes to the time of day of the first
//!   loop     players, first_sample, last_sample     without the two samples: the loop ends
//!   match    on, players?     without players: all
//!   compare  players: [first, second]     without players: the comparison ends
//!   choose   player     which of the two is heard
//!   unload   players
//!   load_groups  uuid, groups: a record of wbs-audio-groups, first_player?, only?, check_audio?     each group to its own player
//! ```
//! 400: a wrong request. 404: no such recording or player. 409: it cannot be played, with the reason.

mod loudness;
mod output;
mod plugin;
mod request;

pub use output::FlowWorker;
pub use plugin::plug;

use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use uuid::Uuid;
use wbs_plugin::reply::Reply;
use wbs_recording_player::{AudioSide, Bank, Settings, BUS_RATE};

/// The number of players, and the channels of each.
pub const PLAYERS: usize = 4;
pub const CHANNELS: usize = 2;
/// The start of the names of the flows. The players have a number after it.
pub const FLOW: &str = "wbs-recording-";
pub const COMPARE_FLOW: &str = "wbs-recording-compare";

/// Gives the folder where the stored loudness of recordings is looked for. `apps/audio-profiles` puts it there.
fn profile_folder() -> PathBuf {
    wbs_audio_profile::profile_folder(&wbs_log::log_path())
}

/// Writes into the asset ledger that the audio of a recording is given to a player
/// (WardBeckSystems/WBSps.ca-Site-building-tools#154). A ledger that refuses is told in the log, and the player plays.
fn note_audition(identifier: Uuid) {
    use wbs_asset_ledger::{ActorKind, Entry, Event};
    let entry = Entry { code: Some("audition".into()), ..Entry::new(Event::Accessed, identifier, ActorKind::Person, "recording-player") };
    if let Err(error) = wbs_asset_ledger::shared().record(&entry) {
        wbs_log::warn("recording-player", &format!("the asset ledger did not take the audition of {identifier}: {error}"));
    }
}

/// Asks SPROCKETS where a recording is.
///
/// Why by its route: a plugin does not depend on another one, and SPROCKETS runs in another process.
fn locate(identifier: Uuid) -> Result<Vec<PathBuf>, String> {
    match wbs_plugin::route_get("/api/sprockets/asset", &format!("uuid={identifier}")) {
        Some(Ok(Reply::Json(200, body))) => {
            let answer: Value = serde_json::from_slice(&body).map_err(|error| format!("the answer of SPROCKETS cannot be read: {error}"))?;
            let files: Vec<PathBuf> = answer["files"].as_array().into_iter().flatten().filter_map(|file| file["path"].as_str().map(PathBuf::from)).collect();
            if !files.is_empty() {
                note_audition(identifier);
            }
            Ok(files)
        }
        Some(Err(reason)) => Err(format!("SPROCKETS could not look for it: {reason}")),
        _ => Err("SPROCKETS, which finds the recordings, does not answer".into()),
    }
}

fn media_clock() -> u64 {
    wbs_mxl::media_now(BUS_RATE)
}

/// The players of this Tap, and the audio side until the audio thread takes it.
struct Players {
    bank: Arc<Bank>,
    audio: Mutex<Option<AudioSide>>,
}

fn players() -> &'static Players {
    static PLAYERS_OF_THIS_TAP: OnceLock<Players> = OnceLock::new();
    PLAYERS_OF_THIS_TAP.get_or_init(|| {
        let (bank, audio) = Bank::new(Settings { player_count: PLAYERS, channel_count: CHANNELS, clock: media_clock, locate: Box::new(locate), profiles: profile_folder() });
        Players { bank, audio: Mutex::new(Some(audio)) }
    })
}

/// Gives the players.
pub fn bank() -> &'static Arc<Bank> {
    &players().bank
}

/// Makes the flows and gives the worker that writes them. None: it was taken before.
pub fn worker() -> Option<FlowWorker> {
    let audio = players().audio.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take()?;
    Some(FlowWorker::new(audio))
}

/// Starts the reading threads and the audio thread. A second call does nothing.
pub fn start() {
    let Some(worker) = worker() else { return };
    if let Err(error) = bank().start_reading() {
        wbs_log::warn("recording-player", &format!("the reading threads did not start: {error}"));
        return;
    }
    wbs_plugin::spawn_named("recording-play", || wbs_rackio::block_loop::run(|| worker, None));
    wbs_log::information("recording-player", &format!("{PLAYERS} players of finished recordings ready, stored loudness from {}", profile_folder().display()));
}
