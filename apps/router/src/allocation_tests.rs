// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The warm pass of the router allocates nothing, with an engine flow and another writer's ring as its inputs, an input
//! that is missing, an engine flow that its writer makes again, a missing input that comes, and the passes after a route change (WardBeckSystems/WBSps.ca-Site-building-tools#64).
//!
//! Why a separate file: it sets the allocator of the test program, which counts the allocations of the thread that
//! asks for it. The two look-ups of the paths `/wbs-router-warm` and `/wbs-router-done` mark the counted passes in a
//! system-call trace (`strace -f -e trace=openat,statx`), which shows the files that the thread of the passes opens
//! between them: the reader mark (`read.stamp`, once each second) is still one. The discovery looks on its own
//! thread, as in the Tap. Reallocations count as allocations. Frees are counted too.

use crate::worker::Worker;
use crate::{Output, Router, DESTINATIONS, OUTPUTS, SAMPLE_RATE};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::thread::LocalKey;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, media_now, write_planar_at, ExternalFlow, HeldRing, MxlFlow};
use wbs_rackio::{lock, Reader, RING_SECONDS};

struct Counting;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
    static FREES: Cell<usize> = const { Cell::new(0) };
}

fn count(counter: &'static LocalKey<Cell<usize>>) {
    let _ = COUNTING.try_with(|counting| {
        if counting.get() {
            counter.with(|counted| counted.set(counted.get() + 1));
        }
    });
}

/// Gives the allocations and the frees counted since the last call.
fn counted() -> (usize, usize) {
    (ALLOCATIONS.take(), FREES.take())
}

// SAFETY: each call goes to the system allocator as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(&ALLOCATIONS);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        count(&FREES);
        System.dealloc(pointer, layout)
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(&ALLOCATIONS);
        System.realloc(pointer, layout, size)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The samples of one pass: 1 millisecond at 48 kHz.
const STEP: u64 = SAMPLE_RATE as u64 / 1000;

#[test]
fn a_warm_pass_allocates_nothing() {
    // The rings of a test are in a folder of its own (wbs_log::test_folder), not in one that two programs share.
    std::env::remove_var("WBS_SHM_BASE");
    let mxl_engine = engine();
    assert!(std::path::Path::new(&mxl_engine.shared_memory_base_folder()).starts_with(std::env::temp_dir()), "never the rings of a running Tap");
    let source = |flow_id: &str| {
        let flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), flow_id, flow_id, SAMPLE_RATE, 2, SAMPLE_RATE as usize * RING_SECONDS, 256, "generator"));
        flow.set_clock_locked(false);
        flow.birth();
        flow
    };
    let own = source("wbs-allocation-own");
    wbs_mxl::register_flow(own.clone());
    let other = source("wbs-allocation-other"); // not registered: the router reads it as another writer's ring
    let table: &'static Mutex<Router> = Box::leak(Box::new(Mutex::new(Router { outputs: vec![Output::default(); DESTINATIONS] })));
    lock(table).outputs[OUTPUTS - 1].inputs = vec![own.flow_id.clone(), other.flow_id.clone(), "wbs-allocation-missing".to_string()];
    let mut worker = Worker::new(table, wbs_rackio::dropouts::counter("router-allocation-test"));
    let start = media_now(SAMPLE_RATE);
    let started = Instant::now();
    let external = ExternalFlow::native(&other.flow_id, "OTHER", &mxl_engine.domain_id(), other.flow_folder().into()).expect("the ring of the other writer");
    worker.hold_input(&other.flow_id, Reader::Ext(Box::new(HeldRing::new(external))));
    let level = vec![vec![0.25; STEP as usize]; 2];
    // The discovery on its own thread, one look when the test asks for it, so that the test sets the pace.
    let (ask, asked) = std::sync::mpsc::channel::<Instant>();
    let (answer, answered) = std::sync::mpsc::channel::<()>();
    let discovery = worker.discovery();
    std::thread::spawn(move || {
        let mut closing = Vec::with_capacity(DESTINATIONS);
        for now in asked {
            discovery.look(now, &mut closing);
            answer.send(()).expect("the test waits");
        }
    });
    let revision = Cell::new(1);
    let writing: Cell<Option<Arc<MxlFlow>>> = Cell::new(None);
    let mut run = |own: &Arc<MxlFlow>, first: u64, last: u64, counted: bool| {
        for step in first..last {
            let time = start + step * STEP;
            write_planar_at(own, time - STEP, &level);
            write_planar_at(&other, time - STEP, &level);
            let late = writing.take();
            if let Some(flow) = &late {
                write_planar_at(flow, time - STEP, &level);
            }
            writing.set(late);
            ask.send(started + Duration::from_millis(step)).expect("the discovery thread runs");
            answered.recv().expect("the discovery answers");
            COUNTING.set(counted);
            worker.pass(revision.get(), time, started + Duration::from_millis(step));
            COUNTING.set(false);
            // The test writes faster than real time: the head of the output is where the worker puts it.
            if let Some(output) = worker.output(OUTPUTS) {
                output.set_clock_locked(false);
                output.birth();
            }
        }
    };
    run(&own, 1, 500, false);
    let _ = std::fs::metadata("/wbs-router-warm");
    // The missing input is tried again in these passes.
    run(&own, 500, 1500, true);
    let _ = std::fs::metadata("/wbs-router-done");
    assert_eq!(counted(), (0, 0), "(allocations, frees) in 1000 warm passes with a missing input");
    // The writer makes its flow again: the router finds that after the input stalls, and takes the new one. The first
    // time warms the block buffers up to the size of the catch-up after a stall; the second time is counted.
    let remake = || {
        let flow = source("wbs-allocation-own");
        wbs_mxl::register_flow(flow.clone());
        flow
    };
    run(&remake(), 1500, 3500, false);
    let again = remake();
    let _ = std::fs::metadata("/wbs-router-warm");
    run(&again, 3500, 5500, true);
    let _ = std::fs::metadata("/wbs-router-done");
    assert_eq!(counted(), (0, 0), "(allocations, frees) in 2000 passes across an input made again");
    // The missing input comes and is heard. Only its first block allocates: the buffers of a third input, a list and one
    // buffer for each of its two channels, which are then kept.
    let late = source("wbs-allocation-missing");
    wbs_mxl::register_flow(late.clone());
    writing.set(Some(late));
    run(&again, 5500, 7500, true);
    assert_eq!(counted(), (3, 0), "(allocations, frees) while a missing input comes: its first buffers");
    run(&again, 7500, 8500, true);
    assert_eq!(counted(), (0, 0), "(allocations, frees) after it came");
    // A route change: the one pass that copies the new table still allocates and frees. The passes after it do not.
    revision.set(2);
    lock(table).outputs[OUTPUTS - 1].inputs.pop();
    run(&again, 8500, 8501, false);
    run(&again, 8501, 9500, true);
    assert_eq!(counted(), (0, 0), "(allocations, frees) after a route change");
    let written = worker.output(OUTPUTS).expect("the output is written");
    let heard = written.read_planar(((start + 9400 * STEP) % written.buffer_length as u64) as usize, 1);
    assert_eq!(heard[0][0], 0.5, "both inputs are heard");
}
