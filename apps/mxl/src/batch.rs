// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The flows of the Bit Spitter batch (wbs_plugin::batch::FLOWS): one M452F bank for each flow
//! (`wbs-flow-batch-<key>`, with its own width and rate). Each pair plays a different source and tone at −20 dBFS (decibels relative to full scale),
//! so that each flow sounds and looks different from the others. The AES67 (Audio Engineering Society standard 67) transmitters (aes67, /api/batch) send
//! them to their groups. This file only plays them.
//!
//! The flows are made at the first switch-on, not with the engine. The batch is a test rig, so it takes its shared
//! memory only when it is used. Each flow has a 2-second ring.
//!
//! Why a separate file: the batch is one generator set, with its own switch. It uses the spitter banks of
//! spitters.rs. Users: lib.rs (devices), spitters.rs (the hooks), service.rs (`set`, `active`, `describe`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::{json, Map, Value};
use wbs_generators::spitter8::{pairs_for, Pair8};
use wbs_plugin::batch::{BatchFlow, FLOWS};

use super::spitters::{SpitterOut, PATTERNS};
use super::MxlFlow;

/// The ring length of a batch flow, in seconds. Why: a test rig needs less memory than the engine flows.
const RING_SECONDS: usize = 2;
/// The number of sources taken from PATTERNS: sweep, tone, pink, white, brown, walking 1s.
/// Why: PRBS (pseudo-random binary sequence) and the minimum / maximum pattern are near full scale at all levels, so the batch does not use them.
const SOURCES: usize = 6;
/// The tones of the pairs, in hertz. Why: each pair gets a different tone.
const TONES: [f64; 8] = [1000.0, 400.0, 997.0, 440.0, 250.0, 3000.0, 100.0, 12000.0];

/// The batch banks, made at the first switch-on. Why: the batch takes memory only when it is used.
static BANKS: OnceLock<Vec<Arc<SpitterOut>>> = OnceLock::new();
/// True while the batch is on. Why: a batch that was on plays again after an engine start.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Gives the first settings of flow `flow_index`: pair `pair_index` plays source (flow_index + pair_index) and tone
/// (flow_index + 3 × pair_index), clean, −20 dBFS.
/// Why: each flow must sound different from the others.
fn pairs(flow_index: usize, batch_flow: &BatchFlow) -> Vec<Pair8> {
    (0..pairs_for(batch_flow.channels))
        .map(|pair_index| Pair8 {
            pattern: PATTERNS[(flow_index + pair_index) % SOURCES].to_string(),
            level_decibels: Some(-20.0),
            tone_hertz: TONES[(flow_index + 3 * pair_index) % TONES.len()],
            ..Pair8::default()
        })
        .collect()
}

/// Gives the label of a batch flow, for example "M452F Batch 239.255 local (2 channels, 48 kilohertz)" (the label itself keeps its short units).
/// Why: the router and the meters show it.
fn label(batch_flow: &BatchFlow) -> String {
    let kilohertz = batch_flow.rate as f64 / 1000.0;
    format!("M452F {} ({} ch, {} kHz)", batch_flow.name, batch_flow.channels, if kilohertz.fract() == 0.0 { format!("{kilohertz:.0}") } else { format!("{kilohertz}") })
}

/// Gives the batch banks, and makes them at the first call. Why: the banks are made only when they are used.
fn banks_for(base: &str, domain_id: &str) -> &'static [Arc<SpitterOut>] {
    BANKS.get_or_init(|| {
        FLOWS
            .iter()
            .enumerate()
            .map(|(flow_index, batch_flow)| {
                SpitterOut::build(base, domain_id, batch_flow.key.to_string(), &batch_flow.flow_id(), &label(batch_flow), batch_flow.channels, batch_flow.rate, RING_SECONDS, Some(pairs(flow_index, batch_flow)))
            })
            .collect()
    })
}

/// Gives the batch banks in the engine's domain. Why: `set` uses them.
fn banks() -> &'static [Arc<SpitterOut>] {
    let media_engine = super::engine();
    banks_for(&media_engine.shared_memory_base_directory(), &media_engine.domain_id())
}

/// Gives the batch flows, after they are made (none before). Why: the hook of spitters.rs lists them.
pub fn live_flows() -> Vec<Arc<MxlFlow>> {
    BANKS.get().map(|banks| banks.iter().map(|bank| bank.flow.clone()).collect()).unwrap_or_default()
}

/// The hook for the engine start: a batch that was on plays again. Why: spitters.rs calls it from the engine start.
pub fn on_engine_start(base: &str, domain_id: &str) {
    if ACTIVE.load(Ordering::Acquire) {
        for bank in banks_for(base, domain_id) {
            bank.flow.ensure_open();
            bank.clone().start_worker();
        }
    }
}

/// Follows the test signal switch (transmit and TEST MODE): off stops the synthesizers and clears the rings, on plays them
/// again when the batch is on. The batch stays on (ACTIVE) in both cases.
///
/// Why: TEST MODE holds the batch, and gives it back as it was left.
pub fn on_transmit(allowed: bool) {
    for bank in BANKS.get().map(|banks| banks.as_slice()).unwrap_or_default() {
        if !allowed {
            bank.stop_worker();
            bank.flow.clear();
        } else if ACTIVE.load(Ordering::Acquire) {
            bank.flow.ensure_open();
            bank.clone().start_worker();
        }
    }
}

/// The hook for the engine stop: the workers stop and the flows close. The batch stays on for the next start.
/// Why: spitters.rs calls it from the engine stop.
pub fn on_engine_stop() {
    for bank in BANKS.get().map(|banks| banks.as_slice()).unwrap_or_default() {
        bank.stop_worker();
        bank.flow.close();
    }
}

/// Gives true while the batch is on. Why: /api/batch shows it.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Sets every synthesizer of the batch on or off. Off clears the rings, so that a transmitter that stays on sends silence.
/// Why: /api/batch switches the batch (through services::Mxl::set_batch).
pub fn set(on: bool) {
    ACTIVE.store(on, Ordering::Release);
    if !on && BANKS.get().is_none() {
        return; // Never made: there is nothing to stop.
    }
    let body: Map<String, Value> = json!({"active": on}).as_object().unwrap().clone();
    for bank in banks() {
        let _ = bank.apply(&body);
    }
}

/// Gives the batch flows as devices (GET /api/plugins). They are idle until the first switch-on.
/// Why: each plugin lists its instances.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let made = BANKS.get();
    FLOWS
        .iter()
        .enumerate()
        .map(|(flow_index, batch_flow)| {
            let flow = batch_flow.flow_id();
            wbs_plugin::Device {
                id: flow.trim_start_matches("wbs-flow-").to_string(),
                label: label(batch_flow),
                kind: "generator".into(),
                on: made.and_then(|banks| banks.get(flow_index)).is_some_and(|bank| bank.running()),
                writes: vec![flow],
                endpoints: vec!["/api/batch".into()],
                extra: json!({"channels": batch_flow.channels, "rate": batch_flow.rate}),
                ..Default::default()
            }
        })
        .collect()
}

/// Gives the description of a batch flow (None: not a batch flow). Why: the SDP (Session Description Protocol) i= line and the pages show it.
pub fn describe(flow_id: &str) -> Option<wbs_plugin::services::FlowDescription> {
    BANKS.get()?.iter().find(|bank| bank.flow.flow_id == flow_id)?.describe()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks the first settings and the labels of the batch flows. Why: each flow must be different.
    #[test]
    fn every_flow_its_own_sound() {
        for (flow_index, batch_flow) in FLOWS.iter().enumerate() {
            let pairs_of_flow = pairs(flow_index, batch_flow);
            assert_eq!(pairs_of_flow.len(), pairs_for(batch_flow.channels));
            assert!(pairs_of_flow.iter().all(|pair| pair.level_decibels == Some(-20.0) && pair.fault == "clean"));
        }
        assert_eq!(label(&FLOWS[1]), "M452F Batch 239.254 local (8 ch, 44.1 kHz)");
        assert_eq!(FLOWS[0].flow_id(), "wbs-flow-batch-239-255");
    }

    /// Checks that the 16-channel and odd-rate flows play at their width and rate. Why: the transmitters send them as they are.
    #[test]
    fn batch_flows_play_at_their_width_and_rate() {
        let _serial_guard = wbs_common::profile::serial();
        wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Full); // the default profile transmits nothing
        wbs_common::profile::set_test_mode_unsaved(true);
        let root = std::env::var("WBS_TEST_SCRATCH").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
        let base = std::path::Path::new(&root).join(format!("mxl-batch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.to_string_lossy().into_owned();
        for (flow_index, batch_flow) in FLOWS.iter().enumerate().filter(|(_, batch_flow)| batch_flow.channels == 16 || batch_flow.rate != 48000) {
            let bank = SpitterOut::build(&base, "dom", batch_flow.key.into(), &batch_flow.flow_id(), &label(batch_flow), batch_flow.channels, batch_flow.rate, RING_SECONDS, Some(pairs(flow_index, batch_flow)));
            bank.apply(json!({"active": true}).as_object().unwrap()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(80));
            let written = bank.flow.write_head();
            assert!(written > 0, "{}: written", batch_flow.key);
            assert_eq!((bank.flow.sample_rate, bank.flow.channel_count, bank.flow.buffer_length), (batch_flow.rate, batch_flow.channels, batch_flow.rate as usize * 2));
            assert_eq!(bank.flow.read_planar(0, written).len(), batch_flow.channels);
            bank.apply(json!({"active": false}).as_object().unwrap()).unwrap();
            assert_eq!(bank.status()["running"], false);
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
