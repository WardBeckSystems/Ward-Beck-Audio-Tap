// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X752 CLIPS / PLAYLIST: the plugin `x-clips`, route /api/x-clips.
//!
//!   CLIP ring      the clip library (BACK / NEXT, or the list on the screen)
//!   MAKE CLIP      a clip from the channel's IN and OUT (named "WBS <channel> <n>")
//!   SHOT           the clip to the channel: the first press cues it, the next plays it (the replay's shotbox)
//!   ADD TO LIST    the clip to the end of the playlist picked (a new playlist "WBS LIST" when there is none)
//!   PLAYLIST ring  the playlists
//!   CUE / PLAY     the playlist on the channel (cued paused, or playing)
//!   NEXT           plays the entry that waits cued (an entry without auto-advance waits for Play)
//!
//! The channel is the X750 REPLAY CONTROL's.

use crate::commands;
use crate::http::{id_text, list};
use crate::replay::link;
use crate::state::{self, lock};
use crate::types::{Clip, ClipsPost, ClipsState, Playlist};
use crate::CHANNELS;
use serde_json::{json, Value};
use wbs_plugin::reply::{json_error, loads};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin of the X752.
struct ClipsPlugin;

impl Plugin for ClipsPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "x-clips"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let state = status();
        vec![wbs_plugin::Device {
            id: "x752".into(),
            label: "X752 CLIPS / PLAYLIST".into(),
            kind: "clip-player".into(),
            on: state.playing,
            endpoints: vec!["/api/x-clips".into()],
            extra: json!({"clips": state.clips.len(), "playlists": state.playlists.len()}),
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-clips").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-clips").then(|| {
            Ok(match loads(body).and_then(|value| post(&value)) {
                Ok(state) => json_reply(&serde_json::to_value(state).unwrap_or(Value::Null)),
                Err(error) => json_error(400, &error),
            })
        })
    }
}

/// Registers the plugin and its parameters.
pub fn plug() {
    wbs_plugin::register(&ClipsPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives the clips of a `GET /clips` answer.
pub(crate) fn clip_list(answer: &Value) -> Vec<Clip> {
    list(answer, "clips")
        .iter()
        .filter_map(|clip| {
            let id = id_text(&clip["id"])?;
            let duration = match (clip["in_ns"].as_f64(), clip["out_ns"].as_f64()) {
                (Some(in_point), Some(out_point)) if out_point > in_point => ((out_point - in_point) / 1e7).round() / 100.0,
                _ => clip["duration_ns"].as_f64().map_or(-1.0, |nanoseconds| (nanoseconds / 1e7).round() / 100.0),
            };
            Some(Clip { name: clip["name"].as_str().filter(|name| !name.is_empty()).map_or_else(|| format!("CLIP {id}"), String::from), id, duration_seconds: duration })
        })
        .collect()
}

/// Gives the playlists of a `GET /playlists` answer.
pub(crate) fn playlist_list(answer: &Value) -> Vec<Playlist> {
    list(answer, "playlists")
        .iter()
        .filter_map(|playlist| {
            let id = id_text(&playlist["id"])?;
            let entries = playlist["entries"].as_u64().or_else(|| playlist["entries"].as_array().map(|array| array.len() as u64)).or_else(|| playlist["clip_ids"].as_array().map(|array| array.len() as u64)).unwrap_or(0);
            Some(Playlist { name: playlist["name"].as_str().filter(|name| !name.is_empty()).map_or_else(|| format!("LIST {id}"), String::from), id, entries: entries as u32, looped: playlist["loop"].as_bool().unwrap_or(false) })
        })
        .collect()
}

/// Gives GET /api/x-clips: the library, the playlists and the channel's countdown.
pub fn status() -> ClipsState {
    let answer = state::status();
    let document = answer.as_ref().ok().cloned().unwrap_or(Value::Null);
    let (clips, lists) = if answer.is_ok() {
        (commands::clips().map(|answer| clip_list(&answer)).unwrap_or_default(), commands::playlists().map(|answer| playlist_list(&answer)).unwrap_or_default())
    } else {
        (Vec::new(), Vec::new())
    };
    let link = link(&answer);
    let state = lock();
    let channel = list(&document, "channels").get(state.channel).cloned().unwrap_or(Value::Null);
    ClipsState {
        link,
        channel: CHANNELS[state.channel].into(),
        clip: state.clip.min(clips.len().saturating_sub(1)) as u32,
        playlist: state.playlist.min(lists.len().saturating_sub(1)) as u32,
        clips,
        playlists: lists,
        list_left_seconds: channel["playlist_remaining_ns"].as_f64().map_or(-1.0, |nanoseconds| (nanoseconds / 1e7).round() / 100.0),
        playing: channel["playing"].as_bool().unwrap_or(false),
    }
}

/// Applies POST /api/x-clips: a ring's place, or a key.
pub fn post(value: &Value) -> Result<ClipsState, String> {
    let body: ClipsPost = serde_json::from_value(value.clone()).map_err(|error| format!("body: {error}"))?;
    const KEYS: [&str; 6] = ["make", "shot", "add", "cue", "play", "next"];
    if let Some(key_name) = &body.key {
        if !KEYS.contains(&key_name.as_str()) {
            return Err(format!("key: one of {}", KEYS.join(", ")));
        }
    }
    {
        let mut state = lock();
        if let Some(place) = body.clip {
            state.clip = place as usize;
        }
        if let Some(place) = body.playlist {
            state.playlist = place as usize;
        }
    }
    if let Some(key_name) = body.key.as_deref() {
        key(key_name)?;
    }
    Ok(status())
}

/// Runs one key of the X752 on the REPLAY CONTROL's channel.
fn key(pressed: &str) -> Result<(), String> {
    let number = state::channel_number();
    let (clip_place, playlist_place) = {
        let state = lock();
        (state.clip, state.playlist)
    };
    let clip = || -> Result<String, String> { commands::clips().map(|answer| clip_list(&answer)).ok().and_then(|found| found.get(clip_place).map(|clip| clip.id.clone())).ok_or_else(|| "no clip on the ring".into()) };
    let playlist = || -> Option<String> { commands::playlists().ok().map(|answer| playlist_list(&answer)).and_then(|playlist| playlist.get(playlist_place).map(|playlist| playlist.id.clone())) };
    match pressed {
        "make" => {
            let made = commands::clips().map(|answer| clip_list(&answer).len()).unwrap_or(0) + 1;
            commands::make_clip(number, &format!("WBS {} {made}", CHANNELS[number - 1]))?;
        }
        "shot" => {
            commands::shot(&clip()?, number)?;
        }
        "add" => {
            let id = clip()?;
            match playlist() {
                Some(playlist) => {
                    let mut entries: Vec<Value> = commands::playlist(&playlist)?["entries"].as_array().cloned().unwrap_or_default();
                    entries.push(json!({"clip_id": id}));
                    commands::playlist_entries(&playlist, entries)?;
                }
                None => {
                    commands::playlist_new("WBS LIST", &[id])?;
                }
            }
        }
        "cue" | "play" => {
            let playlist = playlist().ok_or("no playlist on the ring")?;
            commands::playlist_go(&playlist, number, pressed == "cue")?;
        }
        _ => {
            commands::transport(number, "play")?;
        }
    }
    wbs_log::information("x-clips", &format!("{} on LSM {}", pressed.to_uppercase(), CHANNELS[number - 1]));
    Ok(())
}

/// Gives the parameters of the X752.
pub fn params() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    let module = "x-clips";
    let route = "/api/x-clips";
    vec![
        Parameter::number(module, "x-clips/clip", "X752 CLIPS · CLIP", 0.0, 9999.0, "", 1.0).read(route, "/clip").write(route, r#"{"clip": $v}"#),
        Parameter::number(module, "x-clips/playlist", "X752 CLIPS · PLAYLIST", 0.0, 999.0, "", 1.0).read(route, "/playlist").write(route, r#"{"playlist": $v}"#),
        Parameter::boolean(module, "x-clips/playing", "X752 CLIPS · PLAYING").read(route, "/playing"),
        Parameter::action(module, "x-clips/make", "X752 CLIPS · MAKE CLIP").write(route, r#"{"key": "make"}"#),
        Parameter::action(module, "x-clips/shot", "X752 CLIPS · SHOT").write(route, r#"{"key": "shot"}"#).on_air(),
        Parameter::action(module, "x-clips/add", "X752 CLIPS · ADD TO LIST").write(route, r#"{"key": "add"}"#),
        Parameter::action(module, "x-clips/cue", "X752 CLIPS · CUE").write(route, r#"{"key": "cue"}"#),
        Parameter::action(module, "x-clips/play", "X752 CLIPS · PLAY").write(route, r#"{"key": "play"}"#).on_air(),
        Parameter::action(module, "x-clips/next", "X752 CLIPS · NEXT").write(route, r#"{"key": "next"}"#).on_air(),
    ]
}
