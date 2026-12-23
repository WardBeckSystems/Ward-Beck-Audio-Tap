// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the REPLAY / `ISO` (isolated camera recording) bucket, each against a mock replay (http::mock) on a free port: never a real
//! replay, never the live Tap.
//!
//! The state is one for the process, so the tests take a lock and reset it at their start.

use crate::http::mock::{serve, Seen};
use crate::{clips, iso, replay, state};
use serde_json::{json, Value};
use std::sync::{Mutex, MutexGuard};

/// One test at a time (the shared state).
fn one() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The status of a replay with two channels and four cameras, in mxl-replay 1.9's own field names
/// (src/app/engine.cpp `statusJson`), with 60 GB free.
fn status_document() -> Value {
    json!({
        "free_bytes": 60e9,
        "storage_bps": 900e6,
        "channels": [
            {"label": "LSM A", "live": false, "playing": false, "shot": "paused", "speed": 0.5, "camera": 2, "position_tc": "10:00:00:00", "in_tc": "09:59:50:00", "out_tc": "", "clip_remaining_ns": null},
            {"label": "LSM B", "live": false, "playing": true, "shot": "playing", "speed": 1.0, "camera": 1, "position_tc": "10:00:01:00", "playlist_remaining_ns": 12_500_000_000u64}
        ],
        "cameras": [
            {"label": "WIDE", "record": true, "recording": true},
            {"label": "TIGHT", "record": false, "recording": false},
            {"label": "CAM 3", "record": true, "recording": true},
            {"label": "CAM 4", "record": true, "recording": false, "write_error": "disk full"}
        ]
    })
}

/// A mock replay: the status, two clips, one playlist "7" with one entry, the configuration export, and 200 {} for the rest.
fn replay_mock(with_playlist: bool) -> (String, Seen) {
    serve(move |method, path, _body| match (method, path) {
        ("GET", "/api/v1/status") => (200, status_document()),
        ("GET", "/api/v1/clips") => (200, json!([{"id": "c1", "name": "GOAL", "in_ns": 1_000_000_000u64, "out_ns": 6_500_000_000u64}, {"id": 2, "name": ""}])),
        ("GET", "/api/v1/playlists") => (200, if with_playlist { json!([{"id": "7", "name": "HIGHLIGHTS", "entries": 1, "clip_ids": ["c1"], "loop": true}]) } else { json!([]) }),
        ("GET", "/api/v1/playlists/7") => (200, json!({"id": "7", "entries": [{"clip_id": "c1", "speed": 0.5}]})),
        ("GET", "/api/v1/config/export") => (200, json!({"version": 1, "settings": {"CAM2_RECORD": "false"}, "clips": [], "playlists": []})),
        ("GET", "/metrics") => (200, Value::String("# TYPE mxl_replay_write_bytes_per_second gauge\nmxl_replay_write_bytes_per_second 10000000\n".into())),
        ("POST", "/api/v1/config/import") => (200, json!({"restart_required": false})),
        ("POST", "/api/v1/channels/9/speed") => (404, json!({"error": "unknown channel"})),
        _ => (200, json!({})),
    })
}

/// Gives the commands the mock was sent (POST, PUT, PATCH), in order.
fn sent(seen: &Seen) -> Vec<(String, String, Value)> {
    seen.lock().unwrap().iter().filter(|(method, _, _)| method != "GET").cloned().collect()
}

/// A replay that does not answer: the bucket still answers, NO REPLAY, the default cameras.
#[test]
fn offline_replay_answers_offline() {
    let _guard = one();
    state::reset("http://127.0.0.1:9");
    let reply = replay::status();
    assert!(!reply.link.online);
    assert!(reply.link.error.contains("not reachable"), "{}", reply.link.error);
    assert_eq!(reply.cameras.len(), 4);
    assert_eq!(reply.channel, "A");
    assert!(iso::status().disk_left_minutes < 0.0);
    assert!(clips::status().clips.is_empty());
}

/// The status is read into the typed reply: channels, cameras, the angle, the PLAY lamp.
#[test]
fn status_reads_the_replay() {
    let _guard = one();
    let (base, _) = replay_mock(true);
    state::reset(&base);
    let reply = replay::status();
    assert!(reply.link.online, "{}", reply.link.error);
    assert_eq!(reply.channels.len(), 2);
    assert_eq!(reply.channels[0].label, "LSM A");
    assert_eq!(reply.cameras, ["WIDE", "TIGHT", "CAM 3", "CAM 4"]);
    assert_eq!(reply.angle, 2, "the channel's own camera");
    assert!(!reply.playing && !reply.live);
    replay::post(&json!({"channel": "B"})).unwrap();
    assert!(replay::status().playing);
}

/// Each key of the X750 sends its command to the driven channel (1-based in the replay's paths).
#[test]
fn replay_keys_send_their_commands() {
    let _guard = one();
    let (base, seen) = replay_mock(true);
    state::reset(&base);
    replay::post(&json!({"speed": "50"})).unwrap();
    replay::post(&json!({"channel": "B", "angle": 3})).unwrap();
    replay::post(&json!({"play": false})).unwrap();
    replay::post(&json!({"key": "mark_in"})).unwrap();
    replay::post(&json!({"key": "live"})).unwrap();
    let commands = sent(&seen);
    assert_eq!(commands[0], ("POST".into(), "/api/v1/channels/1/speed".into(), json!({"speed": 0.5})));
    assert_eq!(commands[1], ("POST".into(), "/api/v1/channels/2/angle".into(), json!({"camera": 3})));
    assert_eq!(commands[2], ("POST".into(), "/api/v1/channels/2/transport".into(), json!({"command": "pause"})));
    assert_eq!(commands[3], ("POST".into(), "/api/v1/channels/2/marks".into(), json!({"which": "in"})));
    assert_eq!(commands[4], ("POST".into(), "/api/v1/channels/2/transport".into(), json!({"command": "live"})));
}

/// TO AIR: go to IN, the SPEED lit, play.
#[test]
fn to_air_rolls_from_in_at_the_speed() {
    let _guard = one();
    let (base, seen) = replay_mock(true);
    state::reset(&base);
    replay::post(&json!({"speed": "75"})).unwrap();
    seen.lock().unwrap().clear();
    replay::post(&json!({"key": "to_air"})).unwrap();
    let commands: Vec<(String, Value)> = sent(&seen).into_iter().map(|(_, path, body)| (path, body)).collect();
    assert_eq!(
        commands,
        [
            ("/api/v1/channels/1/marks".to_string(), json!({"which": "goto-in"})),
            ("/api/v1/channels/1/speed".to_string(), json!({"speed": 0.75})),
            ("/api/v1/channels/1/transport".to_string(), json!({"command": "play"})),
        ]
    );
}

/// The lever: 100 % is now, 0 % is the window back; the replay gets an absolute TAI (International Atomic Time) time.
#[test]
fn lever_sets_a_tai_position() {
    assert_eq!(replay::lever_tai(100.0, 60.0, 1_000_000_000_000), 1_000_000_000_000);
    assert_eq!(replay::lever_tai(0.0, 60.0, 1_000_000_000_000), 940_000_000_000);
    assert_eq!(replay::lever_tai(50.0, 10.0, 0), -5_000_000_000);
    let _guard = one();
    let (base, seen) = replay_mock(true);
    state::reset(&base);
    let before = state::tai_now_nanoseconds() as i64;
    let reply = replay::post(&json!({"position": 75.0, "window_s": 40})).unwrap();
    assert_eq!((reply.position, reply.window_seconds), (75.0, 40.0));
    let (_, path, body) = sent(&seen).pop().unwrap();
    assert_eq!(path, "/api/v1/channels/1/position");
    let back = before - body["tai_ns"].as_i64().unwrap();
    assert!((9_000_000_000..=10_500_000_000).contains(&back), "10 s back, got {back} ns");
}

/// A bad body changes nothing and sends nothing; the replay's own error comes back in words.
#[test]
fn bad_bodies_send_nothing() {
    let _guard = one();
    let (base, seen) = replay_mock(true);
    state::reset(&base);
    for body in [json!({"speed": "60"}), json!({"channel": "Z"}), json!({"angle": 0}), json!({"key": "eject"}), json!({"bogus": 1}), json!({"speed": "50", "key": "nope"})] {
        assert!(replay::post(&body).is_err(), "{body}");
    }
    assert!(sent(&seen).is_empty());
    assert!(iso::post(&json!({"cam": 1})).is_err());
    assert!(iso::post(&json!({"cam": 99, "record": true})).is_err());
    assert!(clips::post(&json!({"key": "eject"})).is_err());
    assert!(sent(&seen).is_empty());
    state::lock().channel = 8; // the replay's own 404, in words
    let error = crate::commands::speed(9, 1.0).unwrap_err();
    assert!(error.contains("404") && error.contains("unknown channel"), "{error}");
    state::lock().channel = 0;
}

/// `ISO`: `REC` per camera and the red lamp from the status, the disk left from the write rate of `/metrics`, and `REC`
/// through a configuration import of `version` and the changed keys alone, as words, with RESTART lit until they run.
#[test]
fn iso_record_and_disk_left() {
    let _guard = one();
    let (base, seen) = replay_mock(true);
    state::reset(&base);
    iso::forget_wanted();
    let reply = iso::status();
    assert!(!reply.restart_required);
    assert_eq!(reply.cameras.len(), 4);
    assert!(reply.cameras[0].record && reply.cameras[0].recording);
    assert!(!reply.cameras[1].record && !reply.cameras[1].recording);
    assert_eq!(reply.cameras[3].write_error, "disk full");
    assert_eq!(reply.disk_left_minutes, 100.0, "60 GB at 10 MB/s");
    let asked = iso::post(&json!({"cam": 2, "record": true})).unwrap();
    assert!(asked.cameras[1].record && asked.restart_required, "the running replay has not taken it yet");
    iso::post(&json!({"stop": true})).unwrap();
    let reply = sent(&seen);
    assert_eq!(reply[0].2, json!({"version": 1, "settings": {"CAM2_RECORD": "true"}}));
    assert_eq!(reply[1].2["settings"], json!({"CAM1_RECORD": "false", "CAM2_RECORD": "false", "CAM3_RECORD": "false", "CAM4_RECORD": "false"}));
    assert_eq!(iso::disk_left_minutes(Some(1.0), Some(0.0)), -1.0);
    iso::forget_wanted();
}

/// CLIPS: the lists, MAKE CLIP, SHOT, ADD TO LIST (into the playlist, or a new one), CUE, PLAY, NEXT.
#[test]
fn clips_keys() {
    let _guard = one();
    let (base, seen) = replay_mock(true);
    state::reset(&base);
    let reply = clips::status();
    assert_eq!(reply.clips.len(), 2);
    assert_eq!((reply.clips[0].name.as_str(), reply.clips[0].duration_seconds), ("GOAL", 5.5));
    assert_eq!(reply.clips[1].name, "CLIP 2");
    assert_eq!((reply.playlists[0].name.as_str(), reply.playlists[0].entries, reply.playlists[0].looped), ("HIGHLIGHTS", 1, true));
    clips::post(&json!({"key": "make"})).unwrap();
    clips::post(&json!({"clip": 1, "key": "shot"})).unwrap();
    clips::post(&json!({"key": "add"})).unwrap();
    clips::post(&json!({"key": "cue"})).unwrap();
    clips::post(&json!({"key": "next"})).unwrap();
    let reply = sent(&seen);
    assert_eq!(reply[0], ("POST".into(), "/api/v1/clips".into(), json!({"channel": 1, "name": "WBS A 3"})));
    assert_eq!(reply[1], ("POST".into(), "/api/v1/shotbox/2".into(), json!({"channel": 1})));
    assert_eq!(reply[2], ("PUT".into(), "/api/v1/playlists/7".into(), json!({"entries": [{"clip_id": "c1", "speed": 0.5}, {"clip_id": "2"}]})));
    assert_eq!(reply[3], ("POST".into(), "/api/v1/playlists/7/cue".into(), json!({"channel": 1})));
    assert_eq!(reply[4], ("POST".into(), "/api/v1/channels/1/transport".into(), json!({"command": "play"})));
    let (base, seen) = replay_mock(false);
    state::reset(&base);
    clips::post(&json!({"key": "add"})).unwrap();
    assert_eq!(sent(&seen)[0], ("POST".into(), "/api/v1/playlists".into(), json!({"name": "WBS LIST", "clips": ["c1"]})));
    assert!(clips::post(&json!({"key": "play"})).is_err(), "no playlist to play");
}

/// Each parameter's read pointer finds a value in its GET reply, and each write template makes a body its POST takes.
#[test]
fn every_parameter_reads_and_writes() {
    let _guard = one();
    let (base, _) = replay_mock(true);
    state::reset(&base);
    let replies = [
        ("x-replay", serde_json::to_value(replay::status()).unwrap()),
        ("x-iso", serde_json::to_value(iso::status()).unwrap()),
        ("x-clips", serde_json::to_value(clips::status()).unwrap()),
    ];
    let params: Vec<_> = replay::params().into_iter().chain(iso::params()).chain(clips::params()).collect();
    for parameter in &params {
        let reply = &replies.iter().find(|(module, _)| *module == parameter.module).unwrap().1;
        if let Some((_, pointer)) = &parameter.get {
            // cameras 5-8 are not there on a replay of four: null is the registry's "not there"
            if !parameter.path.starts_with("x-iso/cam/") || *parameter.path < *"x-iso/cam/5" {
                assert!(reply.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
        }
        if parameter.set.is_some() {
            let value = match &parameter.kind {
                wbs_plugin::params::Kind::Bool => json!(true),
                wbs_plugin::params::Kind::Number { min: minimum, .. } => json!(minimum.max(1.0)),
                wbs_plugin::params::Kind::Enum(options) => json!(options[0]),
                _ => Value::Null,
            };
            let (_, body) = parameter.body(&value).unwrap();
            let typed = match parameter.module {
                "x-replay" => serde_json::from_value::<crate::types::ReplayPost>(body.clone()).map(|_| ()),
                "x-iso" => serde_json::from_value::<crate::types::IsoPost>(body.clone()).map(|_| ()),
                _ => serde_json::from_value::<crate::types::ClipsPost>(body.clone()).map(|_| ()),
            };
            assert!(typed.is_ok(), "{}: {body} is not a body its POST takes", parameter.path);
        }
    }
    assert!(params.iter().all(|parameter| parameter.path.starts_with(parameter.module)));
}

/// Checks a schema file against `text`, or writes it with WBS_SCHEMA_BLESS=1.
fn check_schema(name: &str, text: String) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema").join(name);
    if std::env::var("WBS_SCHEMA_BLESS").is_ok() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(old, text, "schema/{name} is stale: WBS_SCHEMA_BLESS=1 cargo test -p wbs-x-replay schemas_are_current");
}

/// The JSON (JavaScript Object Notation) Schemas of the three replies and bodies are the committed ones (the XTM (Ward-Beck XTM console) makes the faces' types from them).
#[test]
fn schemas_are_current() {
    use crate::types::*;
    let pretty = |schema: schemars::schema::RootSchema| serde_json::to_string_pretty(&schema).unwrap() + "\n";
    let body = || schemars::gen::SchemaSettings::draft07().with(|settings| settings.option_add_null_type = false).into_generator();
    check_schema("x-replay.schema.json", pretty(schemars::schema_for!(ReplayState)));
    check_schema("x-iso.schema.json", pretty(schemars::schema_for!(IsoState)));
    check_schema("x-clips.schema.json", pretty(schemars::schema_for!(ClipsState)));
    check_schema("x-replay-post.schema.json", pretty(body().into_root_schema_for::<ReplayPost>()));
    check_schema("x-iso-post.schema.json", pretty(body().into_root_schema_for::<IsoPost>()));
    check_schema("x-clips-post.schema.json", pretty(body().into_root_schema_for::<ClipsPost>()));
}
