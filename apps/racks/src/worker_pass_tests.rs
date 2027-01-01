// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the passes of a rack module's thread (worker.rs), sample by sample.

use super::{Waiting, Worker};
use crate::clerk::{Link, RackClerk, PLACES};
use crate::{out_flow_id, Module, Shared};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::block_loop::BlockWorker;
use wbs_rackio::opener::Opener;
use wbs_rackio::{lock, Reader, RING_SECONDS};

/// Gives a registered flow that has its ring and keeps its own place.
fn source_flow(id: &str) -> Arc<MxlFlow> {
    // The rings of a test are in a folder of its own (wbs_log::test_folder), not in one that two programs share.
    std::env::remove_var("WBS_SHM_BASE");
    let media_engine = engine();
    let flow = Arc::new(MxlFlow::new(&media_engine.shared_memory_base_folder(), &media_engine.domain_id(), id, id, 48_000, 2, 48_000 * RING_SECONDS, 256, "rack"));
    flow.birth();
    flow.set_clock_locked(false);
    wbs_mxl::register_flow(flow.clone());
    flow
}

/// Gives a module of `id` that is pointed at `source`, and its entry.
fn entry_of(id: &str, source: &str) -> (Shared, Waiting) {
    let module: Shared = Arc::new(Mutex::new(Module::new(id).unwrap()));
    lock(&module).source = source.to_string();
    let entry = Waiting { id: id.into(), module: module.clone(), source: source.into(), stop: Arc::new(AtomicBool::new(false)) };
    (module, entry)
}

/// Gives the worker of `entry` with no opener thread, and its clerk.
fn worker_of(entry: Waiting, done: &AtomicBool) -> (Worker<'_>, RackClerk) {
    let link = Arc::new(Link::default());
    let clerk = RackClerk::new(&entry.id, &entry.module, &entry.stop, &link);
    (Worker::new(entry, done, Opener::new(PLACES), link, Instant::now), clerk)
}

/// Lets the opener thread's work be done, and the worker take the answer.
fn settle(worker: &mut Worker, clerk: &mut RackClerk) {
    worker.rewire();
    worker.opener.desk().look(Instant::now(), clerk);
    worker.rewire();
}

/// A module that is out passes its source sample for sample; a stopped module ends with no further block.
#[test]
fn a_pass_writes_the_samples_of_the_source() {
    let source = source_flow("wbs-racks-test-source");
    let (module, entry) = entry_of("M425.9", &source.flow_id);
    lock(&module).insert.on = false;
    let stop = entry.stop.clone();
    let done = AtomicBool::new(false);
    let (mut worker, mut clerk) = worker_of(entry, &done);
    settle(&mut worker, &mut clerk);
    let out = lock(&module).out.clone().expect("the output is made when the source is opened");
    out.birth();
    out.set_clock_locked(false);

    let block: Vec<Vec<f64>> = [1.0, -1.0].iter().map(|sign| (0..480).map(|frame_index| sign * frame_index as f64 / 1000.0).collect()).collect();
    source.write_planar(&block);
    assert_eq!(worker.pass(), Duration::from_millis(2));
    let expected: Vec<Vec<f32>> = block.iter().map(|channel| channel.iter().map(|sample| *sample as f32).collect()).collect();
    assert_eq!(Reader::open(&out_flow_id("M425.9")).unwrap().read(0, 480), expected);
    assert_eq!(out.write_head(), 480);

    stop.store(true, Ordering::Release);
    source.write_planar(&block);
    assert_eq!(worker.pass(), Duration::ZERO);
    assert!(done.load(Ordering::Acquire), "the loop ends");
    assert_eq!(out.write_head(), 480, "no block after the stop");

    wbs_mxl::unregister_flow(&out.flow_id);
    out.close();
    wbs_mxl::unregister_flow(&source.flow_id);
    source.close();
}

/// A source that is not there ends the thread: the module goes back on the watch.
#[test]
fn a_source_that_is_gone_ends_the_thread() {
    let (module, entry) = entry_of("M425.8", "wbs-racks-test-not-there");
    let stop = entry.stop.clone();
    let done = AtomicBool::new(false);
    let (mut worker, mut clerk) = worker_of(entry, &done);
    settle(&mut worker, &mut clerk);
    assert_eq!(worker.mix_block(), Duration::ZERO);
    assert!(done.load(Ordering::Acquire));
    assert_eq!(lock(&module).error, "wbs-racks-test-not-there: not found");
    stop.store(true, Ordering::Release); // it leaves the watch
}

/// One equaliser on a sine of 100 hertz, for the tests of the A and B settings (pair.rs).
struct PairRig {
    id: String,
    source: Arc<MxlFlow>,
    out: Arc<MxlFlow>,
    module: Shared,
    stop: Arc<AtomicBool>,
    frames_written: usize,
}

/// The frames of one pass of the tests of the pair: 10 milliseconds.
const PAIR_BLOCK: usize = 480;

impl PairRig {
    /// Makes module `id` on its own source, with its thread's stop flag set as `set_source` sets it.
    fn new<'done>(id: &str, done: &'done AtomicBool) -> (PairRig, Worker<'done>, RackClerk) {
        let source = source_flow(&format!("wbs-racks-test-pair-{}", id.to_ascii_lowercase().replace('.', "-")));
        let (module, entry) = entry_of(id, &source.flow_id);
        let stop = entry.stop.clone();
        lock(&module).stop = Some(stop.clone());
        let (mut worker, mut clerk) = worker_of(entry, done);
        settle(&mut worker, &mut clerk);
        let out = lock(&module).out.clone().expect("the output is made when the source is opened");
        out.birth();
        out.set_clock_locked(false);
        (PairRig { id: id.into(), source, out, module, stop, frames_written: 0 }, worker, clerk)
    }

    /// Sends the pair's part of a POST.
    fn send(&self, fields: serde_json::Value) {
        crate::pair::post(&self.id, &self.module, fields.as_object().unwrap()).unwrap();
    }

    /// Runs `passes` passes on the sine. Gives the first channel of what the module wrote.
    fn run(&mut self, worker: &mut Worker, passes: usize) -> Vec<f32> {
        let mut heard = Vec::with_capacity(passes * PAIR_BLOCK);
        for _pass in 0..passes {
            let sine: Vec<f64> = (0..PAIR_BLOCK).map(|frame_index| 0.1 * (std::f64::consts::TAU * 100.0 * (self.frames_written + frame_index) as f64 / 48_000.0).sin()).collect();
            self.source.write_planar(&[sine.clone(), sine]);
            worker.pass();
            heard.extend_from_slice(&Reader::open(&out_flow_id(&self.id)).unwrap().read(self.frames_written, PAIR_BLOCK)[0]);
            self.frames_written += PAIR_BLOCK;
        }
        heard
    }

    /// Ends the test: the flows go away.
    fn close(self) {
        self.stop.store(true, Ordering::Release);
        wbs_mxl::unregister_flow(&self.out.flow_id);
        self.out.close();
        wbs_mxl::unregister_flow(&self.source.flow_id);
        self.source.close();
    }
}

/// Gives the largest step from one sample to the next.
fn largest_step(samples: &[f32]) -> f32 {
    samples.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max)
}

/// Gives the largest sample.
fn largest(samples: &[f32]) -> f32 {
    samples.iter().map(|sample| sample.abs()).fold(0.0, f32::max)
}

/// A to B through a change of 28 decibels at the low band makes no step larger than the signal's own, and back gives the
/// first sound (XTM (Ward-Beck XTM console) issue 445).
#[test]
fn a_change_of_letter_makes_no_step_larger_than_the_signals_own() {
    let done = AtomicBool::new(false);
    let (mut rig, mut worker, _clerk) = PairRig::new("M462B.931", &done);
    rig.send(serde_json::json!({"pair": {"in_use": "A", "A": {"lf_gain_db": 14.0}, "B": {"lf_gain_db": -14.0}}}));
    rig.run(&mut worker, 40);
    let loud = rig.run(&mut worker, 10);
    let (loud_level, loud_step) = (largest(&loud), largest_step(&loud));
    assert!(loud_level > 0.13, "A boosts the sine: {loud_level}");

    rig.send(serde_json::json!({"use": "B"}));
    assert!(lock(&rig.module).leaving.is_some(), "the insert that was in use is still heard");
    let change = rig.run(&mut worker, 10);
    assert!(largest_step(&change) <= loud_step * 1.02, "to B: a step of {} (the loud sine's own: {loud_step})", largest_step(&change));
    // (the sine of 100 hertz has a whole number of periods in 10 milliseconds: the steady sound of one block is that of each)
    let nearest = change[..PAIR_BLOCK * 4].iter().zip(&loud[..PAIR_BLOCK * 4]).map(|(heard, steady)| (heard - steady).abs()).fold(0.0, f32::max);
    assert!(nearest < 1e-4, "40 milliseconds of the old sound only: {nearest} away");
    assert!(lock(&rig.module).leaving.as_ref().is_some_and(|leaving| leaving.is_over()), "the fade is over after 60 milliseconds");
    let quiet = rig.run(&mut worker, 10);
    let quiet_level = largest(&quiet);
    assert!(quiet_level < 0.08, "B cuts the sine: {quiet_level}");
    // the route that reads the module takes the old insert away: the audio thread frees nothing
    let _ = crate::json_of(&rig.id, &rig.module);
    assert!(lock(&rig.module).leaving.is_none());

    rig.send(serde_json::json!({"use": "A"}));
    let back = rig.run(&mut worker, 10);
    assert!(largest_step(&back) <= loud_step * 1.02, "back to A: a step of {}", largest_step(&back));
    let again = rig.run(&mut worker, 10);
    assert!((largest(&again) - loud_level).abs() < loud_level * 0.01, "A and back gives the first sound: {} and {loud_level}", largest(&again));
    rig.close();
}

/// A press back in the middle of the crossfade turns it round: the insert that left is in use again, warm, and no step.
#[test]
fn a_press_back_in_the_fade_turns_it_round() {
    let done = AtomicBool::new(false);
    let (mut rig, mut worker, _clerk) = PairRig::new("M462B.932", &done);
    rig.send(serde_json::json!({"pair": {"in_use": "A", "A": {"lf_gain_db": 14.0}, "B": {"lf_gain_db": -14.0}}}));
    rig.run(&mut worker, 40);
    let loud = rig.run(&mut worker, 10);
    rig.send(serde_json::json!({"use": "B"}));
    // 50 milliseconds: 40 of the old sound, and 10 of the 20 of the crossfade
    let mut heard = rig.run(&mut worker, 5);
    rig.send(serde_json::json!({"use": "A"}));
    assert_eq!(crate::json_of(&rig.id, &rig.module)["pair"]["in_use"], "A");
    assert!(lock(&rig.module).leaving.as_ref().is_some_and(|leaving| !leaving.is_over()), "the fade goes on, the other way");
    heard.extend(rig.run(&mut worker, 10));
    assert!(largest_step(&heard) <= largest_step(&loud) * 1.02, "a step of {} (the loud sine's own: {})", largest_step(&heard), largest_step(&loud));
    let again = rig.run(&mut worker, 10);
    assert!((largest(&again) - largest(&loud)).abs() < largest(&loud) * 0.01, "the first sound again");
    // a press back before the crossfade began: nothing is left to fade
    rig.send(serde_json::json!({"use": "B"}));
    rig.run(&mut worker, 2);
    rig.send(serde_json::json!({"use": "A"}));
    assert!(lock(&rig.module).leaving.as_ref().is_some_and(|leaving| leaving.is_over()));
    let steady = rig.run(&mut worker, 10);
    assert!(largest_step(&steady) <= largest_step(&loud) * 1.02 && (largest(&steady) - largest(&loud)).abs() < largest(&loud) * 0.01);
    rig.close();
}

/// With both settings out the change is direct; from a setting that is in to one that is out the sound fades to the
/// source's own with no step.
#[test]
fn a_change_with_the_module_out() {
    let done = AtomicBool::new(false);
    let (mut rig, mut worker, _clerk) = PairRig::new("M462B.933", &done);
    rig.send(serde_json::json!({"pair": {"in_use": "A", "A": {"lf_gain_db": 14.0, "module_in": false}, "B": {"lf_gain_db": -14.0, "module_in": false}}}));
    let _ = crate::json_of(&rig.id, &rig.module);
    rig.run(&mut worker, 20);
    rig.send(serde_json::json!({"use": "B"}));
    assert!(lock(&rig.module).leaving.is_none(), "both out: direct");
    let passed = rig.run(&mut worker, 10);
    assert!((largest(&passed) - 0.1).abs() < 0.001, "the source passes: {}", largest(&passed));
    // A in (a boost), B out
    rig.send(serde_json::json!({"pair": {"in_use": "A", "A": {"module_in": true}}}));
    rig.run(&mut worker, 40);
    let loud = rig.run(&mut worker, 10);
    rig.send(serde_json::json!({"use": "B"}));
    let change = rig.run(&mut worker, 10);
    assert!(largest_step(&change) <= largest_step(&loud) * 1.02, "a step of {}", largest_step(&change));
    let after = rig.run(&mut worker, 10);
    assert!((largest(&after) - 0.1).abs() < 0.001, "B is out: the source passes");
    rig.close();
}
