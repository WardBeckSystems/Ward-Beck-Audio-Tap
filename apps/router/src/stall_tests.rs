// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A router input that stops writing must not silence the other inputs of its output (Ward-Beck-Audio-Tap#116).
//!
//! Why a separate file: the test runs the real worker thread on real rings, in real time, for two ring lengths.
//! The rings are in the private folder of this test program (wbs-log `test_folder`), never those of a running Tap.

use crate::worker::worker;
use crate::{output_flow_id, router, OUTPUTS, REVISION, SAMPLE_RATE};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use wbs_mxl::{engine, media_now, write_planar_at, MxlFlow};
use wbs_rackio::{lock, RING_SECONDS};

const RATE: u64 = SAMPLE_RATE as u64;
/// The steady input plays this level for the whole test.
const LEVEL_STEADY: f64 = 0.25;
/// The stopping input plays this level before it stops.
const LEVEL_STOPPING_BEFORE: f64 = 0.5;
/// The stopping input plays this level after it returns, so that its old audio is told apart from its new audio.
const LEVEL_STOPPING_AFTER: f64 = 0.125;
/// The times of the test, in samples from its start: the stopping input stops, returns (21 seconds later), the end.
const STOPS_AT: u64 = RATE;
const RETURNS_AT: u64 = 22 * RATE;
const END: u64 = 23 * RATE;
/// How far behind the clock the output is checked.
const LAG: u64 = RATE / 2;

fn source(flow_id: &str) -> Arc<MxlFlow> {
    let mxl_engine = engine();
    let flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), flow_id, flow_id, SAMPLE_RATE, 1, SAMPLE_RATE as usize * RING_SECONDS, 256, "generator"));
    flow.birth();
    wbs_mxl::register_flow(flow.clone());
    flow
}

/// Writes `level` into `flow` from `*cursor` to `until`, and moves the cursor.
fn play(flow: &MxlFlow, cursor: &mut u64, until: u64, level: f64) {
    if until > *cursor {
        write_planar_at(flow, *cursor, &[vec![level; (until - *cursor) as usize]]);
        *cursor = until;
    }
}

/// Gives the sample index (on the media clock) of the write head of `flow`.
fn head_on_clock(flow: &MxlFlow) -> u64 {
    let length = flow.buffer_length as u64;
    // The head first, then the clock. Why: the worker writes while this runs; a head read after the clock can be ahead of
    // it, and then counts as one ring length in the past.
    let head = flow.write_head() as u64;
    let now = media_now(SAMPLE_RATE);
    now - (now % length + length - head) % length
}

#[test]
fn a_stopped_input_leaves_the_others_unbroken_and_returns_without_old_audio() {
    assert!(std::path::Path::new(&engine().shared_memory_base_folder()).starts_with(std::env::temp_dir()), "never the rings of a running Tap");
    let (steady_flow, stopping_flow) = (source("wbs-test-stall-steady"), source("wbs-test-stall-stopping"));
    // Insert return 100, which no other test routes. Why: every worker of this test program (pass_tests.rs) writes each
    // OUT 1-12, routed or not, so the flow found there can be another worker's silence. A return is written only by the
    // worker whose route table routes it.
    let destination = OUTPUTS + 100;
    lock(router()).outputs[destination - 1].inputs = vec!["wbs-test-stall-steady".into(), "wbs-test-stall-stopping".into()];
    REVISION.fetch_add(1, Ordering::AcqRel);

    let start = media_now(SAMPLE_RATE);
    let (mut steady_cursor, mut stopping_cursor) = (start, start);
    play(&steady_flow, &mut steady_cursor, start + 1, LEVEL_STEADY);
    play(&stopping_flow, &mut stopping_cursor, start + 1, LEVEL_STOPPING_BEFORE);
    std::thread::spawn(worker);

    let mut output: Option<Arc<MxlFlow>> = None;
    let mut checked = start + RATE / 4;
    let mut returned = false;
    while checked < start + END {
        std::thread::sleep(Duration::from_millis(5));
        let now = media_now(SAMPLE_RATE);
        play(&steady_flow, &mut steady_cursor, now, LEVEL_STEADY);
        if now < start + STOPS_AT {
            play(&stopping_flow, &mut stopping_cursor, now, LEVEL_STOPPING_BEFORE);
        } else if now >= start + RETURNS_AT {
            if !returned {
                // It comes back on the clock. Its ring still holds what it played before it stopped.
                stopping_cursor = now - RATE / 200;
                returned = true;
            }
            play(&stopping_flow, &mut stopping_cursor, now, LEVEL_STOPPING_AFTER);
        }
        if output.is_none() {
            output = engine().flow(&output_flow_id(destination));
            if let Some(flow) = &output {
                flow.birth();
                // The worker thread can start late on a busy computer. What lies before its first passes is not a
                // gap in the sound, so the check starts after the output is there.
                checked = checked.max(media_now(SAMPLE_RATE) + RATE / 10);
            }
        }
        if now < checked + LAG {
            continue;
        }
        let flow = output.as_ref().expect("the router made the output");
        let until = now - LAG;
        let at = |index: u64| (index - start) as f64 / RATE as f64;
        let head = head_on_clock(flow);
        assert!(head >= until, "the output stopped at {:.3} seconds (checked at {:.3} seconds)", at(head), at(until));
        let block = flow.read_planar((checked % flow.buffer_length as u64) as usize, (until - checked) as usize);
        for (offset, sample) in block[0].iter().enumerate() {
            let index = checked + offset as u64;
            let without_steady = f64::from(*sample) - LEVEL_STEADY;
            let stopping_allowed: &[f64] = if index < start + STOPS_AT - RATE / 10 {
                &[LEVEL_STOPPING_BEFORE]
            } else if index < start + STOPS_AT + RATE / 10 {
                &[LEVEL_STOPPING_BEFORE, 0.0]
            } else if index < start + RETURNS_AT - RATE / 10 {
                &[0.0]
            } else if index < start + RETURNS_AT + RATE / 10 {
                &[0.0, LEVEL_STOPPING_AFTER]
            } else {
                &[LEVEL_STOPPING_AFTER]
            };
            assert!(stopping_allowed.contains(&without_steady), "at {:.4} seconds the output is {sample}: steady {LEVEL_STEADY} plus stopping {stopping_allowed:?} expected", at(index));
        }
        checked = until;
    }
}
