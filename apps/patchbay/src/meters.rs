// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The 5.1 meter tap reader: the main meters (L / R needles and each 5.1 channel), and the stop of all meter
//! captures while the Tap sleeps.
//!
//! Why a separate file: the main meter is one job, apart from the source meters (sources.rs). lib.rs re-exports
//! `meter_reader_loop` (plugin.rs starts it); watchdog.rs calls `stop_meter_captures`.

use crate::sources::chunk_rms;
use crate::{patchbay_data, kill_process};
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use wbs_common::{demand, is_shutting_down, state_lock};

/// The process identifier of the meter tap's parec while it runs.
///
/// Why: the sleep must stop it. The reader clears it before it reaps the process, so a kill never reaches a reused
/// process identifier.
static METER_PARC: Mutex<Option<u32>> = Mutex::new(None);

/// Stops the parecs of all meters, also one that waits on a source that sends nothing.
///
/// Why: while the Tap sleeps (wbs_common::demand), no capture must run. The meter threads start their parecs again
/// when something wants the meters.
pub(crate) fn stop_meter_captures() {
    if let Some(process_id) = *METER_PARC.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) {
        kill_process(process_id, wbs_sys::SIGTERM);
    }
    let data = patchbay_data();
    for (_, slot) in data.source_processes.iter().filter(|(_, process)| process.alive) {
        kill_process(slot.process_id, wbs_sys::SIGTERM);
    }
}

/// Reads the raw PCM (Pulse-Code Modulation) of wbs_meter_tap.monitor (5.1) until shutdown and computes the VU (Volume Unit) ballistics: L / R for the
/// needles and each channel for the 5.1 meter.
///
/// Why: the main meters show the selected source. With an MXL (Media eXchange Layer) source, the needles show that source's meter.
pub fn meter_reader_loop() {
    const CHUNK_FRAMES: usize = 512;
    const CHANNELS: usize = 6;
    let mut buffer = vec![0u8; CHUNK_FRAMES * 2 * CHANNELS]; // s16le 5.1.
    let (mut vu_left_smoothed, mut vu_right_smoothed) = (0.0f64, 0.0f64);
    let mut vu_surround = [0.0f64; CHANNELS];
    while !is_shutting_down() {
        // Asleep (wbs_common::demand): no parec until something wants the meters.
        if demand::wait_awake() {
            continue;
        }
        // The parec is a link of the paths while it reads (wbs_plugin::path::link, the SDP (Session Description Protocol) contract).
        let link = match wbs_plugin::path::link("wbs_meter_tap.monitor", "wbs-patchbay.meter-tap-reader", "patchbay main meters: parec") {
            Ok(held) => held,
            Err(error) => {
                println!("[SAFEGUARD] meter tap parec not started: {error}");
                thread::sleep(Duration::from_secs(5));
                continue;
            }
        };
        let spawned = Command::new("parec")
            .args([
                "--device=wbs_meter_tap.monitor",
                "--format=s16le",
                "--rate=24000",
                "--channels=6",
                "--channel-map=front-left,front-right,front-center,lfe,rear-left,rear-right",
                "--latency-msec=35",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = spawned {
            *METER_PARC.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(child.id());
            if let Some(mut out) = child.stdout.take() {
                while !is_shutting_down() && demand::awake() {
                    if out.read_exact(&mut buffer).is_err() {
                        break;
                    }
                    let rms_left = chunk_rms(&buffer, CHANNELS, 0);
                    let rms_right = chunk_rms(&buffer, CHANNELS, 1);
                    let mut surround_decibels = [0.0f64; CHANNELS];
                    for (channel, smoothed) in vu_surround.iter_mut().enumerate() {
                        *smoothed = 0.75 * *smoothed + 0.25 * chunk_rms(&buffer, CHANNELS, channel);
                        surround_decibels[channel] = wbs_values::round_to_places(20.0 * smoothed.max(1e-5).log10(), 1);
                    }
                    // A filter that copies the 300 milliseconds inertia of a mechanical needle.
                    vu_left_smoothed = 0.75 * vu_left_smoothed + 0.25 * rms_left;
                    vu_right_smoothed = 0.75 * vu_right_smoothed + 0.25 * rms_right;
                    let mut decibels_left = 20.0 * vu_left_smoothed.max(1e-5).log10();
                    let mut decibels_right = 20.0 * vu_right_smoothed.max(1e-5).log10();
                    let mut vu_left = decibels_left + 18.0;
                    let mut vu_right = decibels_right + 18.0;

                    let _state = state_lock();
                    let mut data = patchbay_data();
                    if data.selected_source.starts_with("mxl:") {
                        if let Some(meters) = data.source_meters.get(&data.selected_source) {
                            let meter_of = |key: &str, default: f64| meters.get(key).and_then(|value| value.as_f64()).unwrap_or(default);
                            decibels_left = meter_of("db", -60.0);
                            decibels_right = meter_of("db", -60.0);
                            vu_left = meter_of("vu", -42.0);
                            vu_right = meter_of("vu", -42.0);
                        }
                    }
                    data.meter_51 = surround_decibels;
                    data.meter_levels = [
                        wbs_values::round_to_places(decibels_left, 1),
                        wbs_values::round_to_places(decibels_right, 1),
                        wbs_values::round_to_places(vu_left, 1),
                        wbs_values::round_to_places(vu_right, 1),
                    ];
                }
            }
            *METER_PARC.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
            wbs_sys::kill(child.id(), wbs_sys::SIGTERM);
            let _ = child.wait();
        }
        drop(link);
        thread::sleep(Duration::from_millis(500));
    }
}
