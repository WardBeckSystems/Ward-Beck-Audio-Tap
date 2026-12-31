// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of groups.rs: a dead main programme is found while the description still sounds, and a silent description
//! takes nothing (WardBeckSystems/WBSps.ca-Site-building-tools#168).

use super::*;
use crate::engine::{Condition, ReturnMode, Selector, Side};
use wbs_audio_groups::{Group, Layout};

const RATE: f64 = 48_000.0;
/// The frames of one read: 50 milliseconds, as the worker does.
const READ: usize = 2400;

/// The flow of the tests: 5.1 main programme, its stereo version, the described video in stereo.
fn map() -> AudioGroups {
    let group = |content, layout, first_channel| Group { language: Some("en-CA".into()), ..Group::new(content, layout, first_channel) };
    let map = AudioGroups::new(10, vec![group(Content::Primary, Layout::try_from("51".to_string()).unwrap(), 1), group(Content::Primary, Layout::try_from("ST".to_string()).unwrap(), 7), group(Content::DescriptiveVideo, Layout::try_from("ST".to_string()).unwrap(), 9)]);
    map.check().expect("a valid map");
    map
}

/// One read of a 1 kilohertz tone at -18 dBFS (decibels relative to full scale) in the channels of `sounding`, and
/// silence in the others.
fn read(sounding: std::ops::Range<usize>, start: usize) -> Vec<Vec<f32>> {
    let tone: Vec<f32> = (start..start + READ).map(|sample| (0.125 * (std::f64::consts::TAU * 1000.0 * sample as f64 / RATE).sin()) as f32).collect();
    (0..10).map(|channel| if sounding.contains(&channel) { tone.clone() } else { vec![0.0; READ] }).collect()
}

/// What one source is judged to be after `seconds` of sound in the channels of `sounding`: as one flow, and by its groups.
fn judged(sounding: std::ops::Range<usize>, seconds: usize, spans: &Spans) -> ([bool; CONDITIONS], Option<[bool; CONDITIONS]>, [[bool; CONDITIONS]; MOST_GROUPS]) {
    let (rules, mut whole, mut groups) = (Rules::default(), Monitor::default(), GroupMonitors::default());
    for start in (0..seconds * RATE as usize).step_by(READ) {
        // All sounds for the first two seconds: each detector starts healthy.
        let planar = read(if start < 2 * RATE as usize { 0..10 } else { sounding.clone() }, start);
        whole.feed(&rules, &planar, RATE);
        groups.feed(spans, &rules, &planar, RATE);
    }
    let faults_of_each = groups.faults_of_each(spans, &rules);
    (whole.faults(&rules), faults_of_source(spans, &faults_of_each), faults_of_each)
}

#[test]
fn the_map_gives_the_channels_and_the_groups_that_decide() {
    let spans = Spans::of(Some(&map()));
    assert_eq!(spans.list(), [Span { first: 0, count: 6, decides: true }, Span { first: 6, count: 2, decides: true }, Span { first: 8, count: 2, decides: false }]);
    assert!(Spans::of(None).list().is_empty());
    // No main programme in the map: each group decides but the one that is silent on purpose.
    let no_primary = AudioGroups::new(4, vec![Group { language: Some("fr-CA".into()), ..Group::new(Content::DescriptiveVideo, Layout::try_from("ST".to_string()).unwrap(), 1) }, Group::new(Content::Silence, Layout::try_from("ST".to_string()).unwrap(), 3)]);
    no_primary.check().expect("a valid map");
    assert_eq!(Spans::of(Some(&no_primary)).list().iter().map(|span| span.decides).collect::<Vec<_>>(), [true, false]);
}

/// The main programme dies and the description sounds on: the flow as one is healthy, the groups say silence, and the
/// changeover takes SECONDARY.
#[test]
fn a_dead_main_programme_is_found_while_the_description_still_sounds() {
    let spans = Spans::of(Some(&map()));
    let (whole, by_groups, each) = judged(8..10, 8, &spans);
    assert_eq!(whole, [false; CONDITIONS], "as one flow, the source looks healthy");
    let by_groups = by_groups.expect("there is a map");
    assert!(by_groups[Condition::Silence as usize], "the main programme is silent");
    assert!(each[0][Condition::Silence as usize] && each[1][Condition::Silence as usize] && !each[2][Condition::Silence as usize]);

    let rules = Rules::default();
    let (healthy, _, _) = judged(0..10, 8, &spans);
    let mut selector = Selector::default();
    selector.automatic = true;
    assert_eq!(selector.step([rules.severity(&whole), rules.severity(&healthy)], 0.05, ReturnMode::Manual, 10.0), None, "with no map nothing is taken");
    assert_eq!(selector.step([rules.severity(&by_groups), rules.severity(&healthy)], 0.05, ReturnMode::Manual, 10.0), Some(Side::Secondary));
}

/// Only the stereo version of the main programme dies: that is a fault of the source too.
#[test]
fn one_dead_group_of_the_main_programme_is_a_fault() {
    let spans = Spans::of(Some(&map()));
    let (_, by_groups, each) = judged(0..6, 8, &spans);
    assert!(by_groups.unwrap()[Condition::Silence as usize]);
    assert!(!each[0][Condition::Silence as usize] && each[1][Condition::Silence as usize]);
}

/// The description is silent, as it is most of the time: shown, and no fault of the source.
#[test]
fn a_silent_description_takes_nothing() {
    let spans = Spans::of(Some(&map()));
    let (_, by_groups, each) = judged(0..8, 8, &spans);
    assert_eq!(by_groups, Some([false; CONDITIONS]));
    assert!(each[2][Condition::Silence as usize], "the silence of the description is shown");
}

/// A flow that is narrower than the map: the group that it does not have is lost.
#[test]
fn a_group_that_the_flow_does_not_have_is_lost() {
    let (spans, rules, mut groups) = (Spans::of(Some(&map())), Rules::default(), GroupMonitors::default());
    for start in (0..2 * RATE as usize).step_by(READ) {
        groups.feed(&spans, &rules, &read(0..10, start)[..8], RATE);
    }
    let each = groups.faults_of_each(&spans, &rules);
    assert!(each[2][Condition::Lost as usize] && !each[0][Condition::Lost as usize]);
    assert_eq!(faults_of_source(&spans, &each), Some([false; CONDITIONS]), "the description does not decide");
}
