// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The proof that a warm pass of a rack module allocates nothing, frees nothing and opens no file, and what comes one look
//! of the opener thread later (WardBeckSystems/WBSps.ca-Site-building-tools#64). The looks run between the passes, not
//! counted.

use super::recording_tests::{source_name, Rack, ONE_RACK};
use serde_json::json;
use std::sync::atomic::Ordering;
use wbs_insert_dsp::MODULES;
use wbs_pass_proof::{watch, Counting, Found};
use wbs_rackio::block_loop::BlockWorker;
use wbs_rackio::lock;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Gives the most that one of `passes` passes allocated, freed or opened.
fn most(rack: &mut Rack, passes: usize) -> Found {
    let mut most = Found::NOTHING;
    for _pass in 0..passes {
        rack.feed();
        let found = watch(|| {
            rack.worker.pass();
        });
        if found.allocations + found.releases + found.file_opens > most.allocations + most.releases + most.file_opens {
            most = found;
        }
        rack.look();
    }
    most
}

/// The models whose DSP (Digital Signal Processing) allocates, in its own repository: the M423 makes two lists of its taps
/// in each block, and the CM-14 one list of its bands each 0.1 seconds.
const ALLOCATING: [&str; 2] = ["M423", "CM-14"];

/// Each model of the racks, in and out, with the KEY where it has one.
#[test]
fn a_warm_pass_allocates_nothing_and_opens_no_file() {
    let _one = lock(&ONE_RACK);
    let mut allocating = Vec::new();
    for model in MODULES.iter().filter(|model| !ALLOCATING.contains(&model.id)) {
        let id = format!("{}.903", model.id);
        let is_keyed = lock(&Rack::new(&id, &source_name(0), "").module).insert.dsp.keyed();
        let mut rack = Rack::new(&id, &source_name(0), &if is_keyed { source_name(3) } else { String::new() });
        lock(&rack.module).key_decibels = 3.0;
        rack.run(20);
        let mut found = most(&mut rack, 40);
        if is_keyed {
            // and with the sidechain equaliser in: its copy and its filters are kept from pass to pass
            let band = json!({"shape": "bell", "frequency_hz": 1000, "gain_db": 6, "q": 1});
            rack.set_sidechain(json!({"on": true, "bands": [band, band]}));
            rack.run(20);
            let filtered = most(&mut rack, 40);
            if filtered != Found::NOTHING {
                found = filtered;
            }
        }
        lock(&rack.module).insert.on = false;
        rack.run(2);
        let found_out = most(&mut rack, 10);
        if (found, found_out) != (Found::NOTHING, Found::NOTHING) {
            allocating.push(format!("{}: in {found:?}, out {found_out:?}", model.id));
        }
    }
    assert!(allocating.is_empty(), "{}", allocating.join("\n"));
}

/// The passes after a change of letter of an equaliser (pair.rs): the insert that leaves runs on a block that the worker
/// keeps, and the audio thread does not free it when the fade is over.
#[test]
fn the_fade_after_a_change_of_letter_allocates_and_frees_nothing() {
    let _one = lock(&ONE_RACK);
    let mut rack = Rack::new("M462B.905", &source_name(0), "");
    // (the stop flag of a running thread, as `set_source` sets it: with none the change is direct)
    lock(&rack.module).stop = Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
    crate::pair::post("M462B.905", &rack.module, json!({"pair": {"A": {"lf_gain_db": 14.0}, "B": {"lf_gain_db": -14.0}}}).as_object().unwrap()).unwrap();
    rack.run(20);
    crate::pair::post("M462B.905", &rack.module, json!({"use": "B"}).as_object().unwrap()).unwrap();
    assert!(lock(&rack.module).leaving.is_some());
    assert_eq!(most(&mut rack, 40), Found::NOTHING);
    assert!(lock(&rack.module).leaving.as_ref().is_some_and(|leaving| leaving.is_over()), "over, and still there: a route takes it away");
}

/// Another number of WAYS comes one look later; the ways that stay have no gap.
#[test]
fn another_number_of_ways_leaves_no_gap_in_the_others() {
    let _one = lock(&ONE_RACK);
    let mut rack = Rack::new("M418.904", &source_name(0), "");
    rack.run(10);
    let ways = |rack: &Rack| lock(&rack.worker.link.ways).iter().map(|flow| (flow.flow_id.clone(), flow.write_sequence())).collect::<Vec<_>>();
    let before = ways(&rack);
    let more = before.len() + 1;
    rack.set(json!({"ways": more}));
    for _pass in 0..7 {
        rack.feed();
        rack.worker.pass();
    }
    let after = ways(&rack);
    assert_eq!(after.len(), before.len());
    for (before, after) in before.iter().zip(&after) {
        assert_eq!(after.1, before.1 + 6, "a block for each pass with frames");
    }
    rack.look();
    assert_eq!(ways(&rack).len(), more);
    rack.run(7);
    assert_eq!(ways(&rack)[0].1, after[0].1 + 6, "the first way went on in the same flow");
    rack.set(json!({"ways": 2}));
    rack.run(2);
    assert_eq!(ways(&rack).len(), 2);
}

/// A source that its writer makes again, also with another width, comes back; the output follows it.
#[test]
fn a_source_that_is_made_again_comes_back() {
    let _one = lock(&ONE_RACK);
    let mut rack = Rack::new("M425.904", &source_name(0), "");
    rack.run(10);
    rack.make_again(0, 4);
    rack.run(3);
    rack.run(7);
    let module = lock(&rack.module);
    let out = module.out.as_ref().expect("an output");
    assert_eq!((module.channels, out.channel_count, module.error.as_str()), (4, 4, ""));
    assert!(module.out_peak.iter().any(|peak| *peak > 0.05));
}

/// A KEY that its writer makes again comes back, and the module keys from itself meanwhile, with no gap.
#[test]
fn a_key_that_is_made_again_leaves_no_gap() {
    let _one = lock(&ONE_RACK);
    let mut rack = Rack::new("M467.904", &source_name(0), &source_name(1));
    rack.run(10);
    let sequence = |rack: &Rack| lock(&rack.module).out.as_ref().map(|flow| flow.write_sequence());
    let before = sequence(&rack);
    rack.make_again(1, 2);
    for _pass in 0..7 {
        rack.feed();
        rack.worker.pass();
    }
    assert!(rack.worker.key.is_none());
    assert_eq!(sequence(&rack), before.map(|before| before + 6));
    rack.look();
    rack.run(2);
    assert!(rack.worker.key.is_some());
}

/// A KEY that is not there is told, and the module keys from itself. A source that is taken away ends the thread.
#[test]
fn what_is_missing_is_told() {
    let _one = lock(&ONE_RACK);
    let mut rack = Rack::new("M467.905", &source_name(0), "test-not-there");
    rack.run(3);
    assert_eq!(lock(&rack.module).error, "KEY test-not-there: not found (keying from itself)");
    rack.take_away(0);
    for _look in 0..3 {
        rack.worker.pass();
        rack.look();
    }
    rack.worker.pass();
    assert!(rack.done.load(Ordering::Acquire));
    assert_eq!(lock(&rack.module).error, format!("{}: not found", source_name(0)));
}
