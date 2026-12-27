// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The video and ancillary data probes of the changeover: VIDEO LOST, BLACK, VIDEO FROZEN and ANCILLARY LOST of each
//! source, each after its HOLD and cleared after the clear time.
//!
//! Why: XTM (Ward-Beck XTM console) issue XTM.WBSps.ca#269 asks that video and ancillary data be probed all the time,
//! not only switched. Both sources are looked at, with no page open, ten times a second, through the MXL (Media
//! eXchange Layer) SDK (Software Development Kit) service (`MxlSdk::picture_probe`).
//!
//! Why a separate file and thread: a look may be a call to another process; it must not hold the audio thread.

use crate::engine::{Condition, Rules, Side, CONDITIONS};
use crate::{lock, SourceFlows};
use std::time::{Duration, Instant};
use wbs_fault_detectors::Hold;
use wbs_plugin::services::PictureProbe;

/// The time between two looks.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// A head that stands still this long is a stopped writer (longer than a grain of any frame rate, and than two looks).
const STALL: Duration = Duration::from_millis(500);

/// What the probes judged of one source.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Judged {
    /// true: the condition (in the order of `Condition::ALL`) is on and true; audio places are always false
    pub faults: [bool; CONDITIONS],
    /// the mean luma of the picture, per cent
    pub luma_percent: Option<f64>,
    /// why a picked flow cannot be probed ("" none)
    pub error: String,
}

/// The newest grain seen of one flow and when its head last moved.
#[derive(Default)]
struct Track {
    flow: String,
    last: Option<PictureProbe>,
    moved: Option<Instant>,
}

/// What one look at a flow says.
struct Look {
    /// the flow cannot be read, or its head stands still
    lost: bool,
    /// a new grain equal to the one before; None when there is no new grain to compare
    frozen: Option<bool>,
    luma_percent: Option<f64>,
}

impl Track {
    /// Takes the answer of one look at `flow` at `now`. Why: lost and frozen are told only between two looks.
    fn take(&mut self, flow: &str, answer: Result<PictureProbe, String>, now: Instant) -> Look {
        if self.flow != flow {
            *self = Track { flow: flow.to_string(), ..Track::default() };
        }
        let Ok(probe) = answer else {
            self.last = None;
            return Look { lost: true, frozen: None, luma_percent: None };
        };
        let new_grain = self.last.map(|last| (probe.head != last.head).then_some(probe.fingerprint == last.fingerprint));
        if new_grain != Some(None) {
            self.moved = Some(now);
        }
        self.last = Some(probe);
        let lost = self.moved.is_some_and(|moved| now.duration_since(moved) >= STALL);
        Look { lost, frozen: new_grain.flatten(), luma_percent: probe.luma_percent.filter(|_| !lost) }
    }
}

/// The probes of one source.
#[derive(Default)]
struct Monitor {
    video: Track,
    ancillary: Track,
    video_lost: Hold,
    black: Hold,
    frozen: Hold,
    ancillary_lost: Hold,
}

impl Monitor {
    /// Looks at the flows of one source after `seconds`. `read`: one look at a flow.
    fn step(&mut self, flows: &SourceFlows, rules: &Rules, now: Instant, seconds: f64, read: &dyn Fn(&str) -> Result<PictureProbe, String>) -> Judged {
        let mut judged = Judged::default();
        let mut fault = |hold: &mut Hold, condition: Condition, present: bool| {
            let rule = rules.rule(condition);
            hold.step(present, seconds, rule.hold_seconds, rules.clear_seconds);
            judged.faults[condition as usize] = hold.alarm && rule.on;
        };
        if flows.video.is_empty() {
            (self.video, self.video_lost, self.black, self.frozen) = Default::default();
        } else {
            let look = self.video.take(&flows.video, read(&flows.video), now);
            let dark = look.luma_percent.is_some_and(|luma| luma < rules.rule(Condition::Black).threshold);
            fault(&mut self.video_lost, Condition::VideoLost, look.lost);
            fault(&mut self.black, Condition::Black, dark);
            // between two grains nothing new is known: the hold neither runs nor clears
            if look.frozen.is_some() || look.lost {
                fault(&mut self.frozen, Condition::VideoFrozen, look.frozen == Some(true) && !look.lost);
            } else {
                judged.faults[Condition::VideoFrozen as usize] = self.frozen.alarm && rules.rule(Condition::VideoFrozen).on;
            }
            judged.luma_percent = look.luma_percent.map(|luma| (luma * 10.0).round() / 10.0);
        }
        if flows.ancillary.is_empty() {
            (self.ancillary, self.ancillary_lost) = Default::default();
        } else {
            let look = self.ancillary.take(&flows.ancillary, read(&flows.ancillary), now);
            let rule = rules.rule(Condition::AncillaryLost);
            self.ancillary_lost.step(look.lost, seconds, rule.hold_seconds, rules.clear_seconds);
            judged.faults[Condition::AncillaryLost as usize] = self.ancillary_lost.alarm && rule.on;
        }
        judged
    }
}

/// The probes of both sources between two looks.
pub struct Prober {
    monitors: [Monitor; 2],
    last: Instant,
}

impl Prober {
    pub fn new(now: Instant) -> Prober {
        Prober { monitors: Default::default(), last: now }
    }

    /// One look at both sources at `now` through `read`; `loaded`: false when nothing can read grain flows.
    /// Why: the thread gives it the SDK; the tests give it stand-ins.
    pub fn step(&mut self, now: Instant, loaded: bool, read: &dyn Fn(&str) -> Result<PictureProbe, String>) {
        let seconds = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        let (sources, rules) = {
            let state = lock();
            (state.configuration.sources.clone(), state.configuration.rules.clone())
        };
        let judged: [Judged; 2] = std::array::from_fn(|index| {
            let flows = &sources[index];
            if loaded {
                return self.monitors[index].step(flows, &rules, now, seconds, read);
            }
            self.monitors[index] = Monitor::default();
            let wanted = !flows.video.is_empty() || !flows.ancillary.is_empty();
            let side = Side::BOTH[index].word().to_uppercase();
            Judged { error: if wanted { format!("{side}: video and ancillary data are not probed (no MXL SDK)") } else { String::new() }, ..Judged::default() }
        });
        lock().pictures = judged;
    }
}

/// Starts the thread. Why: the plugin's start calls it once.
pub fn start() {
    wbs_plugin::spawn_named("changeover-picture", || {
        let mut prober = Prober::new(Instant::now());
        while !wbs_common::is_shutting_down() {
            std::thread::sleep(LOOK_EVERY);
            let service = wbs_plugin::services::mxl_sdk();
            // with no picture picked, nothing is asked of the SDK
            let wanted = lock().configuration.sources.iter().any(|flows| !flows.video.is_empty() || !flows.ancillary.is_empty());
            prober.step(Instant::now(), wanted && service.sdk_loaded(), &|flow| service.picture_probe(flow));
        }
    });
}

#[cfg(test)]
#[path = "picture_tests.rs"]
mod tests;
