// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The requests of POST /api/recording-player.

use crate::{CHANNELS, PLAYERS};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;
use wbs_recording_player::{Bank, Loop, Refused, Request, What};
use wbs_audio_groups::{AudioGroups, Content};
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
    /// Each audio group of a recording to a player of its own (WardBeckSystems/WBSps.ca-Site-building-tools#168).
    LoadGroups {
        uuid: Uuid,
        /// The record of the map (utils/audio-groups).
        groups: Value,
        /// The player of the first group. None: 1.
        first_player: Option<usize>,
        /// The numbers of the groups that are wanted; the first is 1. None: all.
        only: Option<Vec<usize>>,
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

/// Loads each group of the map into its own player, with the tracks of the group. A group that cannot have a player
/// refuses the whole request before a player changes, but one that is silent on purpose: it is left out.
fn load_groups(bank: &Bank, uuid: Uuid, groups: &Value, first_player: usize, only: Option<&[usize]>, check_audio: bool) -> Result<(), Failure> {
    let map = AudioGroups::read(&groups.to_string()).map_err(|refusal| wrong(format!("groups: {refusal}")))?;
    if !(1..=PLAYERS).contains(&first_player) {
        return Err(wrong(format!("first_player is 1 … {PLAYERS}")));
    }
    let plan = map.outputs(first_player, PLAYERS + 1 - first_player, CHANNELS, only).map_err(|refusal| wrong(format!("groups: {refusal}")))?;
    let without_player: Vec<String> = plan.not_routed.iter().filter(|group| map.groups[group.group - 1].content != Content::Silence).map(|group| format!("group {} ({}): {}", group.group, group.name, group.reason)).collect();
    if !without_player.is_empty() {
        return Err(wrong(format!("{}; name the groups that are wanted in only", without_player.join("; "))));
    }
    if plan.routed.is_empty() {
        return Err(wrong("no group of the map is to be played"));
    }
    for routed in &plan.routed {
        bank.load(routed.output, &Request { what: What::Recording(uuid), first_sample: None, last_sample: None, tracks: Some(routed.tracks.clone()), check_audio })?;
    }
    Ok(())
}

/// Does what `body` asks for.
pub(crate) fn act(bank: &Bank, body: &str) -> Result<(), Failure> {
    let command: Command = serde_json::from_str(body).map_err(wrong)?;
    match command {
        Command::Load { player, uuid, clip, clips, first_sample, last_sample, tracks, check_audio } => {
            let request = Request { what: what(uuid, clip, &clips)?, first_sample, last_sample, tracks, check_audio };
            bank.load(player, &request)?;
        }
        Command::LoadGroups { uuid, groups, first_player, only, check_audio } => load_groups(bank, uuid, &groups, first_player.unwrap_or(1), only.as_deref(), check_audio)?,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wbs_recording_player::Settings;

    /// The players with no recording to find: a request that reaches a load answers "not found".
    fn empty_bank() -> std::sync::Arc<Bank> {
        Bank::new(Settings { player_count: PLAYERS, channel_count: CHANNELS, clock: || 0, locate: Box::new(|_| Ok(Vec::new())), profiles: std::env::temp_dir().join("wbs-recording-player-no-profiles") }).0
    }

    fn group(content: &str, layout: &str, first_channel: u64, channel_count: u64) -> Value {
        let mut group = json!({"content": content, "layout": layout, "first_channel": first_channel, "channel_count": channel_count});
        if content != "MOS" {
            group["language"] = json!("en-CA");
        }
        group
    }

    fn load_groups_of(groups: Vec<Value>, channel_count: u64, more: Value) -> Result<(), Failure> {
        let mut request = json!({"action": "load_groups", "uuid": "0195d3a0-0000-7000-8000-0000000000aa", "groups": {"schema": "wbs-audio-groups/1", "channel_count": channel_count, "groups": groups}});
        request.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        act(&empty_bank(), &request.to_string())
    }

    fn wrong_reason(result: Result<(), Failure>) -> String {
        match result {
            Err(Failure::Wrong(reason)) => reason,
            other => panic!("not a wrong request: {other:?}"),
        }
    }

    /// The map is read and checked, and a group that cannot have a player refuses the request before any load.
    #[test]
    fn a_load_of_groups_is_refused_with_its_reason() {
        let stereo_groups = || vec![group("PRM", "ST", 1, 2), group("DV", "ST", 3, 2), group("MOS", "ST", 5, 2)];
        // A good request reaches the load: the recording is asked for, and there is none.
        assert!(matches!(load_groups_of(stereo_groups(), 6, json!({})), Err(Failure::Refused(Refused::NotFound(_)))));
        assert!(wrong_reason(load_groups_of(stereo_groups(), 8, json!({}))).contains("no group has channel 7, 8"));
        let wide = wrong_reason(load_groups_of(vec![group("PRM", "51", 1, 6), group("DV", "ST", 7, 2)], 8, json!({})));
        assert_eq!(wide, "group 1 (PRM.51.en-CA): it has 6 channels and an output has 2; nothing is mixed down; name the groups that are wanted in only");
        // Only the description is wanted: the wide main programme is not looked at.
        assert!(matches!(load_groups_of(vec![group("PRM", "51", 1, 6), group("DV", "ST", 7, 2)], 8, json!({"only": [2]})), Err(Failure::Refused(Refused::NotFound(_)))));
        assert_eq!(wrong_reason(load_groups_of(stereo_groups(), 6, json!({"first_player": 4}))), "group 2 (DV.ST.en-CA): no output is left: there is 1; name the groups that are wanted in only");
        assert_eq!(wrong_reason(load_groups_of(stereo_groups(), 6, json!({"first_player": 5}))), "first_player is 1 … 4");
        assert_eq!(wrong_reason(load_groups_of(stereo_groups(), 6, json!({"only": [3]}))), "no group of the map is to be played");
    }
}
