// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The answers of the discovery that no other test reaches: an input that the router refuses, and an answer that comes after
//! its question is gone, because the route was taken away or the audio loop let the input go meanwhile
//! (WardBeckSystems/WBSps.ca-Site-building-tools#132).
//!
//! Why a separate file: a late answer needs something to happen while the discovery looks for a flow. The finder of these
//! tests does it. It finds the registered flows, as the home domain does without a finder, so the other tests of this
//! program do not notice it.

use crate::discovery::{Discovery, Wanted, TRY_AGAIN};
use crate::worker::Worker;
use crate::{Output, Router, DESTINATIONS, SAMPLE_RATE};
use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, media_now, registered_flows, ExternalFlow, Locate, MxlFlow, ENGINE_DOMAIN_ID};
use wbs_rackio::{lock, Reader, MAXIMUM_CHANNELS};

thread_local! {
    /// What happens at the next look for a flow on this thread.
    static MEANWHILE: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

struct Finder;

impl Locate for Finder {
    fn shared_memory_base_folder(&self) -> String {
        wbs_common::shared_memory_base()
    }
    fn domain_id(&self) -> String {
        ENGINE_DOMAIN_ID.to_string()
    }
    fn flow(&self, flow_id: &str) -> Option<Arc<MxlFlow>> {
        let found = registered_flows().into_iter().find(|flow| flow.flow_id == flow_id);
        let meanwhile = MEANWHILE.with(|meanwhile| meanwhile.borrow_mut().take());
        if let Some(meanwhile) = meanwhile {
            meanwhile();
        }
        found
    }
    fn external_flow(&self, _flow_id: &str) -> Option<ExternalFlow> {
        None
    }
    fn scan_all_domains(&self) -> serde_json::Value {
        serde_json::Value::Null
    }
    fn flow_ids(&self) -> Vec<String> {
        registered_flows().iter().map(|flow| flow.flow_id.clone()).collect()
    }
}

/// Makes and lists a flow, in the private folder of this test program.
fn source(flow_id: &str, sample_rate: u32, channel_count: usize) -> Arc<MxlFlow> {
    let home = engine();
    assert!(std::path::Path::new(&home.shared_memory_base_folder()).starts_with(std::env::temp_dir()), "never the rings of a running Tap");
    let flow = Arc::new(MxlFlow::new(&home.shared_memory_base_folder(), &home.domain_id(), flow_id, flow_id, sample_rate, channel_count, 4800, 256, "generator"));
    wbs_mxl::register_flow(flow.clone());
    flow
}

/// A discovery that is asked for `flow_id`.
fn asked_for(flow_id: &str) -> Arc<Discovery> {
    wbs_mxl::provide_home(Box::new(Finder));
    let discovery = Arc::new(Discovery::new());
    lock(&discovery.mail).wanted.push(Wanted { flow_id: flow_id.to_string(), ..Wanted::default() });
    discovery
}

/// Does one look, with `meanwhile` while it looks for the flow. Gives the inputs that it answers (true: opened, false: let
/// go) and the reasons that it tells, and takes them out of the mailbox.
fn look(discovery: &Arc<Discovery>, now: Instant, meanwhile: Option<fn(&Discovery)>) -> (Vec<bool>, Vec<String>) {
    let other = discovery.clone();
    MEANWHILE.set(meanwhile.map(|meanwhile| Box::new(move || meanwhile(&other)) as Box<dyn FnOnce()>));
    discovery.look(now, &mut Vec::new());
    MEANWHILE.set(None);
    let mut mail = lock(&discovery.mail);
    let opened = mail.opened.drain(..).map(|(_, reader)| reader.is_some()).collect();
    (opened, mail.failed.drain(..).map(|(_, why)| why).collect())
}

#[test]
fn an_input_of_another_rate_or_too_wide_is_refused_and_told_one_time() {
    let flow_id = "wbs-discovery-refused";
    let discovery = asked_for(flow_id);
    let started = Instant::now();
    assert_eq!(look(&discovery, started, None), (vec![], vec![format!("{flow_id} not found")]));
    source(flow_id, 44_100, 2);
    let refused = (vec![], vec![format!("{flow_id}: 44100 Hz (the router runs at 48 kHz)")]);
    assert_eq!(look(&discovery, started + TRY_AGAIN / 2, None), (vec![], vec![]), "not due yet");
    assert_eq!(look(&discovery, started + TRY_AGAIN, None), refused);
    assert_eq!(look(&discovery, started + 2 * TRY_AGAIN, None), (vec![], vec![]), "the same reason is not told again");
    source(flow_id, SAMPLE_RATE, MAXIMUM_CHANNELS + 1);
    assert_eq!(look(&discovery, started + 3 * TRY_AGAIN, None), (vec![], vec![format!("{flow_id}: {} channels", MAXIMUM_CHANNELS + 1)]));
    assert!(!lock(&discovery.mail).wanted[0].held);
    source(flow_id, SAMPLE_RATE, MAXIMUM_CHANNELS);
    assert_eq!(look(&discovery, started + 4 * TRY_AGAIN, None), (vec![true], vec![]));
    wbs_mxl::unregister_flow(flow_id);
}

#[test]
fn an_answer_for_a_route_that_was_taken_away_is_dropped() {
    let flow_id = "wbs-discovery-unrouted";
    let flow = source(flow_id, SAMPLE_RATE, 1);
    let holders = Arc::strong_count(&flow);
    let discovery = asked_for(flow_id);
    let unroute = |discovery: &Discovery| lock(&discovery.mail).wanted.clear();
    assert_eq!(look(&discovery, Instant::now(), Some(unroute)), (vec![], vec![]));
    assert_eq!(Arc::strong_count(&flow), holders, "the opened reader is closed");
    // The same for a flow that is not there.
    let missing = asked_for("wbs-discovery-nowhere");
    assert_eq!(look(&missing, Instant::now(), Some(unroute)), (vec![], vec![]));
    wbs_mxl::unregister_flow(flow_id);
}

/// The audio loop holds the old flow, which its writer made again; while the discovery looks, the loop lets it go. The answer
/// was for the old question, so it is dropped, and the next look opens the new flow.
#[test]
fn an_answer_that_comes_after_the_loop_let_the_input_go_is_dropped() {
    let flow_id = "wbs-discovery-late";
    let old = source(flow_id, SAMPLE_RATE, 1);
    let discovery = asked_for(flow_id);
    let started = Instant::now();
    assert_eq!(look(&discovery, started, None), (vec![true], vec![]));
    lock(&discovery.mail).wanted[0].stalled = true;
    assert_eq!(look(&discovery, started + TRY_AGAIN, None), (vec![], vec![]), "the flow is still the one that is held");
    let new = source(flow_id, SAMPLE_RATE, 1);
    let holders = Arc::strong_count(&new);
    let let_go = |discovery: &Discovery| {
        let wanted = &mut lock(&discovery.mail).wanted[0];
        (wanted.held, wanted.own, wanted.tried) = (false, None, None);
    };
    assert_eq!(look(&discovery, started + 2 * TRY_AGAIN, Some(let_go)), (vec![], vec![]));
    assert_eq!(Arc::strong_count(&new), holders, "the late reader is closed");
    assert_eq!(look(&discovery, started + 2 * TRY_AGAIN, None), (vec![true], vec![]));
    assert!(lock(&discovery.mail).wanted[0].own.as_ref().is_some_and(|own| Arc::ptr_eq(own, &new) && !Arc::ptr_eq(own, &old)));
    // Made again at a rate that the router does not take: the loop is told to let the old one go.
    lock(&discovery.mail).wanted[0].stalled = true;
    source(flow_id, 44_100, 1);
    let (answers, reasons) = look(&discovery, started + 3 * TRY_AGAIN, None);
    assert_eq!((answers, reasons.len()), (vec![false], 1));
    wbs_mxl::unregister_flow(flow_id);
}

/// A reader that the discovery opened just before its route was taken away is not taken by the audio loop: it goes back, and
/// the discovery closes it.
#[test]
fn the_loop_gives_back_a_reader_that_no_route_wants() {
    wbs_mxl::provide_home(Box::new(Finder));
    let flow_id = "wbs-discovery-given-back";
    let flow = source(flow_id, SAMPLE_RATE, 1);
    let holders = Arc::strong_count(&flow);
    let table: &'static Mutex<Router> = Box::leak(Box::new(Mutex::new(Router { outputs: vec![Output::default(); DESTINATIONS] })));
    lock(table).outputs[DESTINATIONS - 1].inputs = vec![flow_id.to_string()];
    let mut worker = Worker::new(table, wbs_rackio::dropouts::counter("router-discovery-test"));
    let discovery = worker.discovery();
    let started = Instant::now();
    let mut pass = |revision: u64, milliseconds: u64| {
        worker.pass(revision, media_now(SAMPLE_RATE), started + Duration::from_millis(milliseconds));
    };
    pass(1, 0);
    discovery.look(started, &mut Vec::new());
    assert!(matches!(&lock(&discovery.mail).opened[..], [(opened, Some(Reader::Own(_)))] if opened == flow_id));
    assert!(Arc::strong_count(&flow) > holders);
    lock(table).outputs[DESTINATIONS - 1].inputs.clear();
    pass(2, 1);
    pass(2, 2);
    assert!(lock(&discovery.mail).opened.is_empty() && lock(&discovery.mail).wanted.is_empty());
    discovery.look(started + Duration::from_millis(3), &mut Vec::new());
    assert_eq!(Arc::strong_count(&flow), holders, "closed by the discovery");
    wbs_mxl::unregister_flow(flow_id);
}
