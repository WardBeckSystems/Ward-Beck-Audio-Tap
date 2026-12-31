// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! When a measurement waits: while a take is recorded, and while the computer is busy.

use serde_json::Value;
use std::time::{Duration, Instant};
use wbs_plugin::reply::Reply;

/// How long an answer is used. Why: a take that starts must not wait long, and SPROCKETS must not be asked all the time.
const ASK_AGAIN: Duration = Duration::from_secs(3);
/// The share of the processors that other work can have while a measurement goes on. The owner has not confirmed it.
const MOST_BUSY: f64 = 0.75;

/// The time of all processors since the start of the computer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Processors {
    busy: u64,
    all: u64,
}

impl Processors {
    /// Reads the first line of /proc/stat: user, nice, system, idle, input and output wait, interrupts, soft interrupts, and the
    /// time that a host took. Work at a low priority (nice), as the measurement itself, does not count as busy.
    pub fn parse(text: &str) -> Option<Processors> {
        let times: Vec<u64> = text.lines().next()?.strip_prefix("cpu ")?.split_whitespace().take(8).map_while(|time| time.parse().ok()).collect();
        let [user, nice, system, idle, wait, interrupts, soft_interrupts, stolen] = times.try_into().ok()?;
        let busy = user + system + interrupts + soft_interrupts + stolen;
        Some(Processors { busy, all: busy + nice + idle + wait })
    }

    /// Reads the time now. None: this system does not tell it so, and only the priority of the thread holds it back.
    pub fn now() -> Option<Processors> {
        std::fs::read_to_string("/proc/stat").ok().and_then(|text| Processors::parse(&text))
    }

    /// Gives the busy share since `before`, from 0 to 1.
    pub fn share_since(self, before: Processors) -> f64 {
        self.busy.saturating_sub(before.busy) as f64 / self.all.saturating_sub(before.all).max(1) as f64
    }
}

/// Tells why a measurement waits, by the state of SPROCKETS. None: no take is recorded.
///
/// A capture that is armed and waits for its time is no take yet: it can wait for days.
pub(crate) fn take_reason(sprockets: &Value) -> Option<String> {
    if sprockets["state"] == "roll" {
        Some("SPROCKETS records a take".into())
    } else if sprockets["av"]["running"] == true {
        Some("a take with picture is recorded".into())
    } else {
        None
    }
}

/// Asks SPROCKETS if it records. Why its route: a plugin does not depend on another one, and it runs in another process.
fn recording_reason() -> Option<String> {
    let not_known = |reason: String| Some(format!("it is not known if a take is recorded: {reason}"));
    match wbs_plugin::route_get("/api/sprockets", "") {
        // A Tap without SPROCKETS.
        None => None,
        Some(Ok(Reply::Json(200, body))) => serde_json::from_slice(&body).map_or_else(|error| not_known(error.to_string()), |state| take_reason(&state)),
        Some(Ok(_)) => not_known("SPROCKETS gives no state".into()),
        Some(Err(reason)) => not_known(reason),
    }
}

/// Tells when to wait. It keeps each answer for a moment.
pub(crate) struct Watch {
    read_processors: fn() -> Option<Processors>,
    asked_at: Option<Instant>,
    processors: Option<Processors>,
    reason: Option<String>,
}

impl Watch {
    pub fn new(read_processors: fn() -> Option<Processors>) -> Watch {
        Watch { read_processors, asked_at: None, processors: read_processors(), reason: None }
    }

    /// Gives why a measurement has to wait now. None: it can go on.
    pub fn reason(&mut self) -> Option<String> {
        if self.asked_at.is_none_or(|asked_at| asked_at.elapsed() >= ASK_AGAIN) {
            let now = (self.read_processors)();
            let share = now.zip(self.processors).map_or(0.0, |(now, before)| now.share_since(before));
            self.processors = now;
            let busy = (share >= MOST_BUSY).then(|| format!("the processors are {:.0} % busy", share * 100.0));
            self.reason = recording_reason().or(busy);
            self.asked_at = Some(Instant::now());
        }
        self.reason.clone()
    }
}
