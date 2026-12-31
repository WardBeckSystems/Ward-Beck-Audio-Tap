// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Video and ancillary data follow: after each take it asks the VIDEO ROUTER (POST /api/vrouter) to route the flows
//! of the source on air to their destinations.
//!
//! Why a separate file: a route is a network call of seconds at the most; it must not hold the audio thread.

use crate::lock;
use serde_json::json;
use std::time::{Duration, Instant};

/// The time before a refused route is tried again.
const TRY_AGAIN: Duration = Duration::from_secs(2);

/// What was routed last.
#[derive(Default)]
pub struct Follower {
    done: u64,
    failed: Option<Instant>,
}

impl Follower {
    /// Routes the flows of the source on air when there was a take since the last call. Why: the thread calls it;
    /// the tests call it.
    pub fn step(&mut self, now: Instant) {
        let (serial, routes) = {
            let state = lock();
            if state.take_serial == self.done || self.failed.is_some_and(|failed| now.duration_since(failed) < TRY_AGAIN) {
                return;
            }
            let flows = &state.configuration.sources[state.selector.active as usize];
            let routes: Vec<(&str, String, String)> = [("VIDEO", &state.configuration.video_destination, &flows.video), ("ANCILLARY", &state.configuration.ancillary_destination, &flows.ancillary)]
                .into_iter()
                .filter(|(_, destination, flow)| !destination.is_empty() && !flow.is_empty())
                .map(|(what, destination, flow)| (what, destination.clone(), flow.clone()))
                .collect();
            (state.take_serial, routes)
        };
        let failures: Vec<String> = routes
            .iter()
            .filter_map(|(what, destination, flow)| {
                let body = json!({"take": {"dest": destination, "source": flow, "follow": false}}).to_string();
                match wbs_plugin::route_post("/api/vrouter", &body) {
                    Some(Ok(_)) => None,
                    Some(Err(error)) => Some(format!("{what}: {error:?}")),
                    None => Some(format!("{what}: no VIDEO ROUTER in this Tap")),
                }
            })
            .collect();
        let mut state = lock();
        state.follow_error = failures.join("; ");
        if failures.is_empty() {
            self.done = serial;
            self.failed = None;
        } else {
            self.failed = Some(now);
        }
        // The log is a file: the audio thread must not wait for it at the lock of the state.
        drop(state);
        if !failures.is_empty() {
            wbs_log::log_limited(wbs_log::Level::Warn, "changeover", "follow", Duration::from_secs(10), &failures.join("; "));
        }
        crate::clerk::publish();
    }
}

/// Starts the thread. Why: the plugin's start calls it once.
pub fn start() {
    wbs_plugin::spawn_named("changeover-follow", || {
        let mut follower = Follower::default();
        while !wbs_common::is_shutting_down() {
            std::thread::sleep(Duration::from_millis(20));
            follower.step(Instant::now());
        }
    });
}
