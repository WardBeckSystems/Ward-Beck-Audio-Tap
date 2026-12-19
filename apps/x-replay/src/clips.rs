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

use crate::cmd;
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
        let s = status();
        vec![wbs_plugin::Device {
            id: "x752".into(),
            label: "X752 CLIPS / PLAYLIST".into(),
            kind: "clip-player".into(),
            on: s.playing,
            endpoints: vec!["/api/x-clips".into()],
            extra: json!({"clips": s.clips.len(), "playlists": s.playlists.len()}),
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-clips").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-clips").then(|| {
            Ok(match loads(body).and_then(|v| post(&v)) {
                Ok(s) => json_reply(&serde_json::to_value(s).unwrap_or(Value::Null)),
                Err(e) => json_error(400, &e),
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
pub(crate) fn clip_list(v: &Value) -> Vec<Clip> {
    list(v, "clips")
        .iter()
        .filter_map(|c| {
            let id = id_text(&c["id"])?;
            let dur = match (c["in_ns"].as_f64(), c["out_ns"].as_f64()) {
                (Some(i), Some(o)) if o > i => ((o - i) / 1e7).round() / 100.0,
                _ => c["duration_ns"].as_f64().map_or(-1.0, |d| (d / 1e7).round() / 100.0),
            };
            Some(Clip { name: c["name"].as_str().filter(|n| !n.is_empty()).map_or_else(|| format!("CLIP {id}"), String::from), id, duration_s: dur })
        })
        .collect()
}

/// Gives the playlists of a `GET /playlists` answer.
pub(crate) fn playlist_list(v: &Value) -> Vec<Playlist> {
    list(v, "playlists")
        .iter()
        .filter_map(|p| {
            let id = id_text(&p["id"])?;
            let entries = p["entries"].as_u64().or_else(|| p["entries"].as_array().map(|a| a.len() as u64)).or_else(|| p["clip_ids"].as_array().map(|a| a.len() as u64)).unwrap_or(0);
            Some(Playlist { name: p["name"].as_str().filter(|n| !n.is_empty()).map_or_else(|| format!("LIST {id}"), String::from), id, entries: entries as u32, looped: p["loop"].as_bool().unwrap_or(false) })
        })
        .collect()
}

/// Gives GET /api/x-clips: the library, the playlists and the channel's countdown.
pub fn status() -> ClipsState {
    let r = state::status();
    let st = r.as_ref().ok().cloned().unwrap_or(Value::Null);
    let (clips, lists) = if r.is_ok() {
        (cmd::clips().map(|v| clip_list(&v)).unwrap_or_default(), cmd::playlists().map(|v| playlist_list(&v)).unwrap_or_default())
    } else {
        (Vec::new(), Vec::new())
    };
    let link = link(&r);
    let s = lock();
    let ch = list(&st, "channels").get(s.channel).cloned().unwrap_or(Value::Null);
    ClipsState {
        link,
        channel: CHANNELS[s.channel].into(),
        clip: s.clip.min(clips.len().saturating_sub(1)) as u32,
        playlist: s.playlist.min(lists.len().saturating_sub(1)) as u32,
        clips,
        playlists: lists,
        list_left_s: ch["playlist_remaining_ns"].as_f64().map_or(-1.0, |n| (n / 1e7).round() / 100.0),
        playing: ch["state"].as_str().is_some_and(|x| x.eq_ignore_ascii_case("playing")),
    }
}

/// Applies POST /api/x-clips: a ring's place, or a key.
pub fn post(v: &Value) -> Result<ClipsState, String> {
    let b: ClipsPost = serde_json::from_value(v.clone()).map_err(|e| format!("body: {e}"))?;
    const KEYS: [&str; 6] = ["make", "shot", "add", "cue", "play", "next"];
    if let Some(k) = &b.key {
        if !KEYS.contains(&k.as_str()) {
            return Err(format!("key: one of {}", KEYS.join(", ")));
        }
    }
    {
        let mut s = lock();
        if let Some(c) = b.clip {
            s.clip = c as usize;
        }
        if let Some(p) = b.playlist {
            s.playlist = p as usize;
        }
    }
    if let Some(k) = b.key.as_deref() {
        key(k)?;
    }
    Ok(status())
}

/// Runs one key of the X752 on the REPLAY CONTROL's channel.
fn key(k: &str) -> Result<(), String> {
    let n = state::channel_no();
    let (ci, pi) = {
        let s = lock();
        (s.clip, s.playlist)
    };
    let clip = || -> Result<String, String> { cmd::clips().map(|v| clip_list(&v)).ok().and_then(|c| c.get(ci).map(|c| c.id.clone())).ok_or_else(|| "no clip on the ring".into()) };
    let playlist = || -> Option<String> { cmd::playlists().ok().map(|v| playlist_list(&v)).and_then(|p| p.get(pi).map(|p| p.id.clone())) };
    match k {
        "make" => {
            let made = cmd::clips().map(|v| clip_list(&v).len()).unwrap_or(0) + 1;
            cmd::make_clip(n, &format!("WBS {} {made}", CHANNELS[n - 1]))?;
        }
        "shot" => {
            cmd::shot(&clip()?, n)?;
        }
        "add" => {
            let id = clip()?;
            match playlist() {
                Some(p) => {
                    let mut entries: Vec<Value> = cmd::playlist(&p)?["entries"].as_array().cloned().unwrap_or_default();
                    entries.push(json!({"clip_id": id}));
                    cmd::playlist_entries(&p, entries)?;
                }
                None => {
                    cmd::playlist_new("WBS LIST", &[id])?;
                }
            }
        }
        "cue" | "play" => {
            let p = playlist().ok_or("no playlist on the ring")?;
            cmd::playlist_go(&p, n, k == "cue")?;
        }
        _ => {
            cmd::transport(n, "play")?;
        }
    }
    wbs_log::info("x-clips", &format!("{} on LSM {}", k.to_uppercase(), CHANNELS[n - 1]));
    Ok(())
}

/// Gives the parameters of the X752.
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    let m = "x-clips";
    let r = "/api/x-clips";
    vec![
        Param::number(m, "x-clips/clip", "X752 CLIPS · CLIP", 0.0, 9999.0, "", 1.0).read(r, "/clip").write(r, r#"{"clip": $v}"#),
        Param::number(m, "x-clips/playlist", "X752 CLIPS · PLAYLIST", 0.0, 999.0, "", 1.0).read(r, "/playlist").write(r, r#"{"playlist": $v}"#),
        Param::boolean(m, "x-clips/playing", "X752 CLIPS · PLAYING").read(r, "/playing"),
        Param::action(m, "x-clips/make", "X752 CLIPS · MAKE CLIP").write(r, r#"{"key": "make"}"#),
        Param::action(m, "x-clips/shot", "X752 CLIPS · SHOT").write(r, r#"{"key": "shot"}"#).on_air(),
        Param::action(m, "x-clips/add", "X752 CLIPS · ADD TO LIST").write(r, r#"{"key": "add"}"#),
        Param::action(m, "x-clips/cue", "X752 CLIPS · CUE").write(r, r#"{"key": "cue"}"#),
        Param::action(m, "x-clips/play", "X752 CLIPS · PLAY").write(r, r#"{"key": "play"}"#).on_air(),
        Param::action(m, "x-clips/next", "X752 CLIPS · NEXT").write(r, r#"{"key": "next"}"#).on_air(),
    ]
}
