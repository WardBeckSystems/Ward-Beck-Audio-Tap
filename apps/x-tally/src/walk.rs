// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! WALK: the TEST of the lamp devices one at a time, in number order (XTM (Ward-Beck XTM console) issue
//! WardBeckSystems/XTM.WBSps.ca#449).
//!
//! Why a separate file: the order and the times of the walk need no socket and no lamp table, so tests try them with
//! a made-up clock. The walk runs in the Tap: no page has to stay open.
//!
//! Rules: one pass, each lamp lit for 1 to 30 seconds, then the list of the lamps that were not received. STOP ends
//! it. Nothing is saved: a restart ends the walk.

use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The shortest and the longest time of one lamp, in seconds.
pub const SECONDS_MINIMUM: u64 = 1;
pub const SECONDS_MAXIMUM: u64 = 30;

/// The walk over the lamp devices.
#[derive(Default)]
pub struct Walk {
    order: Vec<usize>,
    position: usize,
    step_started: Option<Instant>,
    seconds: u64,
    running: bool,
    not_received: Vec<usize>,
}

impl Walk {
    /// Starts one pass over `order` (the numbers of the lamp devices). With no lamp there is nothing to walk.
    pub fn start(&mut self, mut order: Vec<usize>, seconds: u64, now: Instant) {
        order.sort_unstable();
        *self = Walk { running: !order.is_empty(), order, position: 0, step_started: Some(now), seconds: seconds.clamp(SECONDS_MINIMUM, SECONDS_MAXIMUM), not_received: Vec::new() };
    }

    /// STOP: the lamp that is lit goes back to its real state. The list of what was not received stays.
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Gives the lamp that the walk lights now.
    pub fn lamp(&self) -> Option<usize> {
        if self.running { self.order.get(self.position).copied() } else { None }
    }

    /// Moves to the next lamp when the time of this one has passed. `received` tells if a lamp proved that it is there.
    pub fn advance(&mut self, now: Instant, received: &dyn Fn(usize) -> bool) {
        while let (Some(lamp), Some(started)) = (self.lamp(), self.step_started) {
            if now.saturating_duration_since(started) < Duration::from_secs(self.seconds) {
                return;
            }
            if !received(lamp) {
                self.not_received.push(lamp);
            }
            self.position += 1;
            self.step_started = Some(started + Duration::from_secs(self.seconds));
            self.running = self.position < self.order.len();
        }
    }

    /// The walk for GET: `{lamp, position, count, seconds, running, not_received}`; `lamp` is 0 when none is lit.
    pub fn json(&self) -> Value {
        json!({"lamp": self.lamp().unwrap_or(0), "position": if self.running { self.position + 1 } else { 0 }, "count": self.order.len(), "seconds": self.seconds,
            "running": self.running, "not_received": self.not_received})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_pass_in_number_order_then_the_list() {
        let (mut walk, start) = (Walk::default(), Instant::now());
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        assert_eq!(walk.json()["running"], false);
        walk.start(vec![7, 2, 4], 2, start);
        assert_eq!((walk.lamp(), walk.json()["position"].as_u64(), walk.json()["count"].as_u64()), (Some(2), Some(1), Some(3)));
        walk.advance(at(1), &|_| true);
        assert_eq!(walk.lamp(), Some(2), "each lamp shows for its whole time");
        walk.advance(at(2), &|lamp| lamp != 2);
        assert_eq!(walk.lamp(), Some(4));
        // a late round: two steps have passed, the walk is where the clock says
        walk.advance(at(6), &|lamp| lamp != 7);
        assert_eq!(walk.lamp(), None);
        assert_eq!(walk.json(), json!({"lamp": 0, "position": 0, "count": 3, "seconds": 2, "running": false, "not_received": [2, 7]}));
    }

    #[test]
    fn stop_ends_it_and_the_time_is_bounded() {
        let (mut walk, start) = (Walk::default(), Instant::now());
        walk.start(vec![1, 2], 500, start);
        assert_eq!(walk.json()["seconds"], SECONDS_MAXIMUM);
        walk.stop();
        assert_eq!(walk.lamp(), None);
        walk.advance(start + Duration::from_secs(100), &|_| false);
        assert_eq!(walk.json()["not_received"], json!([]), "a stopped walk judges no lamp");
        walk.start(Vec::new(), 0, start);
        assert_eq!(walk.json()["running"], false);
    }
}
