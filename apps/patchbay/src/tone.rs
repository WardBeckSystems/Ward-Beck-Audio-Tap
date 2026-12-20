// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The POD-33 test tone: the tone setting (ToneSpec), the four REFs, and the monitor stream that plays the REFs
//! that are listened to into wbs_input_bus.
//!
//! Why a separate file: the test tone is one job, apart from the Bit Buddy (bitbuddy.rs). lib.rs re-exports the pub
//! items; plugin.rs calls them for /api/test_tone; bitbuddy.rs uses `spawn_pacat` and `term_kill`.

use crate::{patchbay_data, kill_process, py, REFERENCE_TONES};
use serde_json::{json, Map, Value};
use std::io::Write;
use std::process::{Command, Stdio};
use wbs_common::{dry_run, guard};
use wbs_plugin::services;

/// Starts a pacat that plays s16le stereo at `rate` into wbs_input_bus, in its own session, with its path link
/// (stream -> wbs_input_bus). Keep the link while the pacat plays. Err: the link was refused (a loop) or the spawn
/// failed; nothing plays.
///
/// Why: the monitor stream and the Bit Buddy play into the TAP's input this way; each PipeWire connection is a link
/// of the paths (wbs_plugin::path::link, the SDP contract).
pub(crate) fn spawn_pacat(rate: i64, stream_name: &str) -> Result<(std::process::Child, wbs_plugin::path::Link), String> {
    let link = wbs_plugin::path::link(stream_name, "wbs_input_bus", format!("patchbay {stream_name}: pacat"))?;
    let mut cmd = Command::new("pacat");
    cmd.args([
        "--playback".to_string(),
        "--device=wbs_input_bus".to_string(),
        "--format=s16le".to_string(),
        format!("--rate={rate}"),
        "--channels=2".to_string(),
        "--latency-msec=20".to_string(),
        format!("--stream-name={stream_name}"),
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    wbs_sys::new_session(&mut cmd);
    cmd.spawn().map(|c| (c, link)).map_err(|e| e.to_string())
}

/// Sends SIGTERM and then SIGKILL to a process (Python Popen.terminate(); Popen.kill()).
///
/// Why: a generator's pacat must stop at once.
pub(crate) fn term_kill(pid: u32) {
    kill_process(pid, wbs_sys::SIGTERM);
    kill_process(pid, wbs_sys::SIGKILL);
}

/// The setting of one POD-33 output: the left frequency, an optional different right frequency (split tones such as
/// 1 kHz / 4 kHz), the level, the channel / phase, the beeps and the pulses.
///
/// Why: each REF has its own setting. POST /api/test_tone sends it (Python start_test_tone(freq): int(freq)).
#[derive(Clone, Debug, PartialEq)]
pub struct ToneSpec {
    pub freq: f64,
    pub freq_r: Option<f64>,
    pub level_db: f64,
    /// stereo | left | right | invert.
    pub channel: String,
    /// The beeps each second (a beep each 1/n s, the tone on for half of it). 0: steady.
    pub beep_hz: f64,
    /// Beep the left channel only (stereo ident).
    pub beep_left: bool,
    /// The pulses each second (1, 2, 10): a PPS_MS burst of a PPS_HZ square wave at the start of each 1/n s (in place
    /// of the tone). 0: none. It has priority over beep_hz.
    pub pps: f64,
}

/// The length of a PPS pulse, in ms. Why: a pulse is a low square wave (PPS_HZ) for PPS_MS at each tick.
pub const PPS_MS: f64 = 10.0;
/// The frequency of a PPS pulse's square wave, in Hz. Why: a low pulse is easy to see and to hear.
pub const PPS_HZ: f64 = 400.0;

/// Gives where this machine's clock (NTP disciplined) is in the current second, in 48 kHz samples.
///
/// Why: the beeps and the pulses count from it, so each tick falls on the UTC second (and its 1/n s).
pub fn ntp_sample() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    u64::from(now.subsec_nanos()) * 48 / 1_000_000
}

/// Tells if the tone is gated off at `sample` (48 kHz, counted from a UTC second).
///
/// Why: the beeps and the pulses switch the tone on and off by this rule.
pub fn gated_off(spec: &ToneSpec, sample: u64) -> bool {
    let t = sample as f64 / 48000.0;
    if spec.pps > 0.0 {
        (t * spec.pps).fract() >= PPS_MS / 1000.0 * spec.pps
    } else if spec.beep_hz > 0.0 {
        (t * spec.beep_hz).fract() >= 0.5
    } else {
        false
    }
}

impl Default for ToneSpec {
    /// Gives 1 kHz at -18 dBFS, stereo, steady. Why: this is the standard line-up tone.
    fn default() -> Self {
        ToneSpec { freq: 1000.0, freq_r: None, level_db: -18.0, channel: "stereo".into(), beep_hz: 0.0, beep_left: false, pps: 0.0 }
    }
}

impl ToneSpec {
    /// Reads a /api/test_tone body: freq, freq_r, level_db, channel, beep_hz, beep_left, pps (a missing field: the
    /// default).
    ///
    /// Why: the face sends the setting in this form. A `freq` that is not an integer gives an error.
    pub fn from_body(data: &Map<String, Value>) -> Result<Self, String> {
        let d = ToneSpec::default();
        Ok(ToneSpec {
            freq: py::integer_of(data.get("freq").unwrap_or(&json!(1000)))? as f64,
            freq_r: data.get("freq_r").and_then(|v| v.as_f64()).filter(|f| *f > 0.0),
            level_db: data.get("level_db").and_then(|v| v.as_f64()).unwrap_or(d.level_db),
            channel: data.get("channel").and_then(|v| v.as_str()).unwrap_or("stereo").to_string(),
            beep_hz: data.get("beep_hz").and_then(|v| v.as_f64()).unwrap_or(0.0).clamp(0.0, 20.0),
            beep_left: data.get("beep_left").map(py::truthy).unwrap_or(false),
            pps: data.get("pps").and_then(|v| v.as_f64()).unwrap_or(0.0).clamp(0.0, 100.0),
        })
    }
}

impl ToneSpec {
    /// Gives the setting as JSON. Why: the MXL generator takes each REF's setting in this form.
    pub fn to_json(&self) -> Value {
        json!({"freq": self.freq, "freq_r": self.freq_r, "level_db": self.level_db, "channel": self.channel, "beep_hz": self.beep_hz, "beep_left": self.beep_left, "pps": self.pps})
    }
}

/// Starts the old single tone (a body with no `ref`): REF 1 on with `specification`, in the monitor stream.
///
/// Why: older pages and the old toggle use one tone.
pub fn start_test_tone(spec: ToneSpec) -> Result<(), String> {
    set_ref(0, true, Some(true), Some(spec))
}

/// Sets REF `n`: on or off, in the monitor stream or not, and its setting (None: no change). Its flow changes at once.
/// The other REFs do not change.
///
/// Why: each REF works alone (user, 2026-12-09: "none of these should work in partnership with one another").
pub fn set_ref(n: usize, active: bool, listen: Option<bool>, spec: Option<ToneSpec>) -> Result<(), String> {
    if n >= REFERENCE_TONES {
        return Err(format!("ref {n}: the POD-33 has REF 0 … {}", REFERENCE_TONES - 1));
    }
    let flow = {
        let mut g = patchbay_data();
        let r = &mut g.reference_tones[n];
        // The same setting again (a page sends what it has when it connects): nothing starts again. (User, 2026-12-09:
        // "no tap for a few seconds": four REFs that each started the tone and the monitor again held the page's
        // connections for approx. 5 s.)
        if r.active == active && listen.is_none_or(|l| l == r.listen) && spec.as_ref().is_none_or(|s| *s == r.specification) {
            return Ok(());
        }
        r.active = active;
        if let Some(l) = listen { r.listen = l; }
        if let Some(s) = spec { r.specification = s; }
        r.active.then(|| r.specification.to_json())
    };
    let _ = guard(|| services::mxl().set_reference_tone(n, flow.clone()));
    let _ = guard(|| services::mxl().start_generator("tone"));
    restart_monitor();
    Ok(())
}

/// Starts the monitor stream again: the sum of each REF that is on and listened to (none: no stream).
///
/// Why: a change of a REF changes what the monitor plays.
fn restart_monitor() {
    let specs: Vec<ToneSpec> = {
        let mut g = patchbay_data();
        if let Some(pid) = g.tone_process_id.take() {
            term_kill(pid);
        }
        g.reference_tones.iter().filter(|r| r.active && r.listen).map(|r| r.specification.clone()).collect()
    };
    if !specs.is_empty() {
        wbs_common::spawn_named("patch-tone", move || tone_stream_worker(specs));
    }
}

/// Gives `chunk` s16le stereo frames of a ToneSpec. `phase` is (left phase, right phase, sample count).
///
/// Why: the monitor stream plays these frames. The function is separate so that a test can check it.
pub fn tone_spec_chunk(spec: &ToneSpec, phase: &mut (f64, f64, u64), chunk: usize) -> Vec<u8> {
    let two_pi = 2.0 * std::f64::consts::PI;
    let amp = if spec.level_db <= -90.0 { 0.0 } else { 10f64.powf(spec.level_db / 20.0) };
    let (sl, sr) = (two_pi * spec.freq / 48000.0, two_pi * spec.freq_r.unwrap_or(spec.freq) / 48000.0);
    let mut raw = Vec::with_capacity(chunk * 4);
    for _ in 0..chunk {
        let mut l = if spec.freq > 0.0 { amp * phase.0.sin() } else { 0.0 };
        let mut r = if spec.freq > 0.0 { amp * phase.1.sin() } else { 0.0 };
        if spec.pps > 0.0 {
            // The pulse: a PPS_HZ square wave. Its phase also counts from the second.
            let sq = if (phase.2 as f64 * PPS_HZ / 48000.0).fract() < 0.5 { amp } else { -amp };
            (l, r) = (sq, if spec.beep_left { r } else { sq });
        }
        if (spec.beep_hz > 0.0 || spec.pps > 0.0) && gated_off(spec, phase.2) {
            l = 0.0;
            if !spec.beep_left {
                r = 0.0;
            }
        }
        phase.2 += 1;
        match spec.channel.as_str() {
            "left" => r = 0.0,
            "right" => l = 0.0,
            "invert" => r = -r,
            _ => {}
        }
        raw.extend_from_slice(&((l * 32767.0) as i16).to_le_bytes());
        raw.extend_from_slice(&((r * 32767.0) as i16).to_le_bytes());
        phase.0 = (phase.0 + sl) % two_pi;
        phase.1 = (phase.1 + sr) % two_pi;
    }
    raw
}

/// Stops the monitor stream: no REF is listened to. Each REF's own flow keeps playing as set.
///
/// Why: the toggle, Reset All, the teardown and the watchdog stop the sound into the TAP's input.
pub fn stop_test_tone() {
    let mut g = patchbay_data();
    for r in g.reference_tones.iter_mut() {
        r.listen = false;
    }
    if let Some(pid) = g.tone_process_id.take() {
        term_kill(pid);
    }
}

/// Gives `chunk` s16le stereo frames of a -18 dBFS sine (the chunk of Python _tone_stream_worker).
///
/// Why: a test checks the samples against the Python.
pub fn tone_chunk(phase: &mut f64, step: f64, chunk: usize) -> Vec<u8> {
    let amp = 32767.0 * 0.12589; // The -18 dBFS reference level.
    let mut raw = Vec::with_capacity(chunk * 4);
    for _ in 0..chunk {
        let v = (amp * phase.sin()) as i16;
        raw.extend_from_slice(&v.to_le_bytes());
        raw.extend_from_slice(&v.to_le_bytes());
        *phase = (*phase + step) % (2.0 * std::f64::consts::PI);
    }
    raw
}

/// Plays the monitor stream: the sum of `specs` into a pacat, until a new stream replaces it.
///
/// Why: the user hears the REFs that are listened to. The beeps and pulses lock again to the UTC second when they
/// drift more than 2 ms.
fn tone_stream_worker(specs: Vec<ToneSpec>) {
    let freq = specs.iter().map(|s| s.freq.to_string()).collect::<Vec<_>>().join(" + ");
    if dry_run() {
        println!("[DRY RUN] pacat --playback --device=wbs_input_bus (Ward-Beck Test Tone {freq} Hz)");
        return;
    }
    let (mut child, _link) = match spawn_pacat(48000, "Ward-Beck Test Tone") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[Ward-Beck Tone] Error: {e}");
            return;
        }
    };
    let pid = child.id();
    patchbay_data().tone_process_id = Some(pid);
    let mut ps = vec![(0.0f64, 0.0f64, 0u64); specs.len()];
    let mut stdin = child.stdin.take();
    loop {
        let active = patchbay_data().tone_process_id == Some(pid);
        if !active || !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        // The sum of each REF listened to. Each REF has its own phase. The beeps and pulses are on the UTC second; they
        // lock again after 2 ms of drift.
        let mut sum = vec![0i32; 512];
        for (spec, p) in specs.iter().zip(ps.iter_mut()) {
            if spec.beep_hz > 0.0 || spec.pps > 0.0 {
                let (want, have) = (ntp_sample() as i64, (p.2 % 48000) as i64);
                let drift = (want - have).rem_euclid(48000);
                if drift.min(48000 - drift) > 96 {
                    p.2 = want as u64;
                }
            }
            let c = tone_spec_chunk(spec, p, 256);
            for (i, v) in sum.iter_mut().enumerate() {
                *v += i16::from_le_bytes([c[2 * i], c[2 * i + 1]]) as i32;
            }
        }
        let raw: Vec<u8> = sum.iter().flat_map(|v| (*v).clamp(-32768, 32767).to_le_bytes()[..2].to_vec()).collect();
        match stdin.as_mut() {
            Some(s) => {
                if s.write_all(&raw).and_then(|_| s.flush()).is_err() {
                    break;
                }
            }
            None => break,
        }
    }
    {
        let mut g = patchbay_data();
        if g.tone_process_id == Some(pid) {
            kill_process(pid, wbs_sys::SIGTERM);
            g.tone_process_id = None;
        }
    }
    drop(stdin);
    let _ = child.wait();
}
