// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The commands of mxl-replay that the three modules send: its REST API as its README lists it (`/api/v1/…`).
//!
//! Why a separate file: the far API in one place. These are HTTP calls to a separate GPL-3.0 process; nothing of its
//! code is here. Each call forgets the cached status, so the next read shows its result. Channels and cameras are
//! counted from 1, as the replay's paths and CAM<n>_ / CH<n>_ keys count them.

use crate::state::{cached, far, stale};
use serde_json::{json, Value};

/// Sends one command and forgets the cached status. Why: every command below.
fn send(path: String, body: Value) -> Result<Value, String> {
    let r = far().post(&path, &body);
    stale();
    r
}

/// PLAY, PAUSE, STOP or LIVE on channel `n` (`command`: play, pause, stop, live).
pub fn transport(n: usize, command: &str) -> Result<Value, String> {
    send(format!("/api/v1/channels/{n}/transport"), json!({"command": command}))
}

/// The speed of channel `n`, 1 = 100 % (−1 … 2).
pub fn speed(n: usize, speed: f64) -> Result<Value, String> {
    send(format!("/api/v1/channels/{n}/speed"), json!({"speed": speed}))
}

/// The camera that channel `n` shows (an angle switch at the same TAI position).
pub fn angle(n: usize, camera: u32) -> Result<Value, String> {
    send(format!("/api/v1/channels/{n}/angle"), json!({"camera": camera}))
}

/// Puts channel `n` at the TAI time `tai_ns` (a scrub: the picture follows, paused).
pub fn position(n: usize, tai_ns: i64) -> Result<Value, String> {
    send(format!("/api/v1/channels/{n}/position"), json!({"tai_ns": tai_ns}))
}

/// IN, OUT, go to IN, go to OUT on channel `n` (`which`: in, out, goto-in, goto-out).
pub fn marks(n: usize, which: &str) -> Result<Value, String> {
    send(format!("/api/v1/channels/{n}/marks"), json!({"which": which}))
}

/// The clip library (cached 400 ms).
pub fn clips() -> Result<Value, String> {
    cached("/api/v1/clips")
}

/// The playlists, each with its entry count and `clip_ids` (cached 400 ms).
pub fn playlists() -> Result<Value, String> {
    cached("/api/v1/playlists")
}

/// One playlist with its entries.
pub fn playlist(id: &str) -> Result<Value, String> {
    far().get(&format!("/api/v1/playlists/{id}"))
}

/// Replaces the entries of playlist `id` (the replay keeps the other fields).
pub fn playlist_entries(id: &str, entries: Vec<Value>) -> Result<Value, String> {
    let r = far().call("PUT", &format!("/api/v1/playlists/{id}"), Some(&json!({"entries": entries})));
    stale();
    r
}

/// A new playlist `name` holding the clips `ids`.
pub fn playlist_new(name: &str, ids: &[String]) -> Result<Value, String> {
    send("/api/v1/playlists".into(), json!({"name": name, "clips": ids}))
}

/// Plays (`cue` false) or cues the first clip of (`cue` true) playlist `id` on channel `n`.
pub fn playlist_go(id: &str, n: usize, cue: bool) -> Result<Value, String> {
    send(format!("/api/v1/playlists/{id}/{}", if cue { "cue" } else { "play" }), json!({"channel": n}))
}

/// A clip from channel `n`'s IN and OUT, named `name`.
pub fn make_clip(n: usize, name: &str) -> Result<Value, String> {
    send("/api/v1/clips".into(), json!({"channel": n, "name": name}))
}

/// The shotbox key of clip `id` on channel `n`: the first press cues it, the next plays it.
pub fn shot(id: &str, n: usize) -> Result<Value, String> {
    send(format!("/api/v1/shotbox/{id}"), json!({"channel": n}))
}

/// The configuration document (`version`, `settings`, `clips`, `playlists`).
pub fn config_export() -> Result<Value, String> {
    far().get("/api/v1/config/export")
}

/// Imports a configuration document (here: only `version` and the changed `settings`).
pub fn config_import(doc: &Value) -> Result<Value, String> {
    send("/api/v1/config/import".into(), doc.clone())
}
