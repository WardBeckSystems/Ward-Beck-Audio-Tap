// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Audio between the two writers and the two readers of the Tap, with a real libmxl (the library of MXL (Media eXchange
//! Layer)): the MXL writer copies an engine flow, and both readers read the copy
//! (WardBeckSystems/WBSps.ca-Site-building-tools#132).
//!
//! It is ignored, so that a run without libmxl does not count as passed. Build libmxl with linux/build-mxl-sdk.sh, then:
//! cargo test -p wbs-mxl-sdk -- --ignored
//!
//! Why a separate program: the engine, the copy loop and the settings are one for each process. No crate depends on the
//! plugin of the engine, so this file has a small engine of its own: the ring of the Tap (wbs-mxl) and its reader of the
//! flows of others. apps/mxl/tests/libmxl_flow.rs tests how the real engine finds such a flow.
#![cfg(unix)]

use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wbs_mxl::{media_now, ClockedWriter, ExternalFlow, MxlFlow};
use wbs_plugin::params::reply_value;
use wbs_plugin::services::{self, FlowInformation};

const RATE: u32 = 48_000;
/// The ring of the source, as the engine's. libmxl makes the ring of the copy a little longer, so the two readers are
/// compared by the index of a sample on the media clock.
const RING: usize = 10 * RATE as usize;
const SOURCE: &str = "wbs-flow-exchange";
/// The samples that are compared: 0.2 seconds.
const COMPARED: usize = 9600;

/// The sample of channel `channel` at sample `position` of the media clock. No two near samples are the same.
fn sample_at(position: u64, channel: usize) -> f64 {
    let step = (position % 1000) as f64 / 2048.0;
    if channel == 0 { step } else { -step }
}

/// Writes the source on the media clock until `stop`.
fn write_source(flow: &MxlFlow, stop: &AtomicBool) {
    let mut writer = ClockedWriter::default();
    while !stop.load(Ordering::SeqCst) {
        let now = media_now(RATE);
        let count = writer.due(now, RATE);
        let from = now - count as u64;
        let channels: Vec<Vec<f64>> = (0..2).map(|channel| (0..count as u64).map(|offset| sample_at(from + offset, channel)).collect()).collect();
        writer.write_at(flow, now, &channels);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// An engine with one flow of its own. It reads each other flow in the domain of the MXL writer.
struct Engine(Arc<MxlFlow>);

impl Engine {
    fn copy(&self, flow_id: &str) -> Option<ExternalFlow> {
        let facts = services::mxl_sdk().flow_information(flow_id)?;
        let folder = std::path::Path::new(&wbs_common::shared_memory_base()).join(wbs_mxl_sdk::SDK_DOMAIN_FOLDER).join(format!("{flow_id}.mxl-flow"));
        Some(ExternalFlow {
            flow_id: facts.flow_id,
            label: facts.label,
            domain_id: facts.domain_id,
            channel_count: facts.channel_count,
            sample_rate: facts.sample_rate,
            quantum: facts.quantum,
            buffer_length: facts.buffer_length,
            folder,
        })
    }
}

impl services::Mxl for Engine {
    fn flow_ids(&self) -> Vec<String> {
        vec![SOURCE.into()]
    }
    fn flow_information(&self, flow_id: &str) -> Option<FlowInformation> {
        if flow_id != SOURCE {
            return services::mxl_sdk().flow_information(flow_id);
        }
        Some(FlowInformation {
            flow_id: SOURCE.into(),
            label: self.0.label.clone(),
            domain_id: self.0.domain_id.clone(),
            channel_count: self.0.channel_count,
            sample_rate: self.0.sample_rate,
            quantum: self.0.quantum,
            buffer_length: self.0.buffer_length,
        })
    }
    fn write_head(&self, flow_id: &str) -> Option<usize> {
        (flow_id == SOURCE).then(|| self.0.write_head())
    }
    fn read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        if flow_id == SOURCE { self.0.read_planar(start, count) } else { Vec::new() }
    }
    fn wbs_write_head(&self, flow_id: &str) -> Option<usize> {
        self.copy(flow_id)?.write_head()
    }
    fn wbs_read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        self.copy(flow_id).map(|flow| flow.read_planar(start, count)).unwrap_or_default()
    }
}

fn get(path: &str, query: &str) -> Value {
    wbs_plugin::route_get(path, query).and_then(|result| reply_value(&result)).unwrap_or_else(|| panic!("no answer from {path}?{query}"))
}

fn post(body: Value) -> Value {
    wbs_plugin::route_post("/api/mxlsdk", &body.to_string()).and_then(|result| reply_value(&result)).unwrap_or_else(|| panic!("refused: {body}"))
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(20), "not reached: {what}: {}", get("/api/mxlsdk", ""));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "needs libmxl: linux/build-mxl-sdk.sh"]
fn both_readers_read_what_the_mxl_writer_copies() {
    let base = wbs_common::shared_memory_base();
    assert!(std::path::Path::new(&base).starts_with(std::env::temp_dir()), "never the rings of a running Tap: {base}");
    wbs_mxl_sdk::plug();
    let sdk = get("/api/mxlsdk", "")["sdk"].clone();
    assert_eq!(sdk["loaded"], true, "libmxl is not loaded ({}): build it with linux/build-mxl-sdk.sh or give WBS_MXL_SO", sdk["error"]);
    println!("libmxl {} from {}", sdk["version"], sdk["path"]);
    wbs_plugin::plugins().into_iter().find(|plugin| plugin.name() == "mxl-sdk").expect("registered").start();

    let source = Arc::new(MxlFlow::new(&base, "domain-exchange", SOURCE, "EXCHANGE", RATE, 2, RING, 256, "generator"));
    source.birth();
    services::provide_mxl(Box::new(Engine(source.clone())));
    let stop = Arc::new(AtomicBool::new(false));
    let play = || {
        let (source, stop) = (source.clone(), stop.clone());
        std::thread::spawn(move || write_source(&source, &stop))
    };
    let writer = play();
    post(json!({"flows": [SOURCE], "writer": true}));
    let copy = || get("/api/mxlsdk", "")["writes"][0].clone();
    wait_for("a second of audio is copied", || copy()["frames"].as_u64() > Some(u64::from(RATE)));
    stop.store(true, Ordering::SeqCst);
    writer.join().unwrap();
    let copied = copy()["flow"].as_str().expect("the id of the copy").to_string();
    assert_eq!((&copy()["from"], &copy()["error"]), (&json!(SOURCE), &json!("")));

    // The copy ends at the same sample of the media clock as the source, and has the same samples before it.
    let head = source.write_head();
    let compare = || get("/api/mxlsdk/compare", &format!("flow={copied}&count={COMPARED}"));
    wait_for("the copy has all of the source", || compare()["mxl"]["head_index"].as_u64().is_some_and(|index| (index % RING as u64) as usize == head));
    let written = source.read_planar((head + RING - COMPARED) % RING, COMPARED);
    let compared = compare();
    let (index, ring) = (compared["mxl"]["head_index"].as_u64().unwrap(), compared["mxl"]["buffer_length"].as_u64().unwrap() as usize);
    let copy_head = (index % ring as u64) as usize;
    let start = (copy_head + ring - COMPARED) % ring;
    assert!(written[0].iter().any(|sample| *sample > 0.4) && written[1].iter().any(|sample| *sample < -0.4), "the source has audio");
    assert_eq!(services::mxl().wbs_read_planar(&copied, start, COMPARED), written, "the reader of the Tap");

    // Both readers side by side, as the page shows them.
    assert_eq!((&compared["match"], compared["equal"].as_u64(), &compared["max_diff"]), (&json!(true), Some(2 * COMPARED as u64), &json!(0.0)), "{compared}");
    assert_eq!((compared["wbs"]["head"].as_u64(), compared["mxl"]["head"].as_u64()), (Some(copy_head as u64), Some(copy_head as u64)), "{compared}");
    assert!(media_now(RATE).abs_diff(index) < 20 * u64::from(RATE), "the copy is on the media clock: {index}");

    // The service that the engine reads through when the MXL reader is in use.
    assert_eq!(post(json!({"reader": "MXL"}))["reader"], "MXL");
    assert!(services::mxl_sdk().reader_in_play());
    let facts = services::mxl_sdk().flow_information(&copied).expect("the facts of the copy");
    assert_eq!((facts.channel_count, facts.sample_rate, facts.buffer_length, facts.label.as_str()), (2, RATE, ring, "EXCHANGE · MXL"));
    assert_eq!(services::mxl_sdk().read_planar(&copied, start, COMPARED), written, "the reader of the SDK");
    post(json!({"reader": "WBS"}));

    // The ring of the Tap is no MXL flow: the MXL reader says so and gives no wrong audio.
    assert!(get("/api/mxlsdk/compare", &format!("flow={SOURCE}"))["error"].as_str().unwrap().contains("the MXL reader cannot open it"));

    // The source is off for longer than its ring, then plays again: the copy is on the media clock, not in the past.
    std::thread::sleep(Duration::from_secs(12));
    stop.store(false, Ordering::SeqCst);
    let writer = play();
    let frames = copy()["frames"].as_u64();
    wait_for("the copy goes on", || copy()["frames"].as_u64() > frames);
    let index = compare()["mxl"]["head_index"].as_u64().unwrap();
    assert!(media_now(RATE).abs_diff(index) < u64::from(RATE), "the copy is {} samples behind the clock", media_now(RATE) - index);
    stop.store(true, Ordering::SeqCst);
    writer.join().unwrap();
    post(json!({"writer": false}));
}
