// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Each group of a map to an output of its own (WardBeckSystems/WBSps.ca-Site-building-tools#168).

use wbs_audio_groups::AudioGroups;

/// The record of version 1: 5.1 and stereo main programme, described video, a mono voice, a private mono, four silent.
const MAP: &str = include_str!("records/version-1.json");

fn routed(first_output: usize, output_count: usize, output_channels: usize, only: Option<&[usize]>) -> (Vec<(usize, String, usize, Vec<u16>)>, Vec<(usize, String)>) {
    let plan = AudioGroups::read(MAP).unwrap().outputs(first_output, output_count, output_channels, only).unwrap();
    (plan.routed.into_iter().map(|group| (group.group, group.name, group.output, group.tracks)).collect(), plan.not_routed.into_iter().map(|group| (group.group, group.reason)).collect())
}

#[test]
fn each_group_has_its_own_output_and_its_own_tracks() {
    let (routed, not_routed) = routed(1, 4, 2, None);
    assert_eq!(
        routed,
        [(2, "PRM.ST.en-CA".to_string(), 1, vec![7, 8]), (3, "DV.ST.en-CA".to_string(), 2, vec![9, 10]), (4, "VI.M.fr-CA".to_string(), 3, vec![11]), (5, "x-EFX2.M".to_string(), 4, vec![12])]
    );
    assert_eq!(not_routed, [(1, "it has 6 channels and an output has 2; nothing is mixed down".to_string()), (6, "it is silent on purpose".to_string())]);
}

#[test]
fn wide_outputs_take_the_wide_group_and_the_outputs_end() {
    let (routed, not_routed) = routed(3, 2, 6, None);
    assert_eq!(routed.iter().map(|group| (group.0, group.2, group.3.clone())).collect::<Vec<_>>(), [(1, 3, vec![1, 2, 3, 4, 5, 6]), (2, 4, vec![7, 8])]);
    assert_eq!(not_routed[0], (3, "no output is left: there are 2".to_string()));
    assert_eq!(not_routed.len(), 4);
}

#[test]
fn only_the_groups_that_are_wanted_are_looked_at() {
    let (routed, not_routed) = routed(2, 3, 2, Some(&[3, 2]));
    assert_eq!(routed.iter().map(|group| (group.0, group.2)).collect::<Vec<_>>(), [(2, 2), (3, 3)], "in the order of the map");
    assert!(not_routed.is_empty());
    let refusal = AudioGroups::read(MAP).unwrap().outputs(1, 4, 2, Some(&[7])).unwrap_err();
    assert_eq!(refusal.to_string().contains("the map has no group 7; it has 6"), true, "{refusal}");
}
