// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of engine.rs: each condition on a generated test signal, the selection, and no click in any transition.

use super::*;

const RATE: f64 = 48_000.0;

/// `seconds` of a 1 kilohertz sine at `level_decibels` dBFS.
fn tone(level_decibels: f64, seconds: f64) -> Vec<f32> {
    let amplitude = 10f64.powf(level_decibels / 20.0);
    (0..(seconds * RATE) as usize).map(|sample| (amplitude * (std::f64::consts::TAU * 1000.0 * sample as f64 / RATE).sin()) as f32).collect()
}

/// Feeds `planar` in reads of 50 milliseconds, as the worker does.
fn feed(monitor: &mut Monitor, rules: &Rules, planar: &[Vec<f32>]) {
    for start in (0..planar[0].len()).step_by(2400) {
        let block: Vec<Vec<f32>> = planar.iter().map(|channel| channel[start..(start + 2400).min(channel.len())].to_vec()).collect();
        monitor.feed(rules, &block, RATE);
    }
}

fn true_words(monitor: &Monitor, rules: &Rules) -> Vec<&'static str> {
    Condition::ALL.into_iter().zip(monitor.faults(rules)).filter(|(_, on)| *on).map(|(condition, _)| condition.word()).collect()
}

fn all_on() -> Rules {
    let mut rules = Rules::default();
    rules.each.iter_mut().for_each(|rule| rule.on = true);
    rules
}

/// The conditions that are true after `seconds` of good tone and then `signal`.
fn after(signal: Vec<Vec<f32>>) -> Vec<&'static str> {
    let (rules, mut monitor) = (all_on(), Monitor::default());
    let good = vec![tone(-18.0, 2.0); 2];
    feed(&mut monitor, &rules, &good);
    assert!(true_words(&monitor, &rules).is_empty(), "good tone is healthy");
    feed(&mut monitor, &rules, &signal);
    true_words(&monitor, &rules)
}

#[test]
fn silence_triggers_silence_and_low_level() {
    assert_eq!(after(vec![vec![0.0; 12 * RATE as usize]; 2]), ["silence", "low_level"]);
}

#[test]
fn a_quiet_tone_triggers_low_level_only() {
    assert_eq!(after(vec![tone(-50.0, 12.0); 2]), ["low_level"]);
}

#[test]
fn a_held_value_triggers_frozen() {
    assert_eq!(after(vec![vec![0.25; 2 * RATE as usize]; 2]), ["frozen"]);
}

#[test]
fn a_full_scale_tone_triggers_clipping() {
    let loud: Vec<f32> = tone(6.0, 3.0).into_iter().map(|sample| sample.clamp(-1.0, 1.0)).collect();
    assert_eq!(after(vec![loud; 2]), ["clipping"]);
}

#[test]
fn an_inverted_channel_triggers_phase() {
    let left = tone(-18.0, 4.0);
    let right = left.iter().map(|sample| -sample).collect();
    assert_eq!(after(vec![left, right]), ["phase"]);
}

#[test]
fn a_lost_stream_triggers_lost_after_its_hold_and_clears() {
    let (rules, mut monitor) = (Rules::default(), Monitor::default());
    feed(&mut monitor, &rules, &[tone(-18.0, 1.0)]);
    monitor.idle(&rules, 0.4);
    assert!(true_words(&monitor, &rules).is_empty(), "under the hold");
    monitor.idle(&rules, 0.2);
    assert_eq!(true_words(&monitor, &rules), ["lost"]);
    feed(&mut monitor, &rules, &[tone(-18.0, 2.0)]);
    assert!(true_words(&monitor, &rules).is_empty());
}

#[test]
fn a_condition_switched_off_is_never_true_and_priority_sets_the_severity() {
    let mut rules = Rules::default();
    let faults = [false, true, false, false, false, true];
    assert_eq!(rules.severity(&faults), 5, "silence, second of six");
    rules.priority = [Condition::Phase, Condition::Lost, Condition::Silence, Condition::Frozen, Condition::LowLevel, Condition::Clipping];
    assert_eq!(rules.severity(&faults), 6);
    assert_eq!(rules.severity(&[false; CONDITIONS]), 0);
}

#[test]
fn automatic_takes_the_better_source_and_returns_only_as_set() {
    let run = |mode| {
        let mut selector = Selector { automatic: true, ..Selector::default() };
        assert_eq!(selector.step([0, 0], 1.0, mode, 5.0), None);
        assert_eq!(selector.step([6, 6], 1.0, mode, 5.0), None, "no better source");
        assert_eq!(selector.step([6, 0], 1.0, mode, 5.0), Some(Side::Secondary));
        assert_eq!(selector.step([0, 0], 4.0, mode, 5.0), None, "under the return hold");
        (selector.step([0, 0], 1.0, mode, 5.0), selector)
    };
    assert_eq!(run(ReturnMode::Automatic).0, Some(Side::Primary));
    let (taken, mut manual) = run(ReturnMode::Manual);
    assert!(taken.is_none() && manual.return_ready);
    assert_eq!(manual.step([0, 6], 0.1, ReturnMode::Manual, 5.0), Some(Side::Primary), "SECONDARY failed");
    let (taken, mut none) = run(ReturnMode::None);
    assert!(taken.is_none());
    assert_eq!(none.step([0, 6], 0.1, ReturnMode::None, 5.0), None);
}

#[test]
fn manual_never_takes_and_no_source_is_never_taken() {
    let mut selector = Selector::default();
    assert_eq!(selector.step([6, 0], 10.0, ReturnMode::Automatic, 0.0), None);
    selector.automatic = true;
    assert_eq!(selector.step([6, NO_SOURCE], 10.0, ReturnMode::Automatic, 0.0), None);
}

/// Two sources in opposite directions (+0.5 and −0.5): the largest step between two output samples is the ramp's own.
#[test]
fn cut_fade_and_cross_fade_do_not_click() {
    for (transition, seconds) in [(Transition::Cut, CUT_SECONDS), (Transition::Fade, 0.2), (Transition::CrossFade, 0.2)] {
        let ramp = (seconds * RATE) as f32;
        let frames = ramp as usize + 100;
        let sources = [vec![vec![0.5; frames]], vec![vec![-0.5; frames]]];
        let mut gains = Gains::new(Side::Primary);
        let out = gains.mix(&sources, 2, frames, Side::Secondary, transition, ramp);
        assert_eq!(out.len(), 2);
        let mut last = 0.5;
        let mut largest = 0f64;
        for &sample in &out[1] {
            largest = largest.max((sample - last).abs());
            last = sample;
        }
        assert!(largest <= 1.0 / f64::from(ramp) + 1e-6, "{transition:?}: step {largest}");
        assert!((last + 0.5).abs() < 1e-6, "{transition:?} ends on SECONDARY");
    }
}

/// A take back in the middle of a fade goes on from the gains as they are.
#[test]
fn a_change_of_mind_in_a_fade_does_not_jump() {
    let mut gains = Gains::new(Side::Primary);
    let mut before = [1.0, 0.0];
    for sample in 0..3000 {
        let side = if sample < 700 { Side::Secondary } else { Side::Primary };
        let now = gains.next(side, Transition::Fade, 2000.0);
        assert!(now.iter().zip(before).all(|(now, before)| (now - before).abs() <= 0.0011), "sample {sample}");
        before = now;
    }
    assert_eq!(before, [1.0, 0.0]);
}
