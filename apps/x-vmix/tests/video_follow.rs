// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The VIDEO FOLLOW from the mixer's keys to the faders: a stand-in FADERS plugin keeps what is posted to /api/faders.

use serde_json::{json, Value};
use std::sync::Mutex;
use wbs_plugin::{json_reply, Plugin, RouteResult};
use wbs_x_vmix::video_follow::Follower;
use wbs_x_vmix::video_follow_thread::drive;

static POSTED: Mutex<Vec<Value>> = Mutex::new(Vec::new());

struct Faders;
impl Plugin for Faders {
    fn name(&self) -> &'static str {
        "faders"
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/faders").then(|| {
            POSTED.lock().unwrap().push(serde_json::from_str(body).unwrap());
            Ok(json_reply(&json!({})))
        })
    }
}

fn post(body: Value) {
    wbs_x_vmix::post(body.as_object().unwrap()).unwrap();
}
fn taken() -> Vec<Value> {
    std::mem::take(&mut *POSTED.lock().unwrap())
}

/// A source on air brings its channel up, the next one takes it down; off, nothing is sent.
#[test]
fn the_mixer_keys_move_the_faders() {
    wbs_plugin::register(&Faders);
    post(json!({"link": {"enabled": false}}));
    post(json!({"pgm": 1, "pvw": 2}));
    for source in 1..=2 {
        post(json!({"video_follow": {"source": source, "channel": source + 10, "attack_ms": 0, "release_ms": 0}}));
    }
    let mut follower = Follower::default();
    drive(&mut follower, 0.0);
    assert!(taken().is_empty(), "off");
    post(json!({"video_follow": {"enabled": true}}));
    drive(&mut follower, 1.0);
    assert_eq!(taken(), [json!({"ch": 11, "level_db": 0.0}), json!({"ch": 12, "level_db": -80.0})]);
    post(json!({"cut": true}));
    drive(&mut follower, 2.0);
    assert_eq!(taken(), [json!({"ch": 11, "level_db": -80.0}), json!({"ch": 12, "level_db": 0.0})]);
}
