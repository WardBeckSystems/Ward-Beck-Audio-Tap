// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the audio loop of the router: a stalled input, a width change and a restart (Ward-Beck-Audio-Tap#129).
//!
//! Why a separate file: each test drives `Worker::pass` with its own route table and its own time, one pass for each
//! millisecond of audio. Thus nothing waits and nothing depends on the load of the computer, and each sample of the
//! output is checked. stall_tests.rs runs the real thread in real time.
//!
//! The destinations are insert returns that no other test routes: the worker thread of stall_tests.rs, in the same
//! program, writes a return only when the route table of the Tap routes it. One test takes a main output, and checks
//! only the flow object of its own worker and what that flow holds.

use crate::worker::Worker;
use crate::{Output, Router, DESTINATIONS, INSERT_CHANNELS, OUTPUTS, SAMPLE_RATE};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, media_now, write_planar_at, MxlFlow};
use wbs_rackio::{lock, Reader, RING_SECONDS};

/// The samples of one pass: 1 millisecond at 48 kHz.
const STEP: u64 = SAMPLE_RATE as u64 / 1000;

/// Makes the flow `flow_id` as a writer makes it: a new flow takes the place of one with the same id.
/// The test sets its head itself, so the head is not locked to the clock.
fn source(flow_id: &str, channel_count: usize) -> Arc<MxlFlow> {
    // The rings of a test are in a folder of its own (wbs_log::test_folder), not in one that two programs share.
    std::env::remove_var("WBS_SHM_BASE");
    let mxl_engine = engine();
    let flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), flow_id, flow_id, SAMPLE_RATE, channel_count, SAMPLE_RATE as usize * RING_SECONDS, 256, "generator"));
    flow.set_clock_locked(false);
    flow.birth();
    wbs_mxl::register_flow(flow.clone());
    flow
}

/// One worker with one routed destination, and the time of the test.
struct Rig {
    worker: Worker,
    table: &'static Mutex<Router>,
    destination: usize,
    revision: u64,
    /// The sample index of the media clock at the last pass.
    time: u64,
    start: u64,
    started: Instant,
    /// The first sample of the output that is not checked yet.
    checked: u64,
    /// The readers that the discovery closes.
    closing: Vec<Reader>,
}

impl Rig {
    /// Makes the worker for insert return `insert_channel` with the `inputs` routed to it.
    fn new(insert_channel: usize, inputs: &[&str]) -> Rig {
        assert!(std::path::Path::new(&engine().shared_memory_base_folder()).starts_with(std::env::temp_dir()), "never the rings of a running Tap");
        let table: &'static Mutex<Router> = Box::leak(Box::new(Mutex::new(Router { outputs: vec![Output::default(); crate::PLACES] })));
        let time = media_now(SAMPLE_RATE);
        let mut rig = Rig { worker: Worker::new(table, wbs_rackio::dropouts::counter("router-test")), table, destination: OUTPUTS + insert_channel, revision: 0, time, start: time, started: Instant::now(), checked: time, closing: Vec::new() };
        assert!(insert_channel <= INSERT_CHANNELS);
        rig.route(inputs);
        rig
    }

    /// Routes `inputs` to the destination, as a POST does.
    fn route(&mut self, inputs: &[&str]) {
        lock(self.table).outputs[self.destination - 1].inputs = inputs.iter().map(|flow_id| flow_id.to_string()).collect();
        self.revision += 1;
    }

    /// Runs `milliseconds` passes. Before each pass each of the `writing` flows writes its level on all its channels up
    /// to the time of the pass, and the discovery looks once, at the time of the test (its thread does not run here).
    fn run(&mut self, milliseconds: u64, writing: &[(&Arc<MxlFlow>, f64)]) {
        for _ in 0..milliseconds {
            self.time += STEP;
            for (flow, level) in writing {
                write_planar_at(flow, self.time - STEP, &vec![vec![*level; STEP as usize]; flow.channel_count]);
            }
            let now = self.started + Duration::from_micros((self.time - self.start) * 1_000_000 / u64::from(SAMPLE_RATE));
            self.worker.discovery().look(now, &mut self.closing);
            self.worker.pass(self.revision, self.time, now);
            if let Some(output) = self.worker.output(self.destination) {
                // The test writes faster than real time: the head of the output is where the worker puts it.
                output.set_clock_locked(false);
                output.birth();
            }
        }
    }

    /// Gives the output flow of the destination.
    fn output(&self) -> Arc<MxlFlow> {
        self.worker.output(self.destination).expect("the router made the output")
    }

    /// Gives the number of samples from the start to the head of the output.
    fn head(&self) -> u64 {
        let length = self.output().buffer_length as u64;
        let behind = (self.time % length + length - self.output().write_head() as u64) % length;
        self.time - behind - self.start
    }

    /// Gives channel `channel` of the output from `from` to the time of the last pass.
    fn samples(&self, channel: usize, from: u64) -> Vec<f32> {
        let output = self.output();
        output.read_planar((from % output.buffer_length as u64) as usize, (self.time - from) as usize).swap_remove(channel)
    }

    /// Checks that the output has reached the time of the last pass, and that each sample since the last check, on each
    /// channel, is one of the `allowed` levels of that channel. Gives the levels of channel 1 that it found.
    fn check(&mut self, allowed: &[&[f32]]) -> Vec<f32> {
        assert_eq!(self.head(), self.time - self.start, "the output is at the time of the last pass");
        assert_eq!(self.output().channel_count, allowed.len(), "the width of the output");
        let mut found: Vec<f32> = Vec::new();
        for (channel, levels) in allowed.iter().enumerate() {
            for (offset, sample) in self.samples(channel, self.checked).into_iter().enumerate() {
                assert!(levels.contains(&sample), "channel {} at sample {} is {sample}, not one of {levels:?}", channel + 1, self.checked - self.start + offset as u64);
                if channel == 0 && !found.contains(&sample) {
                    found.push(sample);
                }
            }
        }
        self.checked = self.time;
        found
    }

    /// Leaves what was written so far out of the next check.
    fn skip(&mut self) {
        self.checked = self.time;
    }
}

/// A stalled input holds the output back for 60 milliseconds at the most, then gives silence. The other input goes on
/// with no gap. When it writes again, after more than a ring length, its old audio is not heard.
#[test]
fn a_stalled_input() {
    let (steady, stopping) = (source("wbs-test-pass-steady", 1), source("wbs-test-pass-stopping", 1));
    let mut rig = Rig::new(101, &["wbs-test-pass-steady", "wbs-test-pass-stopping"]);
    rig.run(10, &[(&steady, 0.25), (&stopping, 0.5)]);
    rig.skip(); // the start
    rig.run(1000, &[(&steady, 0.25), (&stopping, 0.5)]);
    rig.check(&[&[0.75]]);

    let stopped_at = rig.time - rig.start;
    rig.run(50, &[(&steady, 0.25)]);
    assert_eq!(rig.head(), stopped_at, "not yet stalled: the output waits for it");
    rig.run(20, &[(&steady, 0.25)]);
    assert_eq!(rig.check(&[&[0.25]]), [0.25], "stalled: the output caught up, with no gap and without it");
    // Two ring lengths.
    for _ in 0..20 {
        rig.run(1000, &[(&steady, 0.25)]);
        rig.check(&[&[0.25]]);
    }

    rig.run(100, &[(&steady, 0.25), (&stopping, 0.125)]);
    assert_eq!(rig.check(&[&[0.25, 0.375]]), [0.25, 0.375], "it is heard again, and nothing that its ring held");
}

/// An output is as wide as its widest input. A route of a wider input, and a writer that makes its flow again with
/// another width, both change the width of the output, with no new route for the second.
#[test]
fn a_width_change() {
    let (narrow, wide) = (source("wbs-test-pass-narrow", 1), source("wbs-test-pass-wide", 2));
    let mut rig = Rig::new(102, &["wbs-test-pass-narrow"]);
    rig.run(10, &[(&narrow, 0.25), (&wide, 0.5)]);
    rig.skip();
    rig.run(100, &[(&narrow, 0.25), (&wide, 0.5)]);
    rig.check(&[&[0.25]]);

    rig.route(&["wbs-test-pass-narrow", "wbs-test-pass-wide"]);
    rig.run(10, &[(&narrow, 0.25), (&wide, 0.5)]);
    rig.skip(); // the new output flow starts
    rig.run(100, &[(&narrow, 0.25), (&wide, 0.5)]);
    rig.check(&[&[0.75], &[0.5]]);
    {
        let locked = lock(rig.table);
        let status = &locked.outputs[rig.destination - 1];
        assert_eq!((status.channels, status.dbfs.len()), (2, 2), "the status has the new width");
    }

    for (channel_count, level) in [(4, 0.125), (1, 0.0625)] {
        let wide = source("wbs-test-pass-wide", channel_count);
        // The router asks for the new flow each second.
        rig.run(1100, &[(&narrow, 0.25), (&wide, level)]);
        rig.skip();
        rig.run(100, &[(&narrow, 0.25), (&wide, level)]);
        let level = level as f32;
        let both = [0.25 + level];
        let alone = [level];
        let mut expected: Vec<&[f32]> = vec![&both];
        expected.resize(channel_count, &alone);
        rig.check(&expected);
    }
}

/// A writer that stops and starts again, with a new flow under the same id, is heard again with no new route. A router
/// that starts again goes on from the live edge and does not play what its inputs held.
#[test]
fn a_restart() {
    let writer = source("wbs-test-pass-restart", 1);
    let mut rig = Rig::new(103, &["wbs-test-pass-restart"]);
    rig.run(10, &[(&writer, 0.5)]);
    rig.skip();
    rig.run(100, &[(&writer, 0.5)]);
    rig.check(&[&[0.5]]);

    // The writer is gone: the output goes on with silence.
    rig.run(100, &[]);
    assert_eq!(rig.check(&[&[0.5, 0.0]]), [0.0]);
    let writer = source("wbs-test-pass-restart", 1);
    rig.run(1100, &[(&writer, 0.125)]);
    assert_eq!(rig.check(&[&[0.0, 0.125]]), [0.0, 0.125], "the new flow is heard");

    // The router starts again, 100 milliseconds after its last pass.
    // In a build with the tests of apps/mxl a ring keeps the sound of an earlier run: this is such sound, where the output starts again.
    write_planar_at(&rig.output(), rig.time, &[vec![0.125; 300 * STEP as usize]]);
    rig.worker = Worker::new(rig.table, wbs_rackio::dropouts::counter("router-test"));
    rig.time += 100 * STEP;
    rig.run(2, &[(&writer, 0.125)]); // the second pass makes the output: what the ring has before that is not of this worker
    rig.skip();
    rig.run(100, &[(&writer, 0.125)]);
    assert_eq!(rig.check(&[&[0.0, 0.125]]), [0.0, 0.125]);
}

/// A routed input that is not there is looked for by the discovery alone, one time each second. The status says why it
/// is not open, and it is heard when it comes, with no new route (WardBeckSystems/WBSps.ca-Site-building-tools#64).
#[test]
fn a_missing_input_is_opened_by_the_discovery() {
    let mut rig = Rig::new(104, &["wbs-test-pass-late"]);
    rig.run(10, &[]);
    assert!(rig.worker.output(rig.destination).is_none(), "an insert return with no open input has no flow");
    assert_eq!(lock(rig.table).outputs[rig.destination - 1].error, "wbs-test-pass-late not found");
    let late = source("wbs-test-pass-late", 1);
    // The passes alone open nothing: the discovery has tried, and its next try is not yet due.
    rig.run(500, &[(&late, 0.25)]);
    assert!(rig.worker.output(rig.destination).is_none(), "not opened before the next try");
    rig.run(600, &[(&late, 0.25)]);
    rig.skip(); // the new output flow starts
    rig.run(100, &[(&late, 0.25)]);
    rig.check(&[&[0.25]]);
}

/// The status of a destination that writes gives why one of its inputs is not open.
#[test]
fn the_status_names_a_missing_input() {
    let present = source("wbs-test-pass-present", 1);
    let mut rig = Rig::new(105, &["wbs-test-pass-present", "wbs-test-pass-absent"]);
    rig.run(20, &[(&present, 0.25)]);
    assert_eq!(lock(rig.table).outputs[rig.destination - 1].error, "wbs-test-pass-absent not found");
    rig.route(&["wbs-test-pass-present"]);
    rig.run(20, &[(&present, 0.25)]);
    assert_eq!(lock(rig.table).outputs[rig.destination - 1].error, "");
}

/// A change of the input of an insert return keeps its flow while the discovery opens the new input
/// (WardBeckSystems/WBSps.ca-Site-building-tools#64). Why: closed and made again, its readers would hold a dead flow.
#[test]
fn a_new_input_keeps_the_return_flow() {
    let (old, new) = (source("wbs-test-pass-swap-old", 2), source("wbs-test-pass-swap-new", 2));
    let mut rig = Rig::new(106, &["wbs-test-pass-swap-old"]);
    rig.run(20, &[(&old, 0.25)]);
    let output = rig.output();
    rig.route(&["wbs-test-pass-swap-new"]);
    for _ in 0..20 {
        rig.run(1, &[(&new, 0.5)]);
        assert!(rig.worker.output(rig.destination).is_some_and(|current| Arc::ptr_eq(&current, &output)), "the flow is kept");
    }
    rig.skip();
    rig.run(100, &[(&new, 0.5)]);
    rig.check(&[&[0.5], &[0.5]]);
}

/// A change of the input of a main output does not make its flow narrow while the discovery opens the new input.
#[test]
fn a_new_input_keeps_the_width_of_the_output() {
    let (_old, new) = (source("wbs-test-pass-width-old", 2), source("wbs-test-pass-width-new", 2));
    let mut rig = Rig::new(107, &[]);
    rig.destination = 5; // a main output
    rig.route(&["wbs-test-pass-width-old"]);
    rig.run(20, &[]);
    let output = rig.output();
    assert_eq!(output.channel_count, 2);
    rig.route(&["wbs-test-pass-width-new"]);
    for _ in 0..20 {
        rig.run(1, &[]);
        assert!(Arc::ptr_eq(&rig.output(), &output), "the flow is kept");
    }
    rig.run(100, &[(&new, 0.5)]);
    assert_eq!(rig.samples(0, rig.time - STEP), vec![0.5; STEP as usize], "the new input is heard");
}

/// A route of an input that is held already, together with a new and wider one, makes the return one time, at the
/// final width: none while the discovery has not answered for the new input. Why: a reader of a return that is made
/// narrow and then made again would hold a dead flow.
#[test]
fn a_new_return_is_made_one_time() {
    let (_held, _wide) = (source("wbs-test-pass-once-held", 1), source("wbs-test-pass-once-wide", 2));
    let mut rig = Rig::new(108, &["wbs-test-pass-once-held"]);
    rig.run(20, &[]);
    rig.destination = OUTPUTS + 109;
    rig.route(&["wbs-test-pass-once-held", "wbs-test-pass-once-wide"]);
    for _ in 0..20 {
        rig.run(1, &[]);
        assert!(rig.worker.output(rig.destination).is_none_or(|current| current.channel_count == 2), "no narrow flow first");
    }
    assert_eq!(rig.output().channel_count, 2);
}

/// A destination with a flow keeps its width until the discovery has answered for each input, also when an input that
/// is held already is wider. Thus the flow is made again one time, not two.
#[test]
fn a_wider_route_makes_the_flow_again_one_time() {
    let _sources = (source("wbs-test-pass-grow-narrow", 1), source("wbs-test-pass-grow-held", 2), source("wbs-test-pass-grow-new", 4));
    let mut rig = Rig::new(110, &["wbs-test-pass-grow-held"]);
    rig.run(20, &[]);
    rig.destination = OUTPUTS + 111;
    rig.route(&["wbs-test-pass-grow-narrow"]);
    rig.run(20, &[]);
    assert_eq!(rig.output().channel_count, 1);
    rig.route(&["wbs-test-pass-grow-narrow", "wbs-test-pass-grow-held", "wbs-test-pass-grow-new"]);
    for _ in 0..20 {
        rig.run(1, &[]);
        assert_ne!(rig.output().channel_count, 2, "no flow at a width in between");
    }
    assert_eq!(rig.output().channel_count, 4);
}

/// A named source (sources.rs) has its flow while it is declared, 2 wide and silent with no input. An input that
/// comes late is heard from its fifth channel, and the flow is the same flow: its width never follows the input. An
/// input that is narrower than the first channel gives silence, and the table says why.
#[test]
fn a_named_source_takes_its_first_channel_and_waits_in_silence() {
    let mut rig = Rig::new(1, &[]);
    rig.destination = DESTINATIONS + 3;
    {
        let mut locked = lock(rig.table);
        let output = &mut locked.outputs[rig.destination - 1];
        (output.fixed_width, output.first_channel, output.label) = (2, 4, "HOST".into());
    }
    rig.revision += 1;
    rig.run(20, &[]);
    let declared = rig.output();
    assert_eq!((declared.flow_id.as_str(), declared.channel_count), ("wbs-source-3", 2));
    rig.check(&[&[0.0], &[0.0]]);
    // the eight-channel box comes late: channel 5 is 0.5, channel 6 is 0.6
    let stage_box = source("wbs-test-source-box", 8);
    rig.route(&["wbs-test-source-box"]);
    for _ in 0..200 {
        write_planar_at(&stage_box, rig.time, &(0..8).map(|channel| vec![(channel + 1) as f64 / 10.0; STEP as usize]).collect::<Vec<_>>());
        rig.run(1, &[]);
    }
    let found = rig.check(&[&[0.0, 0.5], &[0.0, 0.6]]);
    assert!(found.contains(&0.5), "channel 5 of the input is channel 1 of the source: {found:?}");
    assert!(Arc::ptr_eq(&declared, &rig.output()), "the flow was not made again when the input came");
    assert_eq!(lock(rig.table).outputs[rig.destination - 1].error, "");
    // a mono input cannot give channel 5: silence, 2 wide, and the cause
    let mono = source("wbs-test-source-mono", 1);
    rig.route(&["wbs-test-source-mono"]);
    rig.run(100, &[(&mono, 0.25)]);
    rig.skip();
    rig.run(50, &[(&mono, 0.25)]);
    rig.check(&[&[0.0], &[0.0]]);
    assert!(Arc::ptr_eq(&declared, &rig.output()));
    assert_eq!(lock(rig.table).outputs[rig.destination - 1].error, crate::worker::TOO_FEW_CHANNELS);
    // not declared any more: the flow goes
    lock(rig.table).outputs[rig.destination - 1] = Output::default();
    rig.revision += 1;
    rig.time += STEP;
    rig.worker.pass(rig.revision, rig.time, Instant::now());
    assert!(rig.worker.output(rig.destination).is_none());
}
