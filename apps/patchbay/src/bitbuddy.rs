// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The M452S Bit Buddy (Bit Spitter): the test-signal generator that plays into wbs_input_bus, and its looped
//! file.
//!
//! Why a separate file: the Bit Buddy is one job, apart from the test tone (tone.rs). lib.rs re-exports the pub
//! functions; plugin.rs calls them for /api/bitbuddy.

use crate::tone::{spawn_pacat, terminate_then_kill};
use crate::{bit_buddy_configuration, patchbay_data, kill_process};
use serde_json::{json, Map, Value};
use std::io::Write;
use std::sync::{Mutex, MutexGuard};
use wbs_common::{dry_run, guard};
use wbs_generators::spitter::{SpitterFile, SpitterParameters, SpitterSynthesizer};
use wbs_plugin::services;

/// Starts the Bit Buddy (POST /api/bitbuddy). `configuration` is the whole Bit Spitter setting (the keys `pattern`, `level_db`, `tone_hz`, `ch_b`,
/// `ext`, `ext_locked`, `fault`, `sample_rate`, `pro_mode`, `audio_data`, `validity`).
///
/// Why: the face starts the generator with its setting. A `sample_rate` that is not an integer gives an error.
pub fn start_bit_buddy(configuration: Map<String, Value>) -> Result<(), String> {
    stop_bit_buddy();
    // The Bit Buddy can run at the same time as the POD-33 tone generator (two flows).
    let sample_rate = wbs_values::whole_number_of(configuration.get("sample_rate").unwrap_or(&json!(48000)))?;
    patchbay_data().bit_buddy_active = true;
    let _ = guard(|| services::mxl().start_generator("bit_spitter"));
    {
        let mut map = configuration;
        map.insert("sample_rate".into(), json!(sample_rate));
        patchbay_data().bit_buddy_configuration = map;
    }
    wbs_common::spawn_named("bitbuddy", bitbuddy_worker);
    Ok(())
}

/// Stops the Bit Buddy and its pacat. Why: the face, Reset All, the teardown and the watchdog stop it.
pub fn stop_bit_buddy() {
    let mut data = patchbay_data();
    data.bit_buddy_active = false;
    if let Some(process_id) = data.bit_buddy_process_id.take() {
        terminate_then_kill(process_id);
    }
}

/// Gives the looped file that the Bit Spitter plays (pattern "file"): its name and its stereo PCM (Pulse-Code Modulation).
///
/// Why: the file stays loaded between two starts of the Bit Buddy.
fn bit_buddy_file() -> MutexGuard<'static, Option<(String, SpitterFile)>> {
    static FILE: Mutex<Option<(String, SpitterFile)>> = Mutex::new(None);
    FILE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Does POST /api/bitbuddy/file: {name, rate, pcm_b64: s16le stereo} loads a file; {clear: true} removes it.
///
/// Why: the user can play a file of their own as the Bit Spitter's pattern.
pub fn set_bit_buddy_file(data: &Map<String, Value>) -> Result<Value, String> {
    if data.get("clear").map(wbs_values::is_switched_on).unwrap_or(false) {
        *bit_buddy_file() = None;
        return Ok(json!({"file": null}));
    }
    let base64_text = data.get("pcm_b64").and_then(|value| value.as_str()).ok_or("pcm_b64 missing")?;
    let raw = base64_decode(base64_text)?;
    let pcm: Vec<f32> = raw.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0).collect();
    let rate = data.get("rate").and_then(|value| value.as_f64()).unwrap_or(48000.0);
    let name = data.get("name").and_then(|value| value.as_str()).unwrap_or("file").to_string();
    let seconds = pcm.len() as f64 / 2.0 / rate;
    wbs_log::information("bitbuddy", &format!("file loaded: {name} ({seconds:.1} s)"));
    *bit_buddy_file() = Some((name.clone(), SpitterFile { samples: std::sync::Arc::new(pcm), rate }));
    Ok(json!({"file": name, "seconds": seconds}))
}

/// Decodes standard base64 (the padding and white space are skipped). A bad character gives an error.
///
/// Why: the page sends the file's PCM as base64. The crate has no base64 dependency.
pub(crate) fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let value_of = |character: u8| -> Option<u32> {
        Some(match character {
            b'A'..=b'Z' => character - b'A',
            b'a'..=b'z' => character - b'a' + 26,
            b'0'..=b'9' => character - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut accumulator, mut bits) = (0u32, 0u32);
    for character in text.bytes() {
        if character == b'=' || character.is_ascii_whitespace() {
            continue;
        }
        accumulator = (accumulator << 6) | value_of(character).ok_or("bad base64")?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((accumulator >> bits) as u8);
            accumulator &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

/// Gives the synthesizer's parameters from the kept setting.
///
/// Why: the Bit Spitter synthesizer (wbs_generators) takes its own parameter type.
pub(crate) fn spitter_parameters(configuration: &Map<String, Value>) -> SpitterParameters {
    let text_of = |key: &str, default: &str| configuration.get(key).and_then(|value| value.as_str()).unwrap_or(default).to_string();
    let flag_of = |key: &str| configuration.get(key).map(wbs_values::is_switched_on).unwrap_or(false);
    let second_channel_mode = text_of("ch_b", "on");
    let pattern = text_of("pattern", "sweep");
    SpitterParameters {
        file: if pattern == "file" { bit_buddy_file().as_ref().map(|(_, file)| file.clone()) } else { None },
        pattern,
        level: match configuration.get("level_db") {
            Some(Value::Null) => None,
            Some(value) => value.as_f64().or(Some(-20.0)),
            None => Some(-20.0),
        },
        tone: configuration.get("tone_hz").and_then(|value| value.as_f64()).unwrap_or(1000.0),
        cycle: second_channel_mode.starts_with("cycle"),
        invert: second_channel_mode.ends_with("invert"),
        second_channel_off: second_channel_mode == "off",
        muted: flag_of("ext") && !flag_of("ext_locked"),
        fault: text_of("fault", "clean"),
        // the linear sweep's START / STOP / TIME (pattern sweeplin; XTM.WBSps.ca#145)
        linear: {
            let defaults = wbs_generators::spitter::LinearSweep::default();
            let clamped = |key: &str, default: f64, low: f64, high: f64| configuration.get(key).and_then(|value| value.as_f64()).unwrap_or(default).clamp(low, high);
            wbs_generators::spitter::LinearSweep {
                start_hertz: clamped("sweep_start_hz", defaults.start_hertz, 1.0, 24000.0),
                stop_hertz: clamped("sweep_stop_hz", defaults.stop_hertz, 1.0, 24000.0),
                time_seconds: clamped("sweep_time_s", defaults.time_seconds, 0.1, 600.0),
            }
        },
    }
}

/// Gives `frames` s16le stereo frames from the synthesizer.
///
/// Why: the Bit Buddy's pacat plays these frames. The function is separate so that a test can check it.
pub fn spitter_chunk(synthesizer: &mut SpitterSynthesizer, frames: usize) -> Vec<u8> {
    let mut raw = Vec::with_capacity(frames * 4);
    for _ in 0..frames {
        let (left, right) = synthesizer.next();
        let quantize = |value: f64| ((value.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes();
        raw.extend_from_slice(&quantize(left));
        raw.extend_from_slice(&quantize(right));
    }
    raw
}

/// Plays the Bit Buddy into a pacat until it is stopped or replaced.
///
/// Why: the Bit Spitter's signal must reach the TAP's input. A dry run only writes a log line.
fn bitbuddy_worker() {
    let configuration = bit_buddy_configuration();
    let sample_rate = configuration.get("sample_rate").and_then(|value| value.as_i64()).unwrap_or(48000);
    let params = spitter_parameters(&configuration);
    if dry_run() {
        println!("[DRY RUN] pacat --playback --device=wbs_input_bus (Ward-Beck M452S Bit Spitter {} @ {sample_rate})", params.pattern);
        return;
    }
    let (mut child, _link) = match spawn_pacat(sample_rate, "Ward-Beck M452S Bit Spitter") {
        Ok(spawned) => spawned,
        Err(error) => {
            // As in the Python: an OSError is ignored (logged); a refused link (feedback) plays nothing.
            eprintln!("[WARD BECK TAP] Bit Buddy not started: {error}");
            return;
        }
    };
    let process_id = child.id();
    patchbay_data().bit_buddy_process_id = Some(process_id);
    let mut stdin = child.stdin.take();
    if sample_rate <= 0 {
        eprintln!("[WARD BECK TAP] Bit Buddy Error: float division by zero");
    } else {
        let mut synthesizer = SpitterSynthesizer::new(params, sample_rate as f64);
        loop {
            let active = {
                let data = patchbay_data();
                data.bit_buddy_active && data.bit_buddy_process_id == Some(process_id)
            };
            if !active || !matches!(child.try_wait(), Ok(None)) {
                break;
            }
            let raw = spitter_chunk(&mut synthesizer, 256);
            match stdin.as_mut() {
                Some(input) => {
                    if input.write_all(&raw).and_then(|_| input.flush()).is_err() {
                        break;
                    }
                }
                None => break,
            }
        }
    }
    {
        let mut data = patchbay_data();
        if data.bit_buddy_process_id == Some(process_id) {
            kill_process(process_id, wbs_sys::SIGTERM);
            data.bit_buddy_process_id = None;
        }
    }
    drop(stdin);
    let _ = child.wait();
}
