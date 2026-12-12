// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Bit Spitter batch's flows (wbs_plugin::batch::FLOWS): one ABS-1 bank per flow
//! (`wbs-flow-batch-<key>`, its own width and rate), each pair a different source and
//! tone at -20 dBFS, so every flow sounds and looks like itself. The AES67 transmitters
//! (aes67, /api/batch) send them to their groups; this side only plays them.
//!
//! The flows are made on the first switch-on (not with the engine: the batch is a test
//! rig, its shared memory is only taken when it is used), with a 2 s ring.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::{json, Map, Value};
use wbs_generators::spitter8::{pairs_for, Pair8};
use wbs_plugin::batch::{BatchFlow, FLOWS};

use super::spitters::{SpitterOut, PATTERNS};
use super::MxlFlow;

const RING_SECONDS: usize = 2;
/// Sources taken from PATTERNS: sweep, tone, pink, white, brown, walking 1s (PRBS and
/// min/max are near full scale, whatever the level).
const SOURCES: usize = 6;
const TONES: [f64; 8] = [1000.0, 400.0, 997.0, 440.0, 250.0, 3000.0, 100.0, 12000.0];

static OUTS: OnceLock<Vec<Arc<SpitterOut>>> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Flow `i`'s first settings: pair j plays source (i + j) and tone (i + 3 j), clean, -20 dBFS.
fn pairs(i: usize, b: &BatchFlow) -> Vec<Pair8> {
    (0..pairs_for(b.channels))
        .map(|j| Pair8 {
            pattern: PATTERNS[(i + j) % SOURCES].to_string(),
            level_db: Some(-20.0),
            tone_hz: TONES[(i + 3 * j) % TONES.len()],
            ..Pair8::default()
        })
        .collect()
}

/// "ABS-1 Batch 239.255 local (2 ch, 48 kHz)".
fn label(b: &BatchFlow) -> String {
    let k = b.rate as f64 / 1000.0;
    format!("ABS-1 {} ({} ch, {} kHz)", b.name, b.channels, if k.fract() == 0.0 { format!("{k:.0}") } else { format!("{k}") })
}

fn outs_for(base: &str, domain_id: &str) -> &'static [Arc<SpitterOut>] {
    OUTS.get_or_init(|| {
        FLOWS
            .iter()
            .enumerate()
            .map(|(i, b)| {
                SpitterOut::build(base, domain_id, b.key.to_string(), &b.flow_id(), &label(b), b.channels, b.rate, RING_SECONDS, Some(pairs(i, b)))
            })
            .collect()
    })
}

fn outs() -> &'static [Arc<SpitterOut>] {
    let e = super::engine();
    outs_for(&e.shm_base_dir(), &e.domain_id())
}

/// Hook: the flows, once made.
pub fn live_flows() -> Vec<Arc<MxlFlow>> {
    OUTS.get().map(|v| v.iter().map(|o| o.flow.clone()).collect()).unwrap_or_default()
}

/// Hook: the engine started. A batch that was on plays on.
pub fn on_engine_start(base: &str, domain_id: &str) {
    if ACTIVE.load(Ordering::Acquire) {
        for o in outs_for(base, domain_id) {
            o.flow.ensure_open();
            o.clone().start_worker();
        }
    }
}

/// Hook: the engine stopped (the batch stays on for the next start).
pub fn on_engine_stop() {
    for o in OUTS.get().map(|v| v.as_slice()).unwrap_or_default() {
        o.stop_worker();
        o.flow.close();
    }
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Every synth on or off (off clears the rings: a transmitter left on sends silence).
pub fn set(on: bool) {
    ACTIVE.store(on, Ordering::Release);
    if !on && OUTS.get().is_none() {
        return; // never made: nothing to stop
    }
    let body: Map<String, Value> = json!({"active": on}).as_object().unwrap().clone();
    for o in outs() {
        let _ = o.apply(&body);
    }
}

/// The batch's flows as devices (GET /api/plugins); idle until the batch is first switched on.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let made = OUTS.get();
    FLOWS
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let flow = b.flow_id();
            wbs_plugin::Device {
                id: flow.trim_start_matches("wbs-flow-").to_string(),
                label: label(b),
                kind: "generator".into(),
                on: made.and_then(|v| v.get(i)).is_some_and(|o| o.running()),
                writes: vec![flow],
                endpoints: vec!["/api/batch".into()],
                extra: json!({"channels": b.channels, "rate": b.rate}),
                ..Default::default()
            }
        })
        .collect()
}

/// A batch flow, described (None: not a batch flow).
pub fn describe(flow_id: &str) -> Option<wbs_plugin::services::FlowDesc> {
    OUTS.get()?.iter().find(|o| o.flow.flow_id == flow_id)?.describe()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_flow_its_own_sound() {
        for (i, b) in FLOWS.iter().enumerate() {
            let p = pairs(i, b);
            assert_eq!(p.len(), pairs_for(b.channels));
            assert!(p.iter().all(|x| x.level_db == Some(-20.0) && x.fault == "clean"));
        }
        assert_eq!(label(&FLOWS[1]), "ABS-1 Batch 239.254 local (8 ch, 44.1 kHz)");
        assert_eq!(FLOWS[0].flow_id(), "wbs-flow-batch-239-255");
    }

    #[test]
    fn batch_flows_play_at_their_width_and_rate() {
        let root = std::env::var("WBS_TEST_SCRATCH").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
        let base = std::path::Path::new(&root).join(format!("mxl-batch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.to_string_lossy().into_owned();
        for (i, b) in FLOWS.iter().enumerate().filter(|(_, b)| b.channels == 16 || b.rate != 48000) {
            let o = SpitterOut::build(&base, "dom", b.key.into(), &b.flow_id(), &label(b), b.channels, b.rate, RING_SECONDS, Some(pairs(i, b)));
            o.apply(json!({"active": true}).as_object().unwrap()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(80));
            let w = o.flow.write_head();
            assert!(w > 0, "{}: written", b.key);
            assert_eq!((o.flow.sample_rate, o.flow.channel_count, o.flow.buffer_length), (b.rate, b.channels, b.rate as usize * 2));
            assert_eq!(o.flow.read_planar(0, w).len(), b.channels);
            o.apply(json!({"active": false}).as_object().unwrap()).unwrap();
            assert_eq!(o.status()["running"], false);
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
