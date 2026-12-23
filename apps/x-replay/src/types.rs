// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The typed GET replies of the three plugins (XTM (Ward-Beck XTM console).WBSps.ca#22: one typed state schema from Rust to the face).
//!
//! Why: the faces (XTM MXL-Video/REPLAY/web) read these replies. The structs give their JSON (JavaScript Object Notation) Schemas (schema/,
//! written by the test `schemas_are_current`), and the XTM's tools/gen-types.mjs makes the TypeScript from them.
//! Every key is always sent (no Option), so every key is required in the schema.

use schemars::JsonSchema;
use serde::Serialize;

/// The far end, as every reply carries it. Why: the faces light NO REPLAY and show the error on a dot screen.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct Link {
    /// The replay answered its status.
    pub online: bool,
    /// Its error in words, "" when none.
    pub error: String,
    /// Its address.
    pub url: String,
}

/// One LSM (`EVS` Live Slow Motion replay server) channel of the replay, as its status gives it.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[schemars(rename = "ReplayChan")]
pub struct ReplayChannel {
    /// "A", "B" …
    pub id: String,
    /// "LSM A" (the replay's `CH<n>_LABEL`)
    pub label: String,
    /// "live", "playing", "paused", "cued", "ended", "stopped" … ("" unknown)
    pub state: String,
    /// The speed now (1 = 100 %).
    pub speed: f64,
    /// The camera it shows (1-based, 0 unknown).
    pub camera: u32,
    /// The source timecode of its position, IN and OUT ("" unknown).
    #[serde(rename = "position_tc")]
    pub position_timecode: String,
    #[serde(rename = "in_tc")]
    pub in_timecode: String,
    #[serde(rename = "out_tc")]
    pub out_timecode: String,
    /// Seconds to the clip's OUT at its speed (-1: nothing to count).
    #[serde(rename = "clip_left_s")]
    pub clip_left_seconds: f64,
}

/// GET /api/x-replay: the X750 REPLAY CONTROL.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct ReplayState {
    pub link: Link,
    /// The driven channel's id ("A").
    pub channel: String,
    /// The channels the replay has.
    pub channels: Vec<ReplayChannel>,
    /// The camera labels, 1-based by place ("CAM 1" …).
    pub cameras: Vec<String>,
    /// The ANGLE lit (1-based).
    pub angle: u32,
    /// The SPEED key lit ("25", "50", "75", "100").
    pub speed: String,
    /// The lever, 0 … 100 % (100 = live edge).
    pub position: f64,
    /// The lever's travel, seconds (orange WINDOW knob).
    #[serde(rename = "window_s")]
    pub window_seconds: f64,
    /// The driven channel plays (PLAY lamp).
    pub playing: bool,
    /// The driven channel follows its camera live (LIVE lamp).
    pub live: bool,
}

/// One camera of the `ISO` RECORD (isolated camera recording).
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[schemars(rename = "IsoCam")]
pub struct IsoCamera {
    /// 1-based, as CAM<n>_ keys count.
    #[serde(rename = "n")]
    pub number: u32,
    /// "CAM 1" (CAM<n>_LABEL)
    pub label: String,
    /// Record is on (CAM<n>_RECORD): the `REC` key latched.
    pub record: bool,
    /// Frames are arriving now (the newest is under 1 s old): the red lamp.
    pub recording: bool,
    /// The write error, "" when none.
    pub write_error: String,
}

/// GET /api/x-iso: the X751 `ISO` RECORD.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct IsoState {
    pub link: Link,
    pub cameras: Vec<IsoCamera>,
    /// Free bytes on the replay's storage (-1 unknown).
    pub disk_free_bytes: f64,
    /// Minutes left at the rate it writes now (-1 unknown; the ring then overwrites the oldest unprotected frames).
    #[serde(rename = "disk_left_min")]
    pub disk_left_minutes: f64,
    /// The last change needs a restart of the replay to take effect.
    pub restart_required: bool,
}

/// One clip of the library.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct Clip {
    pub id: String,
    pub name: String,
    /// OUT − IN, seconds (-1 unknown).
    #[serde(rename = "duration_s")]
    pub duration_seconds: f64,
}

/// One playlist.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    /// How many entries.
    pub entries: u32,
    pub looped: bool,
}

/// GET /api/x-clips: the X752 CLIPS / PLAYLIST.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct ClipsState {
    pub link: Link,
    /// The channel CUE / PLAY / NEXT / SHOT go to (the REPLAY CONTROL's).
    pub channel: String,
    pub clips: Vec<Clip>,
    /// The CLIP ring's place.
    pub clip: u32,
    pub playlists: Vec<Playlist>,
    /// The PLAYLIST ring's place.
    pub playlist: u32,
    /// Seconds to the end of the playlist on the channel (-1: nothing to count).
    #[serde(rename = "list_left_s")]
    pub list_left_seconds: f64,
    /// The channel plays.
    pub playing: bool,
}

/// POST /api/x-replay: any of these keys; each one sent is one command, in this order.
#[derive(serde::Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReplayPost {
    /// The replay's address ("http://host:8150").
    pub url: Option<String>,
    /// The LSM channel to drive ("A" … "D").
    pub channel: Option<String>,
    /// The lever's travel, 5 … 600 s.
    #[serde(rename = "window_s")]
    pub window_seconds: Option<f64>,
    /// A SPEED key: "25", "50", "75", "100".
    pub speed: Option<String>,
    /// An ANGLE key: the camera, 1-based.
    pub angle: Option<u32>,
    /// The lever, 0 … 100 % (100 = live edge): the channel scrubs there, paused.
    pub position: Option<f64>,
    /// PLAY (true) or PAUSE (false).
    pub play: Option<bool>,
    /// A key: "mark_in", "mark_out", "goto_in", "live", "stop", "to_air".
    pub key: Option<String>,
}

/// POST /api/x-iso.
#[derive(serde::Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct IsoPost {
    /// The camera (1-based) whose `REC` is set by `record`.
    #[serde(rename = "cam")]
    pub camera: Option<u32>,
    /// `REC` on or off for `cam`.
    pub record: Option<bool>,
    /// STOP ALL (true): every camera's `REC` off.
    pub stop: Option<bool>,
    /// `REC ALL` (true): every camera's `REC` on.
    pub all: Option<bool>,
}

/// POST /api/x-clips.
#[derive(serde::Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ClipsPost {
    /// The CLIP ring's place.
    pub clip: Option<u32>,
    /// The PLAYLIST ring's place.
    pub playlist: Option<u32>,
    /// A key: "make" (a clip from the channel's IN/OUT), "shot" (the clip to the channel), "add" (the clip to the
    /// end of the playlist; a new playlist when there is none), "cue", "play", "next".
    pub key: Option<String>,
}
