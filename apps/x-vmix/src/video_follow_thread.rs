// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The VIDEO FOLLOW's output: it asks the mixer what is in the picture, runs the table (video_follow.rs) and sets the
//! console's faders through POST /api/faders.
//!
//! Why a separate file: video_follow.rs has no input and no output; this file is the part that reads and sends.

use crate::video_follow::Follower;
use serde_json::json;
use std::time::{Duration, Instant};

/// The tick of the ramps. Why: the FADERS rack smooths each step over 10 milliseconds.
const TICK: Duration = Duration::from_millis(20);

/// One step at `now` seconds, then the levels are sent. Why: the thread calls it each tick; the tests call it.
pub fn drive(follower: &mut Follower, now: f64) {
    let levels = {
        let state = crate::lock();
        // during an AUTO the picture is the one the AUTO ends in (FlowXer's readback is part way)
        let (shares, fade_seconds) = match &state.auto_fade {
            Some(fade) if Instant::now() < fade.until => (fade.shares.clone(), fade.seconds),
            _ => (state.mixer.shares(), 0.0),
        };
        follower.step(now, &state.mixer.video_follow, &shares, fade_seconds)
    };
    for (channel, level) in levels {
        let failure = match wbs_plugin::route_post("/api/faders", &json!({"ch": channel, "level_db": level}).to_string()) {
            Some(Ok(_)) => continue,
            Some(Err(error)) => format!("{error:?}"),
            None => "no FADERS in this Tap".into(),
        };
        follower.forget(channel);
        wbs_log::log_limited(wbs_log::Level::Warn, "vmix", "video-follow", Duration::from_secs(10), &format!("VIDEO FOLLOW channel {channel}: {failure}"));
    }
}

/// Starts the thread. Why: lib.rs `start` calls it once.
pub fn start() {
    wbs_plugin::spawn_named("vmix-video-follow", || {
        let clock = Instant::now();
        let mut follower = Follower::default();
        while !wbs_common::is_shutting_down() {
            std::thread::sleep(TICK);
            drive(&mut follower, clock.elapsed().as_secs_f64());
        }
    });
}
