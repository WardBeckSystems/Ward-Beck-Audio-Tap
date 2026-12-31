// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! GET and POST /api/avplayer.
//!
//! ```text
//! GET  /api/avplayer  {folder, library: [file], format, formats: [name], auto, loop, repeat, match, fault,
//!                      deck: {state, name, position, remaining, length, cued: {name, position, ready, loading,
//!                      lufs, match_decibels, held_by_peak, not_measured}, match_decibels, late_frames, fault}, loop_player: {… the same},
//!                      playlist: [{file, error, on_air, cued}], flows: [{picture, sound, engine}]}
//! POST /api/avplayer  {"add": file}  {"add_all": true}  {"remove": i}  {"move": [i, -1 | 1]}  {"rescan": true}
//!                     {"cue": i}  {"cue_number": 1…}  {"play": true}  {"next": true}  {"stop": true}
//!                     {"auto" | "loop" | "repeat" | "match": true | false | "toggle"}  {"format": name}
//!                     {"loop_load": file}  {"loop_play": true}  {"loop_stop": true}
//! ```
//!
//! `position` and `remaining` are seconds. `state` is STOPPED, ON AIR, or LOOPING.
//!
//! Why a separate file: the requests and the replies are one job. Used by: plugin.rs.

use crate::player::{self, Player, DECK, LOOP};
use crate::{library, output};
use serde_json::{json, Map, Value};
use wbs_asset_address::{identity_of, Address};

/// What a reply says about one output.
fn describe(player: &Player, channel: usize) -> Value {
    let state = &player.channels[channel];
    let slot = &player.slots[channel];
    let format = state.format;
    let (name, shown, length) = state.progress().map_or(("", 0, 0), |(name, shown, length)| (name, shown, length));
    let word = match (state.on_air(), channel == LOOP || player.settings.loop_file) {
        (false, _) => "STOPPED",
        (true, true) => "LOOPING",
        (true, false) => "ON AIR",
    };
    let cued = state.cued.as_ref();
    let matched = cued.and_then(|clip| clip.matched().ok());
    json!({
        "state": word,
        "name": name,
        "position": format.seconds(shown),
        "remaining": if state.on_air() { format.seconds(length.saturating_sub(shown)) } else { 0.0 },
        "length": format.seconds(length),
        "cued": {
            "name": player.references.shown(&slot.cued_file),
            "number": player.position(slot.cued).map_or(0, |position| position + 1),
            "ready": cued.is_some(),
            "loading": slot.loading,
            "lufs": cued.and_then(|clip| clip.levels.ok()).map(|levels| levels.loudness),
            "match_decibels": matched.map(|matched| matched.gain_decibels),
            "held_by_peak": matched.is_some_and(|matched| matched.held_by_peak),
            "not_measured": cued.and_then(|clip| clip.levels.err()),
            "seconds": cued.map(|clip| format.seconds(clip.frames().unwrap_or(clip.estimated_frames))),
            "waiting_pictures": cued.map_or(0, |clip| clip.waiting_pictures()),
        },
        "match_decibels": state.gain_on_air(),
        "late_frames": state.late_frames,
        "fault": slot.fault,
    })
}

/// The reply of GET /api/avplayer.
pub fn status() -> Value {
    reply_of(&player::player())
}

fn reply_of(player: &Player) -> Value {
    let playlist: Vec<Value> = player
        .items
        .iter()
        .map(|item| json!({"file": player.references.shown(&item.file), "error": player.references.problem(&item.file), "on_air": player.slots[DECK].on_air == Some(item.identifier), "cued": player.slots[DECK].cued == Some(item.identifier)}))
        .collect();
    let flows: Vec<Value> = (0..2).map(|channel| json!({"picture": output::PICTURE_FLOWS[channel], "sound": output::SOUND_FLOWS[channel], "engine": output::engine_flow(channel)})).collect();
    json!({
        "folder": library::folder(),
        "library": player.library,
        "format": player.settings.format,
        "formats": crate::timeline::format_names(),
        "auto": player.settings.auto,
        "loop": player.settings.loop_file,
        "repeat": player.settings.repeat,
        "match": player.settings.match_loudness,
        "fault": player.output_fault,
        "deck": describe(player, DECK),
        "loop_player": describe(player, LOOP),
        "loop_player_file": player.references.shown(&player.settings.loop_player_file),
        "playlist": playlist,
        "flows": flows,
    })
}

/// The value of an on / off control: true, false or "toggle".
fn switched(value: &Value, now: bool) -> Result<bool, String> {
    match value {
        Value::Bool(on) => Ok(*on),
        Value::String(word) if word == "toggle" => Ok(!now),
        _ => Err("on or off is true, false or \"toggle\"".into()),
    }
}

/// Gives the address of each file of the media folder that a request picks. It reads the head of each one, so it has no lock
/// while it does.
fn picked(name: &str, value: &Value) -> Vec<(String, Option<Address>)> {
    let files: Vec<String> = match (name, value.as_str()) {
        ("add_all", _) => player::player().library.clone(),
        ("add" | "loop_load", Some(file)) => player::player().library.iter().filter(|known| *known == file).cloned().collect(),
        _ => return Vec::new(),
    };
    let folder = library::folder();
    let address = |file: &str| identity_of(&folder.join(file)).filter(|identity| !identity.is_quarantined).map(|identity| identity.address);
    files.into_iter().map(|file| (file.clone(), address(&file))).collect()
}

/// Does one request and gives the new state.
pub fn post(request: &Map<String, Value>) -> Result<Value, String> {
    let (name, value) = request.iter().next().filter(|_| request.len() == 1).ok_or("one command in each request")?;
    if name == "rescan" {
        player::rescan();
        return Ok(status());
    }
    let picked = picked(name, value);
    let mut player = player::player();
    player.pick(picked);
    command(&mut player, name, value)?;
    if matches!(name.as_str(), "add" | "add_all" | "remove" | "move" | "auto" | "loop" | "repeat" | "match" | "format" | "loop_load") {
        player.save();
    }
    Ok(reply_of(&player))
}

/// Does the command `name` with its `value`.
fn command(player: &mut Player, name: &str, value: &Value) -> Result<(), String> {
    let place = || value.as_u64().map(|number| number as usize).ok_or("an entry is a whole number");
    let file = || value.as_str().ok_or("a file is a name");
    match name {
        "add" => player.add(file()?),
        "add_all" => player.library.clone().iter().try_for_each(|file| player.add(file)),
        "remove" => player.remove(place()?),
        "move" => {
            let pair = value.as_array().filter(|pair| pair.len() == 2).ok_or("move is [entry, -1 or 1]")?;
            let position = pair[0].as_u64().ok_or("an entry is a whole number")?;
            player.move_item(position as usize, pair[1].as_i64().ok_or("a step is -1 or 1")?)
        }
        "cue" | "cue_number" => {
            let position = if name == "cue" { place()? } else { (value.as_f64().ok_or("an entry is a number")?.round() as usize).checked_sub(1).ok_or("entries count from 1")? };
            let identifier = player.items.get(position).ok_or("no such entry")?.identifier;
            player.channels[DECK].take = false;
            player::cue(player, identifier)
        }
        "play" => player::play(player),
        "next" => player::next(player),
        "stop" => {
            player.channels[DECK].stop();
            player.slots[DECK].on_air = None;
            Ok(())
        }
        "loop" => {
            let on = switched(value, player.settings.loop_file)?;
            player::set_loop(player, on)
        }
        "auto" | "repeat" | "match" => {
            let target = match name {
                "auto" => &mut player.settings.auto,
                "repeat" => &mut player.settings.repeat,
                _ => &mut player.settings.match_loudness,
            };
            *target = switched(value, *target)?;
            player.apply_settings();
            Ok(())
        }
        "format" => player::set_format(player, value.as_str().ok_or("a format is a name")?),
        "loop_load" => player::load_loop(player, file()?),
        "loop_play" => {
            if player.channels[LOOP].cued.is_none() && !player.slots[LOOP].loading && !player.channels[LOOP].on_air() {
                player::load_stored_loop(player)?;
            }
            player.channels[LOOP].take = true;
            Ok(())
        }
        "loop_stop" => {
            // the clip goes back to the cue, so that it plays again without a new load
            player.channels[LOOP].rewind();
            player.slots[LOOP].on_air = None;
            if player.channels[LOOP].cued.is_some() {
                player.slots[LOOP].cued_file = player.settings.loop_player_file.clone();
            }
            Ok(())
        }
        _ => Err(format!("unknown command {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Settings;

    #[test]
    fn a_reply_and_the_commands_that_open_no_file() {
        let mut player = Player::new(Settings::default(), vec!["a.mp4".into()]);
        command(&mut player, "add", &json!("a.mp4")).expect("added");
        command(&mut player, "auto", &json!("toggle")).expect("switched");
        command(&mut player, "match", &json!(false)).expect("switched");
        command(&mut player, "format", &json!("640x360p25")).expect("format");
        let reply = reply_of(&player);
        assert_eq!((reply["auto"].as_bool(), reply["match"].as_bool(), reply["format"].as_str()), (Some(false), Some(false), Some("640x360p25")));
        assert_eq!(reply["playlist"][0]["file"], "a.mp4");
        assert_eq!(reply["deck"]["state"], "STOPPED");
        assert!(command(&mut player, "cue", &json!(7)).is_err());
        assert!(command(&mut player, "explode", &json!(true)).is_err());
    }
}
