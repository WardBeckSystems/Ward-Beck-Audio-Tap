// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The requests of POST /api/recording-player.

use crate::PLAYERS;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;
use wbs_recording_player::{Bank, Loop, Refused, Request, What};
use wbs_virtual_clips::Clip;

/// Why a request was not done.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The request itself is wrong.
    Wrong(String),
    Refused(Refused),
}

impl From<Refused> for Failure {
    fn from(refused: Refused) -> Failure {
        Failure::Refused(refused)
    }
}

/// One command. A field that is not known is refused, because it would change what is heard.
#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Load {
        player: usize,
        uuid: Option<Uuid>,
        /// The record of a virtual clip (utils/virtual-clips), and the records of the clips that are in it.
        clip: Option<Value>,
        #[serde(default)]
        clips: Vec<Value>,
        first_sample: Option<u64>,
        last_sample: Option<u64>,
        tracks: Option<Vec<u16>>,
        #[serde(default)]
        check_audio: bool,
    },
    Play { players: Vec<usize> },
    Stop { players: Vec<usize> },
    Unload { players: Vec<usize> },
    Seek { places: Vec<Place> },
    Align { players: [usize; 2] },
    Loop { players: Vec<usize>, first_sample: Option<u64>, last_sample: Option<u64> },
    Match { on: bool, players: Option<Vec<usize>> },
    Compare { players: Option<[usize; 2]> },
    Choose { player: usize },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Place {
    player: usize,
    sample: u64,
}

fn wrong(reason: impl std::fmt::Display) -> Failure {
    Failure::Wrong(reason.to_string())
}

fn read_clip(record: &Value) -> Result<Clip, Failure> {
    Clip::read(&record.to_string()).map_err(wrong)
}

/// Gives what a load names: a recording or a clip, not both.
fn what(uuid: Option<Uuid>, clip: Option<Value>, clips: &[Value]) -> Result<What, Failure> {
    match (uuid, clip) {
        (Some(uuid), None) if clips.is_empty() => Ok(What::Recording(uuid)),
        (None, Some(clip)) => Ok(What::Clip { clip: Box::new(read_clip(&clip)?), nested: clips.iter().map(read_clip).collect::<Result<_, _>>()? }),
        _ => Err(wrong("name a recording with uuid, or give a clip (and in clips those that are in it)")),
    }
}

/// Does what `body` asks for.
pub(crate) fn act(bank: &Bank, body: &str) -> Result<(), Failure> {
    let command: Command = serde_json::from_str(body).map_err(wrong)?;
    match command {
        Command::Load { player, uuid, clip, clips, first_sample, last_sample, tracks, check_audio } => {
            let request = Request { what: what(uuid, clip, &clips)?, first_sample, last_sample, tracks, check_audio };
            bank.load(player, &request)?;
        }
        Command::Play { players } => bank.play(&players)?,
        Command::Stop { players } => bank.stop(&players)?,
        Command::Unload { players } => {
            for player in players {
                bank.unload(player)?;
            }
        }
        Command::Seek { places } => bank.seek(&places.iter().map(|place| (place.player, place.sample)).collect::<Vec<_>>())?,
        Command::Align { players } => bank.align(players)?,
        Command::Loop { players, first_sample, last_sample } => {
            let looped: Loop = match (first_sample, last_sample) {
                (Some(first), Some(last)) => Some((first, last)),
                (None, None) => None,
                _ => return Err(wrong("a loop has first_sample and last_sample; with neither it ends")),
            };
            bank.set_loop(&players.iter().map(|player| (*player, looped)).collect::<Vec<_>>())?;
        }
        Command::Match { on, players } => bank.set_match(&players.unwrap_or_else(|| (1..=PLAYERS).collect()), on)?,
        Command::Compare { players } => bank.compare(players)?,
        Command::Choose { player } => bank.choose(player)?,
    }
    Ok(())
}
