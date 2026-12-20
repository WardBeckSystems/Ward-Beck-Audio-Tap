// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The M452S Bit Buddy (Bit Spitter): the test-signal generator that plays into wbs_input_bus, and its looped
//! file.
//!
//! Why a separate file: the Bit Buddy is one job, apart from the test tone (tone.rs). lib.rs re-exports the pub
//! functions; plugin.rs calls them for /api/bitbuddy.

use crate::tone::{spawn_pacat, term_kill};
use crate::{bitbuddy_config, d, kill_pid, py};
use serde_json::{json, Map, Value};
use std::io::Write;
use std::sync::{Mutex, MutexGuard};
use wbs_common::{dry_run, guard};
use wbs_generators::spitter::{SpitterFile, SpitterParams, SpitterSynth};
use wbs_plugin::services;

/// Starts the Bit Buddy (POST /api/bitbuddy). `cfg` is the whole Bit Spitter setting (pattern, level_db, tone_hz, ch_b,
/// ext, ext_locked, fault, sample_rate, pro_mode, audio_data, validity).
///
/// Why: the face starts the generator with its setting. A `sample_rate` that is not an integer gives an error.
pub fn start_bit_buddy(cfg: Map<String, Value>) -> Result<(), String> {
    stop_bit_buddy();
    // The Bit Buddy can run at the same time as the POD-33 tone generator (two flows).
    let sr = py::integer_of(cfg.get("sample_rate").unwrap_or(&json!(48000)))?;
    d().bb_active = true;
    let _ = guard(|| services::mxl().start_generator("bit_spitter"));
    {
        let mut m = cfg;
        m.insert("sample_rate".into(), json!(sr));
        d().bb_config = m;
    }
    wbs_common::spawn_named("bitbuddy", bitbuddy_worker);
    Ok(())
}

/// Stops the Bit Buddy and its pacat. Why: the face, Reset All, the teardown and the watchdog stop it.
pub fn stop_bit_buddy() {
    let mut g = d();
    g.bb_active = false;
    if let Some(pid) = g.bb_pid.take() {
        term_kill(pid);
    }
}

/// Gives the looped file that the Bit Spitter plays (pattern "file"): its name and its stereo PCM.
///
/// Why: the file stays loaded between two starts of the Bit Buddy.
fn bb_file() -> MutexGuard<'static, Option<(String, SpitterFile)>> {
    static FILE: Mutex<Option<(String, SpitterFile)>> = Mutex::new(None);
    FILE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Does POST /api/bitbuddy/file: {name, rate, pcm_b64: s16le stereo} loads a file; {clear: true} removes it.
///
/// Why: the user can play a file of their own as the Bit Spitter's pattern.
pub fn set_bit_buddy_file(data: &Map<String, Value>) -> Result<Value, String> {
    if data.get("clear").map(py::truthy).unwrap_or(false) {
        *bb_file() = None;
        return Ok(json!({"file": null}));
    }
    let b64 = data.get("pcm_b64").and_then(|v| v.as_str()).ok_or("pcm_b64 missing")?;
    let raw = base64_decode(b64)?;
    let pcm: Vec<f32> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
    let rate = data.get("rate").and_then(|v| v.as_f64()).unwrap_or(48000.0);
    let name = data.get("name").and_then(|v| v.as_str()).unwrap_or("file").to_string();
    let secs = pcm.len() as f64 / 2.0 / rate;
    wbs_log::info("bitbuddy", &format!("file loaded: {name} ({secs:.1} s)"));
    *bb_file() = Some((name.clone(), SpitterFile { pcm: std::sync::Arc::new(pcm), rate }));
    Ok(json!({"file": name, "seconds": secs}))
}

/// Decodes standard base64 (the padding and white space are skipped). A bad character gives an error.
///
/// Why: the page sends the file's PCM as base64. The crate has no base64 dependency.
pub(crate) fn base64_decode(s: &str) -> Result<Vec<u8>, String> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        acc = (acc << 6) | val(c).ok_or("bad base64")?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

/// Gives the synth's parameters from the kept setting.
///
/// Why: the Bit Spitter synth (wbs_generators) takes its own parameter type.
pub(crate) fn spitter_params(cfg: &Map<String, Value>) -> SpitterParams {
    let s = |k: &str, d: &str| cfg.get(k).and_then(|v| v.as_str()).unwrap_or(d).to_string();
    let b = |k: &str| cfg.get(k).map(py::truthy).unwrap_or(false);
    let ch_b = s("ch_b", "on");
    let pattern = s("pattern", "sweep");
    SpitterParams {
        file: if pattern == "file" { bb_file().as_ref().map(|(_, f)| f.clone()) } else { None },
        pattern,
        level: match cfg.get("level_db") {
            Some(Value::Null) => None,
            Some(v) => v.as_f64().or(Some(-20.0)),
            None => Some(-20.0),
        },
        tone: cfg.get("tone_hz").and_then(|v| v.as_f64()).unwrap_or(1000.0),
        cycle: ch_b.starts_with("cycle"),
        invert: ch_b.ends_with("invert"),
        b_off: ch_b == "off",
        muted: b("ext") && !b("ext_locked"),
        fault: s("fault", "clean"),
        // the linear sweep's START / STOP / TIME (pattern sweeplin; XTM.WBSps.ca#145)
        lin: {
            let d = wbs_generators::spitter::LinSweep::default();
            let f = |k: &str, v: f64, lo: f64, hi: f64| cfg.get(k).and_then(|x| x.as_f64()).unwrap_or(v).clamp(lo, hi);
            wbs_generators::spitter::LinSweep {
                start_hz: f("sweep_start_hz", d.start_hz, 1.0, 24000.0),
                stop_hz: f("sweep_stop_hz", d.stop_hz, 1.0, 24000.0),
                time_s: f("sweep_time_s", d.time_s, 0.1, 600.0),
            }
        },
    }
}

/// Gives `frames` s16le stereo frames from the synth.
///
/// Why: the Bit Buddy's pacat plays these frames. The function is separate so that a test can check it.
pub fn spitter_chunk(gen: &mut SpitterSynth, frames: usize) -> Vec<u8> {
    let mut raw = Vec::with_capacity(frames * 4);
    for _ in 0..frames {
        let (l, r) = gen.next();
        let q = |v: f64| ((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes();
        raw.extend_from_slice(&q(l));
        raw.extend_from_slice(&q(r));
    }
    raw
}

/// Plays the Bit Buddy into a pacat until it is stopped or replaced.
///
/// Why: the Bit Spitter's signal must reach the TAP's input. A dry run only writes a log line.
fn bitbuddy_worker() {
    let cfg = bitbuddy_config();
    let sr = cfg.get("sample_rate").and_then(|v| v.as_i64()).unwrap_or(48000);
    let params = spitter_params(&cfg);
    if dry_run() {
        println!("[DRY RUN] pacat --playback --device=wbs_input_bus (Ward-Beck M452S Bit Spitter {} @ {sr})", params.pattern);
        return;
    }
    let (mut child, _link) = match spawn_pacat(sr, "Ward-Beck M452S Bit Spitter") {
        Ok(c) => c,
        Err(e) => {
            // As in the Python: an OSError is ignored (logged); a refused link (feedback) plays nothing.
            eprintln!("[WARD BECK TAP] Bit Buddy not started: {e}");
            return;
        }
    };
    let pid = child.id();
    d().bb_pid = Some(pid);
    let mut stdin = child.stdin.take();
    if sr <= 0 {
        eprintln!("[WARD BECK TAP] Bit Buddy Error: float division by zero");
    } else {
        let mut gen = SpitterSynth::new(params, sr as f64);
        loop {
            let active = {
                let g = d();
                g.bb_active && g.bb_pid == Some(pid)
            };
            if !active || !matches!(child.try_wait(), Ok(None)) {
                break;
            }
            let raw = spitter_chunk(&mut gen, 256);
            match stdin.as_mut() {
                Some(s) => {
                    if s.write_all(&raw).and_then(|_| s.flush()).is_err() {
                        break;
                    }
                }
                None => break,
            }
        }
    }
    {
        let mut g = d();
        if g.bb_pid == Some(pid) {
            kill_pid(pid, wbs_sys::SIGTERM);
            g.bb_pid = None;
        }
    }
    drop(stdin);
    let _ = child.wait();
}
