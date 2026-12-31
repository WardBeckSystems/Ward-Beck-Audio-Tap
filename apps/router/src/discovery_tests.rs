// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the discovery: an answer that comes late, a route that is taken away, and a flow that the router cannot
//! take (WardBeckSystems/WBSps.ca-Site-building-tools#132).
//!
//! Why a separate file: they drive the two halves of one look (`questions`, `deliver`) with a change between them. On
//! the real threads that moment is too short to hit.

use crate::discovery::{open_input, Discovery, Wanted, TRY_AGAIN};
use crate::worker::Worker;
use crate::{Output, Router, DESTINATIONS, OUTPUTS, SAMPLE_RATE};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, media_now, MxlFlow};
use wbs_rackio::{lock, Reader, MAXIMUM_CHANNELS};

/// Makes and registers a flow of this process. It takes the place of one with the same id.
fn source(flow_id: &str, sample_rate: u32, channel_count: usize) -> Arc<MxlFlow> {
    // The rings of a test are in a folder of its own (wbs_log::test_folder), not in one that two programs share.
    std::env::remove_var("WBS_SHM_BASE");
    let mxl_engine = engine();
    assert!(std::path::Path::new(&mxl_engine.shared_memory_base_folder()).starts_with(std::env::temp_dir()), "never the rings of a running Tap");
    let flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), flow_id, flow_id, sample_rate, channel_count, sample_rate as usize, 256, "generator"));
    flow.birth();
    wbs_mxl::register_flow(flow.clone());
    flow
}

/// A discovery that wants `flow_id`.
fn wanting(flow_id: &str) -> Discovery {
    let discovery = Discovery::new();
    lock(&discovery.mail).wanted.push(Wanted { flow_id: flow_id.into(), ..Wanted::default() });
    discovery
}

/// Does the first half of a look, then `meanwhile`, then the second half.
fn look_with(discovery: &Discovery, now: Instant, meanwhile: impl FnOnce(&Discovery)) {
    let answers = discovery
        .questions(now, &mut Vec::new())
        .into_iter()
        .map(|question| {
            let answer = open_input(&question.0);
            (question, answer)
        })
        .collect::<Vec<_>>();
    assert_eq!(answers.len(), 1, "one input is due");
    meanwhile(discovery);
    discovery.deliver(answers, now);
}

/// Gives the numbers of (opened, failed) entries in the mailbox.
fn waiting(discovery: &Discovery) -> (usize, usize) {
    let mail = lock(&discovery.mail);
    (mail.opened.len(), mail.failed.len())
}

#[test]
fn an_answer_for_a_route_that_is_gone_is_dropped() {
    let _flow = source("wbs-test-discovery-gone", SAMPLE_RATE, 1);
    for flow_id in ["wbs-test-discovery-gone", "wbs-test-discovery-absent"] {
        let discovery = wanting(flow_id);
        look_with(&discovery, Instant::now(), |discovery| lock(&discovery.mail).wanted.clear());
        assert_eq!(waiting(&discovery), (0, 0), "{flow_id}: no reader and no reason for a route that is gone");
    }
    let discovery = wanting("wbs-test-discovery-gone");
    look_with(&discovery, Instant::now(), |_| {});
    assert_eq!(waiting(&discovery), (1, 0), "the same answer in time is taken");
}

#[test]
fn a_late_answer_does_not_replace_what_the_loop_holds_now() {
    let flow_id = "wbs-test-discovery-late";
    let first = source(flow_id, SAMPLE_RATE, 1);
    // Not held when asked, held when answered.
    let discovery = wanting(flow_id);
    look_with(&discovery, Instant::now(), |discovery| lock(&discovery.mail).wanted[0].held = true);
    assert_eq!(waiting(&discovery), (0, 0), "the loop has a reader already");

    // Held and stalled when asked. The loop lets it go, or holds a newer flow, before the answer.
    let second = source(flow_id, SAMPLE_RATE, 2);
    for now_held in [None, Some(second)] {
        let discovery = wanting(flow_id);
        {
            let mut mail = lock(&discovery.mail);
            let wanted = &mut mail.wanted[0];
            (wanted.held, wanted.stalled, wanted.own) = (true, true, Some(first.clone()));
        }
        look_with(&discovery, Instant::now(), |discovery| {
            let mut mail = lock(&discovery.mail);
            let wanted = &mut mail.wanted[0];
            (wanted.held, wanted.own) = (now_held.is_some(), now_held.clone());
        });
        assert_eq!(waiting(&discovery), (0, 0), "an answer about another flow object");
    }
}

/// A flow at another rate, or with more channels than a reader takes, is refused with its reason, told one time.
#[test]
fn an_input_that_the_router_cannot_take_is_refused_with_the_reason() {
    let _flows = (source("wbs-test-discovery-rate", 44_100, 2), source("wbs-test-discovery-wide", SAMPLE_RATE, MAXIMUM_CHANNELS + 1));
    for (flow_id, reason) in [
        ("wbs-test-discovery-rate", "wbs-test-discovery-rate: 44100 Hz (the router runs at 48 kHz)".to_string()),
        ("wbs-test-discovery-wide", format!("wbs-test-discovery-wide: {} channels", MAXIMUM_CHANNELS + 1)),
    ] {
        let discovery = wanting(flow_id);
        let start = Instant::now();
        assert_eq!(discovery.look(start, &mut Vec::new()), Some(TRY_AGAIN));
        assert_eq!(lock(&discovery.mail).failed, [(flow_id.to_string(), reason)]);
        assert!(lock(&discovery.mail).opened.is_empty() && !lock(&discovery.mail).wanted[0].held);
        discovery.look(start + TRY_AGAIN, &mut Vec::new());
        assert_eq!(waiting(&discovery), (0, 1), "the same reason is told one time");
    }
}

/// A stalled input whose writer makes it again at a rate that the router cannot take is let go, with the reason.
#[test]
fn an_input_made_again_at_another_rate_is_let_go() {
    let flow_id = "wbs-test-discovery-again";
    let first = source(flow_id, SAMPLE_RATE, 1);
    let _again = source(flow_id, 96_000, 1);
    let discovery = wanting(flow_id);
    {
        let mut mail = lock(&discovery.mail);
        let wanted = &mut mail.wanted[0];
        (wanted.held, wanted.stalled, wanted.own) = (true, true, Some(first));
    }
    discovery.look(Instant::now(), &mut Vec::new());
    let mail = lock(&discovery.mail);
    assert!(matches!(mail.opened.as_slice(), [(opened, None)] if opened == flow_id), "the loop is told to let it go");
    assert_eq!(mail.failed.len(), 1);
    assert!(!mail.wanted[0].held && mail.wanted[0].own.is_none());
}

/// Waits until only the test and the register of flows hold `flow`, and tells if that comes within 5 seconds.
///
/// Why a wait, and not one count: a look at the register (`wbs_mxl::registered_flows`, also each `Reader::open` of a test
/// beside this one) holds every flow for a moment. A reader that stays open holds it for ever.
fn no_reader_holds(flow: &Arc<MxlFlow>) -> bool {
    let start = Instant::now();
    while Arc::strong_count(flow) != 2 {
        if start.elapsed() > Duration::from_secs(5) {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

/// A reader that arrives after its route is gone, and a reader of a route that is taken away, both go back to the
/// discovery, which closes them.
#[test]
fn the_reader_of_a_removed_route_is_closed_by_the_discovery() {
    let flow_id = "wbs-test-discovery-removed";
    let flow = source(flow_id, SAMPLE_RATE, 1);
    let table: &'static Mutex<Router> = Box::leak(Box::new(Mutex::new(Router { outputs: vec![Output::default(); DESTINATIONS] })));
    let route = |on: bool| lock(table).outputs[OUTPUTS + 119].inputs = if on { vec![flow_id.to_string()] } else { Vec::new() };
    let mut worker = Worker::new(table, wbs_rackio::dropouts::counter("router-discovery-test"));
    let discovery = worker.discovery();
    let (time, now) = (media_now(SAMPLE_RATE), Instant::now());
    let mut closing: Vec<Reader> = Vec::new();
    assert!(no_reader_holds(&flow));

    // Taken by the loop, then the route goes.
    route(true);
    worker.pass(1, time, now);
    discovery.look(now, &mut closing);
    worker.pass(1, time, now);
    assert!(Arc::strong_count(&flow) > 2, "the loop reads the flow");
    route(false);
    worker.pass(2, time, now);
    assert_eq!(lock(&discovery.mail).retired.len(), 1, "the loop closes nothing itself");
    discovery.look(now, &mut closing);
    assert!(no_reader_holds(&flow), "closed");

    // Opened, and the route goes before the loop takes the reader.
    route(true);
    worker.pass(3, time, now);
    discovery.look(now, &mut closing);
    assert_eq!(waiting(&discovery), (1, 0));
    route(false);
    worker.pass(4, time, now);
    assert_eq!(lock(&discovery.mail).retired.len(), 1);
    discovery.look(now, &mut closing);
    assert!(no_reader_holds(&flow), "closed");
}
