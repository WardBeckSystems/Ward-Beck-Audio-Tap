// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Each audio group of one recording is heard at a player of its own, by the declared map of its groups
//! (WardBeckSystems/WBSps.ca-Site-building-tools#168).

use super::*;
use wbs_audio_groups::AudioGroups;

/// A recording of six tracks: the main programme in stereo, the described video in stereo, a mono voice, and a track
/// that is silent on purpose.
const MAP: &str = r#"{"schema": "wbs-audio-groups/1", "channel_count": 6, "groups": [
    {"content": "PRM", "layout": "ST", "language": "en-CA", "use": "FCMP", "first_channel": 1, "channel_count": 2},
    {"content": "DV", "layout": "ST", "language": "en-CA", "first_channel": 3, "channel_count": 2},
    {"content": "VI", "layout": "M", "language": "fr-CA", "use": "SING", "first_channel": 5, "channel_count": 1},
    {"content": "MOS", "layout": "M", "first_channel": 6, "channel_count": 1}]}"#;

#[test]
fn each_group_of_the_map_is_heard_at_its_own_player() {
    let (_, identifier) = record(6, 20_000);
    let plan = AudioGroups::read(MAP).unwrap().outputs(1, PLAYERS, 2, None).unwrap();
    assert_eq!(plan.routed.iter().map(|group| (group.name.as_str(), group.output)).collect::<Vec<_>>(), [("PRM.ST.en-CA", 1), ("DV.ST.en-CA", 2), ("VI.M.fr-CA", 3)]);
    assert_eq!(plan.not_routed.len(), 1, "the track that is silent on purpose has no player");

    let mut rig = Rig::new();
    for group in &plan.routed {
        rig.load(group.output, &Request { tracks: Some(group.tracks.clone()), ..Request::recording(identifier) });
    }
    rig.forget();
    let players: Vec<usize> = plan.routed.iter().map(|group| group.output).collect();
    rig.bank.play(&players).unwrap();
    rig.run(30_000);

    // The tracks of each group, counted from 0, at the two sides of its player. The mono voice is at both sides.
    for (place, sides) in [[0, 1], [2, 3], [4, 4]].into_iter().enumerate() {
        let expected: Vec<[f64; 2]> = (0..20_000).map(|position| sides.map(|track| sample(track, position))).collect();
        assert_same(sounding(&rig.take(place)), &expected);
    }
}
