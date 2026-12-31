// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the alignment of two members.

use super::*;
use crate::tests::{operator, Folder};
use crate::Source;
use serde_json::json;

const FIRST: &str = "019b7212-0000-7000-8000-000000000031";
const SECOND: &str = "019b7212-0000-7000-8000-000000000032";
const HOUR: i64 = 48_000 * 3600;

/// Two members with the forms that their files would have. A form is (sample rate, channels, samples, samples of the day).
fn pair_of(folder: &Folder, forms: [(i64, i64, i64, Option<i64>); 2]) -> (Store, String) {
    let store = folder.store();
    for (uuid, (sample_rate, channels, samples, start)) in [FIRST, SECOND].into_iter().zip(forms) {
        store.register_asset(uuid).unwrap();
        let mut form = json!({"audio": {"name": "PCM", "sampling_rate": sample_rate, "channels": channels}, "duration": {"units": samples, "rate": sample_rate}});
        if let Some(start) = start {
            form["start"] = json!({"units": start, "rate": sample_rate});
        }
        store.add(uuid, "formats", &form, &crate::Edit::by_system(Source::of("file"))).unwrap();
    }
    let stack = serde_json::from_value(json!({"members": [{"uuid": FIRST, "role": "take"}, {"uuid": SECOND, "role": "mix"}]})).unwrap();
    let stack = store.save_stack(&stack, &operator()).unwrap()["uuid"].as_str().unwrap().to_string();
    (store, stack)
}

fn ask(store: &Store, stack: &str, offset: Option<i64>, by: Option<AlignedBy>) -> Result<Comparison> {
    store.compare_in_stack(&Pair { stack: stack.into(), first: FIRST.into(), second: SECOND.into(), offset, by })
}

#[track_caller]
fn refusal(result: Result<Comparison>, reason: &str) {
    match result {
        Err(Error::Conflict(told)) => assert!(told.contains(reason), "{told}"),
        other => panic!("{other:?}"),
    }
}

/// Gives the first and the last sample of both, and what is left out of them.
fn parts(comparison: &Comparison) -> [(i64, i64, i64, i64); 2] {
    [&comparison.first, &comparison.second].map(|side| (side.first_sample, side.last_sample, side.left_out_before, side.left_out_after))
}

#[test]
fn another_start_and_another_length_compare_the_part_that_both_have() {
    let folder = Folder::new("compare");
    let (store, stack) = pair_of(&folder, [(48_000, 2, 100_000, Some(HOUR)), (48_000, 1, 50_000, Some(HOUR + 30_000))]);
    let later = ask(&store, &stack, None, None).unwrap();
    assert_eq!((later.aligned_by, later.offset, later.samples), (AlignedBy::Timecode, 30_000, 50_000));
    assert_eq!(parts(&later), [(30_000, 79_999, 30_000, 20_000), (0, 49_999, 0, 0)]);
    assert!(later.notes.len() == 2 && later.notes[0].contains("2 channels and the second 1"), "{:?}", later.notes);
    // The other way round is the same, with the other sign.
    let turned = store.compare_in_stack(&Pair { stack: stack.clone(), first: SECOND.into(), second: FIRST.into(), offset: None, by: None }).unwrap();
    assert_eq!((turned.offset, &turned.first, &turned.second), (-30_000, &later.second, &later.first));
    // An offset in the question goes before the timecode.
    let given = ask(&store, &stack, Some(-10_000), None).unwrap();
    assert_eq!((given.aligned_by, parts(&given)), (AlignedBy::Offset, [(0, 39_999, 0, 60_000), (10_000, 49_999, 10_000, 0)]));
    refusal(ask(&store, &stack, Some(100_000), None), "no part in common: 0 samples");
    refusal(ask(&store, &stack, Some(-50_001), None), "no part in common: 1 samples");
    assert_eq!(ask(&store, &stack, Some(99_999), None).unwrap().samples, 1);
    for (offset, by) in [(Some(i64::MAX), None), (Some(1), Some(AlignedBy::Timecode)), (None, Some(AlignedBy::Offset))] {
        assert!(matches!(ask(&store, &stack, offset, by), Err(Error::Refused(_))));
    }
}

#[test]
fn the_places_of_a_person_go_before_the_timecode() {
    let folder = Folder::new("compare-places");
    let (store, stack) = pair_of(&folder, [(48_000, 2, 100_000, Some(HOUR)), (48_000, 2, 100_000, Some(HOUR + 30_000))]);
    refusal(ask(&store, &stack, None, Some(AlignedBy::Place)), "neither has a place");
    store.place_in_stack(&stack, FIRST, Some(1_000), &operator()).unwrap();
    // The person corrected one of them: the timecode is not taken in its place without a word.
    refusal(ask(&store, &stack, None, None), "set both, or compare by the timecode");
    store.place_in_stack(&stack, SECOND, Some(1_007), &operator()).unwrap();
    let placed = ask(&store, &stack, None, None).unwrap();
    assert_eq!((placed.aligned_by, placed.offset), (AlignedBy::Place, 7));
    assert_eq!(ask(&store, &stack, None, Some(AlignedBy::Timecode)).unwrap().offset, 30_000);
}

#[test]
fn what_cannot_be_compared_says_why() {
    let other_rate = Folder::new("compare-rate");
    let (store, stack) = pair_of(&other_rate, [(48_000, 2, 100, Some(HOUR)), (44_100, 2, 100, Some(HOUR))]);
    refusal(ask(&store, &stack, Some(0), None), "sample rates are not converted");
    let no_timecode = Folder::new("compare-timecode");
    let (store, stack) = pair_of(&no_timecode, [(48_000, 2, 100, Some(HOUR)), (48_000, 2, 100, None)]);
    refusal(ask(&store, &stack, None, None), "has no timecode");
    assert_eq!(ask(&store, &stack, Some(0), None).unwrap().samples, 100);
    let apart = Folder::new("compare-apart");
    let (store, stack) = pair_of(&apart, [(48_000, 2, 100, Some(HOUR)), (48_000, 2, 100, Some(2 * HOUR))]);
    refusal(ask(&store, &stack, None, None), "no part in common");
    // The file was never read.
    let unknown = "019b7212-0000-7000-8000-000000000033";
    store.register_asset(unknown).unwrap();
    let members = json!({"uuid": stack, "members": [{"uuid": FIRST, "role": "take"}, {"uuid": unknown, "role": "take"}]});
    store.save_stack(&serde_json::from_value(members).unwrap(), &operator()).unwrap();
    let asked = |first: &str, second: &str| store.compare_in_stack(&Pair { stack: stack.clone(), first: first.into(), second: second.into(), offset: None, by: None });
    refusal(asked(FIRST, unknown), "does not know the length");
    assert!(matches!(asked(FIRST, SECOND), Err(Error::NotFound(_))), "it left the stack");
    assert!(matches!(asked(FIRST, FIRST), Err(Error::Refused(_))));
}

#[test]
fn a_take_over_midnight_and_a_timecode_of_zero_are_told() {
    let folder = Folder::new("compare-midnight");
    let day = 24 * HOUR;
    let (store, stack) = pair_of(&folder, [(48_000, 2, 100_000, Some(day - 50_000)), (48_000, 2, 100_000, Some(0))]);
    let night = ask(&store, &stack, None, None).unwrap();
    assert_eq!((night.offset, parts(&night)), (50_000, [(50_000, 99_999, 50_000, 0), (0, 49_999, 0, 50_000)]));
    assert!(night.notes[0].contains("00:00:00:00") && night.notes[1].contains("midnight"), "{:?}", night.notes);
    let turned = store.compare_in_stack(&Pair { stack, first: SECOND.into(), second: FIRST.into(), offset: None, by: None }).unwrap();
    assert_eq!(turned.offset, -50_000);
}
