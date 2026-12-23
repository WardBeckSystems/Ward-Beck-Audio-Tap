// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The three modules against a running mxl-replay (the published container), not a mock. Skipped unless asked for:
//!
//!   docker run … -p 127.0.0.1:18150:8150 -e REPLAY_SYNTHETIC=true -e REPLAY_INPUTS=2 ghcr.io/leeo86/mxl-replay:1.9.1
//!   WBS_REAL_REPLAY_URL=http://127.0.0.1:18150 cargo test -p wbs-x-replay real -- --ignored
//!
//! Why: the mocks say what the module was written to expect; only the program itself says what it answers. It makes
//! clips and a playlist in that replay, so point it at a test one.

use crate::{clips, iso, replay, state};
use serde_json::json;
use std::time::Duration;

/// Waits longer than the status cache, so the next read is the replay's new state.
fn settle() {
    std::thread::sleep(Duration::from_millis(900));
}

#[test]
#[ignore = "needs a running mxl-replay: WBS_REAL_REPLAY_URL"]
fn real_replay_answers_every_key() {
    let url = std::env::var("WBS_REAL_REPLAY_URL").expect("WBS_REAL_REPLAY_URL=http://host:8150");
    state::reset(&url);
    iso::forget_wanted();
    let first = replay::status();
    assert!(first.link.online, "{}", first.link.error);
    assert!(!first.channels.is_empty() && first.cameras.len() >= 2);
    replay::post(&json!({"channel": "A", "key": "live"})).unwrap();
    settle();
    assert!(replay::status().live, "LIVE lamp");
    replay::post(&json!({"key": "mark_in"})).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    replay::post(&json!({"key": "mark_out"})).unwrap();
    clips::post(&json!({"key": "make"})).unwrap();
    settle();
    let library = clips::status();
    let made = library.clips.len() as u32 - 1;
    assert!(library.clips[made as usize].duration_seconds > 2.0, "{:?}", library.clips);
    clips::post(&json!({"clip": made, "key": "add"})).unwrap();
    settle();
    let lists = clips::status().playlists;
    assert!(!lists.is_empty() && lists[0].entries >= 1, "{lists:?}");
    clips::post(&json!({"playlist": 0, "key": "cue"})).unwrap();
    settle();
    assert_eq!(replay::status().channels[0].state, "cued");
    clips::post(&json!({"key": "next"})).unwrap();
    settle();
    assert!(clips::status().playing, "PLAYING lamp");
    for speed in ["25", "50", "75", "100"] {
        replay::post(&json!({"speed": speed})).unwrap();
    }
    replay::post(&json!({"angle": 2})).unwrap();
    settle();
    assert_eq!(replay::status().angle, 2);
    let scrubbed = replay::post(&json!({"position": 50.0, "window_s": 10})).unwrap();
    assert!(!scrubbed.playing, "a scrub pauses");
    replay::post(&json!({"speed": "50", "key": "to_air"})).unwrap();
    settle();
    assert!(replay::status().playing, "TO AIR rolls");
    replay::post(&json!({"play": false})).unwrap();
    settle();
    assert!(!replay::status().playing);
    clips::post(&json!({"clip": made, "key": "shot"})).unwrap();
    replay::post(&json!({"key": "stop"})).unwrap();
    // `ISO` (isolated camera recording): the lamps, the disk left (the write rate needs two readings of /metrics), `REC` at the next start.
    let _ = iso::status();
    std::thread::sleep(Duration::from_secs(3));
    let recording = iso::status();
    assert!(recording.cameras[0].recording && recording.disk_free_bytes > 0.0);
    assert!(recording.disk_left_minutes > 0.0, "DISK LEFT {}", recording.disk_left_minutes);
    let off = iso::post(&json!({"cam": 2, "record": false})).unwrap();
    assert!(!off.cameras[1].record && off.restart_required);
    let on = iso::post(&json!({"cam": 2, "record": true})).unwrap();
    assert!(on.cameras[1].record);
}
