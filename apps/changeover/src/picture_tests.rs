// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of picture.rs: each picture condition on a stand-in flow.

use super::*;
use std::cell::Cell;

/// Runs `seconds` of looks at one video and one ancillary data flow; `answer` gives each look by its number.
struct Run {
    monitor: Monitor,
    rules: Rules,
    at: Instant,
    look: Cell<u64>,
}

impl Run {
    fn new() -> Run {
        let mut rules = Rules::default();
        rules.each.iter_mut().for_each(|rule| rule.on = true);
        Run { monitor: Monitor::default(), rules, at: Instant::now(), look: Cell::new(0) }
    }

    fn words(&mut self, seconds: f64, answer: impl Fn(&str, u64) -> Result<PictureProbe, String>) -> Vec<&'static str> {
        let flows = SourceFlows { video: "video".into(), ancillary: "ancillary".into(), ..SourceFlows::default() };
        let mut judged = Judged::default();
        for _ in 0..(seconds * 10.0).round() as usize {
            self.at += LOOK_EVERY;
            self.look.set(self.look.get() + 1);
            let number = self.look.get();
            judged = self.monitor.step(&flows, &self.rules, self.at, 0.1, &|flow| answer(flow, number));
        }
        Condition::ALL.into_iter().filter(|&condition| judged.faults[condition as usize]).map(Condition::word).collect()
    }
}

/// A healthy flow: a new, different grain at each look.
fn moving(_flow: &str, number: u64) -> Result<PictureProbe, String> {
    Ok(PictureProbe { head: number, luma_percent: Some(40.0), fingerprint: number })
}

#[test]
fn a_moving_picture_has_no_fault() {
    assert!(Run::new().words(20.0, moving).is_empty());
}

#[test]
fn black_frozen_and_lost_each_trigger_after_their_hold_and_clear() {
    let mut run = Run::new();
    run.words(1.0, moving);
    let black = |_: &str, number: u64| Ok(PictureProbe { head: number, luma_percent: Some(0.4), fingerprint: number });
    assert!(run.words(1.5, black).is_empty(), "under the hold");
    assert_eq!(run.words(1.0, black), ["black"]);
    assert!(run.words(1.5, moving).is_empty());

    let held = |_: &str, number: u64| Ok(PictureProbe { head: number, luma_percent: Some(40.0), fingerprint: 7 });
    assert!(run.words(4.0, held).is_empty(), "under the hold");
    assert_eq!(run.words(2.0, held), ["video_frozen"]);
    assert!(run.words(1.5, moving).is_empty());

    let stopped = |_: &str, _: u64| Ok(PictureProbe { head: 3, luma_percent: Some(40.0), fingerprint: 3 });
    assert!(run.words(0.4, stopped).is_empty());
    assert_eq!(run.words(3.0, stopped), ["video_lost", "ancillary_lost"], "a stopped writer is lost, not frozen");
    assert!(run.words(2.0, moving).is_empty());

    assert_eq!(run.words(3.0, |_, _| Err("gone".into())), ["video_lost", "ancillary_lost"]);
}

/// A flow with a grain every other look (a low frame rate) is neither lost nor cleared of a freeze between grains.
#[test]
fn a_slow_flow_keeps_its_freeze_between_two_grains() {
    let mut run = Run::new();
    let slow_held = |_: &str, number: u64| Ok(PictureProbe { head: number / 3, luma_percent: Some(40.0), fingerprint: 7 });
    assert_eq!(run.words(30.0, slow_held), ["video_frozen"]);
}

#[test]
fn a_condition_that_is_off_and_a_flow_that_is_not_picked_stay_quiet() {
    let mut run = Run::new();
    run.rules.each.iter_mut().for_each(|rule| rule.on = false);
    assert!(run.words(10.0, |_, _| Err("gone".into())).is_empty());
    let judged = Monitor::default().step(&SourceFlows::default(), &Rules::default(), Instant::now(), 100.0, &|_| Err("gone".into()));
    assert_eq!(judged, Judged::default());
}
