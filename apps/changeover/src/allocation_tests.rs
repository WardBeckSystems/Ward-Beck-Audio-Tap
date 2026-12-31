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
