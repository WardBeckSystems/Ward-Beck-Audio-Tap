// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The proof that a warm pass of the changeover allocates nothing, frees nothing and opens no file, also in the pass that
//! takes the other source by itself; and what comes one look of the opener thread later
//! (WardBeckSystems/WBSps.ca-Site-building-tools#64). The looks run between the passes, not counted.

use super::recording_tests::{source_name, Studio};
use crate::engine::Side;
use crate::{lock, TEST_STATE};
use serde_json::json;
use wbs_pass_proof::{watch, Counting, Found, TestClock};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn alone() -> std::sync::MutexGuard<'static, ()> {
    TEST_STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Checks `passes` passes, each by itself.
fn check(studio: &mut Studio, passes: usize, when: &str) {
    for pass in 0..passes {
        studio.feed();
        let found = watch(|| {
            studio.worker.pass_at(TestClock::now());
        });
        assert_eq!(found, Found::NOTHING, "{when}, pass {pass}");
        studio.look();
    }
}

/// Takes both sources, with SECONDARY 6 channels wide.
fn two_sources() -> Studio {
    let mut studio = Studio::new();
    studio.post(json!({"source": "primary", "audio": source_name(0)}));
    studio.post(json!({"source": "secondary", "audio": source_name(2)}));
    studio.post(json!({"take": "primary"}));
    studio.run(200);
    studio
}

#[test]
fn a_warm_pass_allocates_nothing_and_opens_no_file() {
    let _alone = alone();
    let mut studio = two_sources();
    check(&mut studio, 100, "with two sources");
    studio.post(json!({"take": "secondary"}));
    check(&mut studio, 120, "in a cross-fade");
    studio.post(json!({"take": "primary"}));
    studio.post(json!({"mode": "automatic", "return": "automatic", "return_hold_s": 1}));
    studio.runs[0] = false;
    check(&mut studio, 200, "while PRIMARY is lost and SECONDARY is taken");
    assert_eq!(lock().selector.active, Side::Secondary);
    studio.runs[0] = true;
    check(&mut studio, 500, "while PRIMARY comes back");
    assert_eq!(lock().selector.active, Side::Primary);
}

/// PRIMARY is made again by its writer while it is on air: SECONDARY is not taken, the output has no gap, and PRIMARY
/// comes back with its new width, one look later.
#[test]
fn a_source_that_is_made_again_comes_back_with_no_take() {
    let _alone = alone();
    let mut studio = two_sources();
    studio.post(json!({"mode": "automatic", "condition": "lost", "hold_s": 0}));
    studio.run(20);
    let written = || crate::clerk::output().as_ref().map(|flow| (flow.write_head(), flow.channel_count)).unwrap();
    let (before, width) = written();
    assert_eq!(width, 2);
    studio.make_again(0, 4);
    for _pass in 0..3 {
        studio.feed();
        studio.worker.pass_at(TestClock::now());
    }
    assert!(studio.worker.inputs[0].reader.is_none() && !lock().seen[0].is_open);
    assert_eq!(written().0, before + 3 * 240, "a block in each pass");
    studio.look();
    studio.run(5);
    assert_eq!((lock().seen[0].channels, written().1), (4, 4), "the output follows the width");
    assert_eq!(lock().selector.active, Side::Primary, "that was no lost stream");
    assert_eq!(crate::status()["sources"]["primary"]["label"], format!("NAME {}", source_name(0)));
}

/// An automatic take is on air in its own pass; the file and the tallies follow with the next look.
#[test]
fn an_automatic_take_is_saved_and_shown_after_it() {
    let _alone = alone();
    let mut studio = two_sources();
    studio.post(json!({"mode": "automatic"}));
    studio.runs[0] = false;
    while lock().selector.active == Side::Primary {
        studio.feed();
        studio.worker.pass_at(TestClock::now());
    }
    let saved = || std::fs::read_to_string(crate::save_path()).unwrap();
    let tally = || wbs_tally::value("changeover/secondary");
    assert!(saved().contains(r#""active":"primary""#) && tally() == Some(json!(false)));
    studio.run(2);
    assert!(saved().contains(r#""active":"secondary""#) && tally() == Some(json!(true)));
}

/// A flow that is not there: the text comes with the answer of the opener thread, not before, and goes with the flow.
#[test]
fn a_missing_source_is_told_and_forgotten() {
    let _alone = alone();
    let mut studio = Studio::new();
    crate::post(json!({"source": "primary", "audio": "not-there"}).as_object().unwrap()).unwrap();
    studio.worker.pass_at(TestClock::now());
    assert_eq!(crate::status()["error"], "");
    studio.settle();
    assert_eq!(crate::status()["error"], "PRIMARY: not-there not open (48 kHz audio only)");
    studio.post(json!({"source": "primary", "audio": source_name(0)}));
    assert_eq!(crate::status()["error"], "");
}

/// The map of the groups says that the main programme is in channels 3 and 4. PRIMARY has two channels, which sound:
/// judged as one flow it is healthy. With the map its main programme is lost, and the wider SECONDARY, which has it, is
/// taken (WardBeckSystems/WBSps.ca-Site-building-tools#168). A warm pass with a map allocates nothing.
#[test]
fn the_groups_of_the_main_programme_decide_the_take() {
    let _alone = alone();
    let mut studio = two_sources();
    studio.post(json!({"mode": "automatic"}));
    studio.run(400);
    assert_eq!(lock().selector.active, Side::Primary, "as one flow, PRIMARY is healthy");
    let group = |content: &str, first_channel: u64| json!({"content": content, "layout": "ST", "language": "en-CA", "first_channel": first_channel, "channel_count": 2});
    let map = json!({"schema": "wbs-audio-groups/1", "channel_count": 6, "groups": [group("DV", 1), group("PRM", 3), group("HI", 5)]});
    studio.post(json!({"groups": map}));
    // The detectors of the groups are new: they take their memory in the first passes, as those of a new flow do.
    studio.run(400);
    assert_eq!(lock().selector.active, Side::Secondary, "the main programme is not in PRIMARY");
    check(&mut studio, 100, "with a map of the groups");
    let status = crate::status();
    let groups = &status["sources"]["primary"]["groups"];
    assert_eq!((&groups[0]["name"], &groups[0]["decides"], &groups[0]["faults"]["lost"]), (&json!("DV.ST.en-CA"), &json!(false), &json!(false)));
    assert_eq!((&groups[1]["name"], &groups[1]["decides"], &groups[1]["faults"]["lost"]), (&json!("PRM.ST.en-CA"), &json!(true), &json!(true)));
    assert_eq!(status["sources"]["secondary"]["groups"][1]["faults"]["lost"], false);
    assert!(std::fs::read_to_string(crate::save_path()).unwrap().contains(r#""content":"PRM""#), "the map is saved");
    // The map taken off: the flow is judged as one again.
    studio.post(json!({"groups": null}));
    assert_eq!(crate::status()["sources"]["primary"]["groups"], json!([]));
    assert!(crate::post(json!({"groups": {"schema": "wbs-audio-groups/1", "channel_count": 2, "groups": []}}).as_object().unwrap()).is_err(), "a map that is not valid is refused");
}
