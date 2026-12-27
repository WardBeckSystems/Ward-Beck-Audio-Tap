// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The typed GET replies and POST bodies of the three ENCODE plugins (XTM (Ward-Beck XTM console).WBSps.ca#22).
//!
//! Why: the faces (XTM MXL-Video/ENCODE/web) read these replies. The structs give the JSON (JavaScript Object Notation) Schemas in schema/ (test
//! `schemas_are_current`), from which the XTM's tools/gen-types.mjs makes the TypeScript. Every reply key is always
//! sent. No reply carries a passphrase or a password.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A far end, as each reply carries it.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct Link {
    pub online: bool,
    /// Its error in words, "" when none.
    pub error: String,
    pub url: String,
}

/// One egress channel of the SRT (Secure Reliable Transport) gateway: a DESTINATION.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[schemars(rename = "Dest")]
pub struct Destination {
    pub id: String,
    pub label: String,
    /// The SRT address it calls now ("host:port"; "" for a listener).
    pub peer: String,
}

/// GET /api/x-encoder: the X755 ENCODER.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct EncoderState {
    pub link: Link,
    #[serde(rename = "dests")]
    pub destinations: Vec<Destination>,
    /// The DESTINATION ring's place.
    #[serde(rename = "dest")]
    pub destination: u32,
    /// The driven channel's state: "idle", "connecting", "waiting", "connected" … ("" unknown).
    pub state: String,
    /// The channel is enabled (ON AIR key).
    pub on_air: bool,
    /// Its SRT link is up (the green lamp).
    pub connected: bool,
    /// "primary" or "secondary": the leg it calls now ("" when its address is neither).
    pub leg: String,
    /// The two legs' addresses (the Tap's; set by POST {"primary": …, "secondary": …}).
    pub primary: String,
    pub secondary: String,
    /// AUTO failover is on.
    pub auto: bool,
    /// Seconds PRIMARY may be down before AUTO moves to SECONDARY.
    #[serde(rename = "failover_s")]
    pub failover_seconds: f64,
    /// SRT encryption is on (DRM (Digital Rights Management) key).
    pub drm: bool,
    /// The egress rate, Mbit/s (-1 unknown).
    #[serde(rename = "egress_mbps")]
    pub egress_megabits_per_second: f64,
}

/// One leg (video or audio) of a monitor channel.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[schemars(rename = "MonLeg")]
pub struct MonitorLeg {
    /// The IS-05 receiver ("" not found).
    pub receiver: String,
    /// "not_routed", "waiting", "no_signal", "running", "unsupported" ("" unknown).
    pub state: String,
    /// The flow it takes ("" none).
    pub flow: String,
    /// Media arrives (state "running"): the green lamp.
    pub live: bool,
}

/// One channel of the WebRTC monitor.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[schemars(rename = "MonChan")]
pub struct MonitorChannel {
    /// 1-based.
    #[serde(rename = "n")]
    pub number: u32,
    pub label: String,
    pub video: MonitorLeg,
    pub audio: MonitorLeg,
}

/// One MXL (Media eXchange Layer) flow the SOURCE ring offers.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct Source {
    pub flow: String,
    pub domain: String,
    pub label: String,
    /// "video", "audio" or "data".
    pub kind: String,
}

/// GET /api/x-monitor-out: the X756 MONITOR OUT.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct MonitorState {
    pub link: Link,
    /// The CHANNEL ring's place: the channel 1 … 4 the SOURCE ring routes to.
    pub channel: u32,
    pub channels: Vec<MonitorChannel>,
    pub sources: Vec<Source>,
}

/// One OBS (Open Broadcaster Software) scene.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct Scene {
    pub name: String,
}

/// GET /api/x-record: the X757 RECORD DESTINATION.
#[derive(Serialize, JsonSchema, Debug, Clone, Default, PartialEq)]
pub struct RecordState {
    pub link: Link,
    /// OBS records (`REC` lamp).
    pub recording: bool,
    pub paused: bool,
    /// "" or why the last PAUSE did not pause (OBS answered it and records on).
    pub fault: String,
    /// The record time, "HH:MM:SS" ("" when not recording).
    pub timecode: String,
    pub scenes: Vec<Scene>,
    /// The SCENE ring's place: the programme scene.
    pub scene: u32,
    /// The length of the recording so far (an encoder reports it late by its own buffer); 0 when not recording.
    #[serde(rename = "duration_ms")]
    pub duration_milliseconds: f64,
    /// OBS's video frame rate; 0 when unknown.
    #[serde(rename = "video_fps")]
    pub video_frames_per_second: f64,
    /// OBS's recording format ("mkv", "hybrid_mp4" …); "" when unknown.
    pub format: String,
    /// A file of this format can be read while it grows.
    pub readable_while_recording: bool,
    /// Free space where OBS records, in megabytes; -1 when unknown.
    #[serde(rename = "disk_free_mb")]
    pub disk_free_megabytes: f64,
    /// In the reply to STOP: the file OBS wrote; "" otherwise.
    pub output_path: String,
    /// In the reply to a key: the time OBS took to answer the command; 0 otherwise.
    #[serde(rename = "command_ms")]
    pub command_milliseconds: f64,
}

/// POST /api/x-encoder.
#[derive(Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EncoderPost {
    /// The gateway's address.
    pub url: Option<String>,
    /// The DESTINATION ring's place.
    #[serde(rename = "dest")]
    pub destination: Option<u32>,
    /// The PRIMARY leg's SRT address ("host:port") of the driven channel.
    pub primary: Option<String>,
    /// The SECONDARY leg's.
    pub secondary: Option<String>,
    /// The leg to call: "primary" or "secondary".
    pub leg: Option<String>,
    /// AUTO failover.
    pub auto: Option<bool>,
    #[serde(rename = "failover_s")]
    pub failover_seconds: Option<f64>,
    /// DRM: SRT AES-256 with the Tap's passphrase (true) or clear (false).
    pub drm: Option<bool>,
    /// The passphrase the DRM key uses (10 … 79 characters). Kept in the Tap; never answered.
    pub passphrase: Option<String>,
    /// ON AIR: the channel enabled.
    pub on_air: Option<bool>,
}

/// POST /api/x-monitor-out.
#[derive(Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MonitorPost {
    /// The monitor's address.
    pub url: Option<String>,
    /// Its NMOS (Networked Media Open Specifications) Node API (Application Programming Interface) address.
    pub nmos: Option<String>,
    /// The CHANNEL ring's place (1 … 4).
    pub channel: Option<u32>,
    /// A flow id: routed to the channel's video or audio leg by its kind. "" (with `leg`) takes a leg off.
    pub source: Option<String>,
    /// For `source` "": "video" or "audio".
    pub leg: Option<String>,
}

/// POST /api/x-record.
#[derive(Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RecordPost {
    /// obs-websocket's address ("ws://host:4455").
    pub url: Option<String>,
    /// Its password. Kept in the Tap; never answered.
    pub password: Option<String>,
    /// A key: "rec", "stop", "pause".
    pub key: Option<String>,
    /// The SCENE ring's place: OBS's programme scene.
    pub scene: Option<u32>,
}
