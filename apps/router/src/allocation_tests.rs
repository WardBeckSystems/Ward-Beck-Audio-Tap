// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The warm pass of the router allocates nothing, with an engine flow and another writer's ring as its inputs
//! (WardBeckSystems/WBSps.ca-Site-building-tools#64).
//!
//! Why a separate file: it sets the allocator of the test program, which counts the allocations of the thread that
//! asks for it. The two look-ups of the paths `/wbs-router-warm` and `/wbs-router-done` mark the counted passes in a
//! system-call trace (`strace -f -e trace=openat,statx`), which shows that they open no file.

use crate::worker::Worker;
use crate::{Output, Router, DESTINATIONS, OUTPUTS, SAMPLE_RATE};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, media_now, write_planar_at, ExtFlow, HeldRing, MxlFlow};
use wbs_rackio::{lock, Reader, RING_S};

struct Counting;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

fn count() {
    let _ = COUNTING.try_with(|counting| {
        if counting.get() {
            ALLOCATIONS.with(|allocations| allocations.set(allocations.get() + 1));
        }
    });
}

// SAFETY: each call goes to the system allocator as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        System.dealloc(pointer, layout)
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        System.realloc(pointer, layout, size)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The samples of one pass: 1 millisecond at 48 kHz.
const STEP: u64 = SAMPLE_RATE as u64 / 1000;

#[test]
fn a_warm_pass_allocates_nothing() {
    let mxl_engine = engine();
    assert!(std::path::Path::new(&mxl_engine.shm_base_dir()).starts_with(std::env::temp_dir()), "never the rings of a running Tap");
    let source = |flow_id: &str| {
        let flow = Arc::new(MxlFlow::new(&mxl_engine.shm_base_dir(), &mxl_engine.domain_id(), flow_id, flow_id, SAMPLE_RATE, 2, SAMPLE_RATE as usize * RING_S, 256, "generator"));
        flow.set_clock_locked(false);
        flow.birth();
        flow
    };
    let own = source("wbs-allocation-own");
    wbs_mxl::register_flow(own.clone());
    let other = source("wbs-allocation-other"); // not registered: the router reads it as another writer's ring
    let table: &'static Mutex<Router> = Box::leak(Box::new(Mutex::new(Router { outputs: vec![Output::default(); DESTINATIONS] })));
    lock(table).outputs[OUTPUTS - 1].inputs = vec![own.flow_id.clone(), other.flow_id.clone()];
    let mut worker = Worker::new(table, wbs_rackio::dropouts::counter("router-allocation-test"));
    let start = media_now(SAMPLE_RATE);
    let started = Instant::now();
    let external = ExtFlow::native(&other.flow_id, "OTHER", &mxl_engine.domain_id(), other.flow_dir().into()).expect("the ring of the other writer");
    worker.hold_input(&other.flow_id, Reader::Ext(Box::new(HeldRing::new(external))), started);
    let level = vec![vec![0.25; STEP as usize]; 2];
    let mut run = |first: u64, last: u64, counted: bool| {
        for step in first..last {
            let time = start + step * STEP;
            write_planar_at(&own, time - STEP, &level);
            write_planar_at(&other, time - STEP, &level);
            COUNTING.set(counted);
            worker.pass(1, time, started + Duration::from_millis(step));
            COUNTING.set(false);
            // The test writes faster than real time: the head of the output is where the worker puts it.
            if let Some(output) = worker.output(OUTPUTS) {
                output.set_clock_locked(false);
                output.birth();
            }
        }
    };
    run(1, 500, false);
    let _ = std::fs::metadata("/wbs-router-warm");
    run(500, 1500, true);
    let _ = std::fs::metadata("/wbs-router-done");
    assert_eq!(ALLOCATIONS.get(), 0, "allocations in 1000 warm passes");
    let written = worker.output(OUTPUTS).expect("the output is written");
    let heard = written.read_planar(((start + 1400 * STEP) % written.buffer_length as u64) as usize, 1);
    assert_eq!(heard[0][0], 0.5, "both inputs are heard");
}
