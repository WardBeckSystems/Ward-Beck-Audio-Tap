// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The 5.1 meter tap reader: the main meters (L / R needles and each 5.1 channel), and the stop of all meter
//! captures while the Tap sleeps.
//!
//! Why a separate file: the main meter is one job, apart from the source meters (sources.rs). lib.rs re-exports
//! `meter_reader_loop` (plugin.rs starts it); watchdog.rs calls `stop_meter_captures`.

use crate::sources::chunk_rms;
use crate::{d, kill_pid, py};
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use wbs_common::{demand, is_shutting_down, state_lock};

/// The pid of the meter tap's parec while it runs.
///
/// Why: the sleep must stop it. The reader clears it before it reaps the process, so a kill never reaches a reused
/// pid.
static METER_PARC: Mutex<Option<u32>> = Mutex::new(None);

/// Stops the parecs of all meters, also one that waits on a source that sends nothing.
///
/// Why: while the Tap sleeps (wbs_common::demand), no capture must run. The meter threads start their parecs again
/// when something wants the meters.
pub(crate) fn stop_meter_captures() {
    if let Some(pid) = *METER_PARC.lock().unwrap_or_else(|e| e.into_inner()) {
        kill_pid(pid, wbs_sys::SIGTERM);
    }
    let g = d();
    for (_, slot) in g.source_procs.iter().filter(|(_, s)| s.alive) {
        kill_pid(slot.pid, wbs_sys::SIGTERM);
    }
}

/// Reads the raw PCM of wbs_meter_tap.monitor (5.1) until shutdown and computes the VU ballistics: L / R for the
/// needles and each channel for the 5.1 meter.
///
/// Why: the main meters show the selected source. With an MXL source, the needles show that source's meter.
pub fn meter_reader_loop() {
    const CHUNK_FRAMES: usize = 512;
    const CH: usize = 6;
    let mut buf = vec![0u8; CHUNK_FRAMES * 2 * CH]; // s16le 5.1.
    let (mut vu_l, mut vu_r) = (0.0f64, 0.0f64);
    let mut vu51 = [0.0f64; CH];
    while !is_shutting_down() {
        // Asleep (wbs_common::demand): no parec until something wants the meters.
        if demand::wait_awake() {
            continue;
        }
        // The parec is a link of the paths while it reads (wbs_plugin::path::link, the SDP contract).
        let link = match wbs_plugin::path::link("wbs_meter_tap.monitor", "wbs-patchbay.meter-tap-reader", "patchbay main meters: parec") {
            Ok(l) => l,
            Err(e) => {
                println!("[SAFEGUARD] meter tap parec not started: {e}");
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
            *METER_PARC.lock().unwrap_or_else(|e| e.into_inner()) = Some(child.id());
            if let Some(mut out) = child.stdout.take() {
                while !is_shutting_down() && demand::awake() {
                    if out.read_exact(&mut buf).is_err() {
                        break;
                    }
                    let rms_l = chunk_rms(&buf, CH, 0);
                    let rms_r = chunk_rms(&buf, CH, 1);
                    let mut c51 = [0.0f64; CH];
                    for (c, v) in vu51.iter_mut().enumerate() {
                        *v = 0.75 * *v + 0.25 * chunk_rms(&buf, CH, c);
                        c51[c] = py::round(20.0 * v.max(1e-5).log10(), 1);
                    }
                    // A filter that copies the 300 ms inertia of a mechanical needle.
                    vu_l = 0.75 * vu_l + 0.25 * rms_l;
                    vu_r = 0.75 * vu_r + 0.25 * rms_r;
                    let mut db_l = 20.0 * vu_l.max(1e-5).log10();
                    let mut db_r = 20.0 * vu_r.max(1e-5).log10();
                    let mut vu_left = db_l + 18.0;
                    let mut vu_right = db_r + 18.0;

                    let _g = state_lock();
                    let mut g = d();
                    if g.selected_source.starts_with("mxl:") {
                        if let Some(sm) = g.source_meters.get(&g.selected_source) {
                            let f = |k: &str, dflt: f64| sm.get(k).and_then(|v| v.as_f64()).unwrap_or(dflt);
                            db_l = f("db", -60.0);
                            db_r = f("db", -60.0);
                            vu_left = f("vu", -42.0);
                            vu_right = f("vu", -42.0);
                        }
                    }
                    g.meter_51 = c51;
                    g.meter_levels = [
                        py::round(db_l, 1),
                        py::round(db_r, 1),
                        py::round(vu_left, 1),
                        py::round(vu_right, 1),
                    ];
                }
            }
            *METER_PARC.lock().unwrap_or_else(|e| e.into_inner()) = None;
            wbs_sys::kill(child.id(), wbs_sys::SIGTERM);
            let _ = child.wait();
        }
        drop(link);
        thread::sleep(Duration::from_millis(500));
    }
}
