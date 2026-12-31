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
