// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The POD-33 test tone: the tone setting (ToneSpecification), the four references, and the monitor stream that plays the references
//! that are listened to into wbs_input_bus.
//!
//! Why a separate file: the test tone is one job, apart from the Bit Buddy (bitbuddy.rs). lib.rs re-exports the pub
//! items; plugin.rs calls them for /api/test_tone; bitbuddy.rs uses `spawn_pacat` and `terminate_then_kill`.

use crate::{patchbay_data, kill_process, REFERENCE_TONES};
use serde_json::{json, Map, Value};
use std::io::Write;
use std::process::{Command, Stdio};
use wbs_common::{dry_run, guard};
use wbs_generators::identity::StereoIdentity;
use wbs_plugin::services;

/// Starts a pacat that plays s16le stereo at `rate` into wbs_input_bus, in its own session, with its path link
/// (stream -> wbs_input_bus). Keep the link while the pacat plays. Err: the link was refused (a loop) or the spawn
/// failed; nothing plays.
///
/// Why: the monitor stream and the Bit Buddy play into the TAP's input this way; each PipeWire connection is a link
/// of the paths (wbs_plugin::path::link, the SDP (Session Description Protocol) contract).
pub(crate) fn spawn_pacat(rate: i64, stream_name: &str) -> Result<(std::process::Child, wbs_plugin::path::Link), String> {
    let link = wbs_plugin::path::link(stream_name, "wbs_input_bus", format!("patchbay {stream_name}: pacat"))?;
    let mut command = Command::new("pacat");
    command.args([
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
    wbs_sys::new_session(&mut command);
    command.spawn().map(|child| (child, link)).map_err(|error| error.to_string())
}

/// Sends SIGTERM and then SIGKILL to a process (Python Popen.terminate(); Popen.kill()).
///
/// Why: a generator's pacat must stop at once.
pub(crate) fn terminate_then_kill(process_id: u32) {
    kill_process(process_id, wbs_sys::SIGTERM);
    kill_process(process_id, wbs_sys::SIGKILL);
}

/// The setting of one POD-33 output: the left frequency, an optional different right frequency (split tones such as
/// 1 kHz / 4 kHz), the level, the channel / phase, the beeps and the pulses.
///
/// Why: each reference has its own setting. POST /api/test_tone sends it (Python `start_test_tone(freq)`: `int(freq)`).
#[derive(Clone, Debug, PartialEq)]
pub struct ToneSpecification {
    pub frequency: f64,
    pub frequency_right: Option<f64>,
    pub level_decibels: f64,
    /// stereo | left | right | invert.
    pub channel: String,
    /// The beeps each second (a beep each 1/n s, the tone on for half of it). 0: steady.
    pub beep_hertz: f64,
    /// Beep the left channel only (stereo ident).
    pub beep_left: bool,
    /// The pulses each second (1, 2, 10): a PPS_MS burst of a PPS_HZ square wave at the start of each 1/n s (in place
    /// of the tone). 0: none. It has priority over beep_hz.
    pub pulses_per_second: f64,
    /// The stereo identity pattern: none | ebu_stereo | glits (XTM (Ward-Beck XTM console) issue 434). With a pattern,
    /// `beep_hz`, `beep_left` and `pps` do nothing.
    pub identity: StereoIdentity,
}

/// The length of a PPS (Pulse Per Second) pulse, in milliseconds. Why: a pulse is a low square wave (PULSE_HERTZ) for PULSE_MILLISECONDS at each tick.
pub const PULSE_MILLISECONDS: f64 = 10.0;
/// The frequency of a PPS pulse's square wave, in hertz. Why: a low pulse is easy to see and to hear.
pub const PULSE_HERTZ: f64 = 400.0;

/// Gives where this machine's clock (NTP (Network Time Protocol) disciplined) is in the current second, in 48 kHz samples.
///
/// Why: the beeps and the pulses count from it, so each tick falls on the UTC (Coordinated Universal Time) second (and its 1/n s).
pub fn ntp_sample() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    u64::from(now.subsec_nanos()) * 48 / 1_000_000
}

/// Tells if the tone is gated off at `sample` (48 kHz, counted from a UTC second).
///
/// Why: the beeps and the pulses switch the tone on and off by this rule.
pub fn gated_off(specification: &ToneSpecification, sample: u64) -> bool {
    let seconds = sample as f64 / 48000.0;
    if specification.pulses_per_second > 0.0 {
        (seconds * specification.pulses_per_second).fract() >= PULSE_MILLISECONDS / 1000.0 * specification.pulses_per_second
    } else if specification.beep_hertz > 0.0 {
        (seconds * specification.beep_hertz).fract() >= 0.5
    } else {
        false
    }
}

impl Default for ToneSpecification {
    /// Gives 1 kHz at -18 dBFS, stereo, steady. Why: this is the standard line-up tone.
    fn default() -> Self {
        ToneSpecification { frequency: 1000.0, frequency_right: None, level_decibels: -18.0, channel: "stereo".into(), beep_hertz: 0.0, beep_left: false, pulses_per_second: 0.0, identity: StereoIdentity::None }
    }
}

impl ToneSpecification {
    /// Reads a /api/test_tone body: `freq`, `freq_r`, `level_db`, `channel`, `beep_hz`, `beep_left`, `pps` (a missing field: the
    /// default).
    ///
    /// Why: the face sends the setting in this form. A `freq` (frequency) that is not an integer gives an error.
    pub fn from_body(data: &Map<String, Value>) -> Result<Self, String> {
        let defaults = ToneSpecification::default();
        let identity = match data.get("identity").filter(|value| !value.is_null()) {
            None => StereoIdentity::None,
            Some(value) => value.as_str().and_then(StereoIdentity::from_word).ok_or(format!("identity {value}: use none, ebu_stereo or glits"))?,
        };
        Ok(ToneSpecification {
            frequency: wbs_values::whole_number_of(data.get("freq").unwrap_or(&json!(1000)))? as f64,
            frequency_right: data.get("freq_r").and_then(|value| value.as_f64()).filter(|frequency_value| *frequency_value > 0.0),
            level_decibels: data.get("level_db").and_then(|value| value.as_f64()).unwrap_or(defaults.level_decibels),
            channel: data.get("channel").and_then(|value| value.as_str()).unwrap_or("stereo").to_string(),
            beep_hertz: data.get("beep_hz").and_then(|value| value.as_f64()).unwrap_or(0.0).clamp(0.0, 20.0),
            beep_left: data.get("beep_left").map(wbs_values::is_switched_on).unwrap_or(false),
            pulses_per_second: data.get("pps").and_then(|value| value.as_f64()).unwrap_or(0.0).clamp(0.0, 100.0),
            identity,
        })
    }
}

impl ToneSpecification {
    /// Gives the setting as JSON (JavaScript Object Notation). Why: the MXL (Media eXchange Layer) generator takes each reference's setting in this form.
    pub fn to_json(&self) -> Value {
        json!({"freq": self.frequency, "freq_r": self.frequency_right, "level_db": self.level_decibels, "channel": self.channel, "beep_hz": self.beep_hertz, "beep_left": self.beep_left, "pps": self.pulses_per_second, "identity": self.identity.word()})
    }
}

/// Starts the old single tone (a body with no `ref`): reference 1 on with `specification`, in the monitor stream.
///
/// Why: older pages and the old toggle use one tone.
pub fn start_test_tone(specification: ToneSpecification) -> Result<(), String> {
    set_reference_tone(0, true, Some(true), Some(specification))
}

/// Sets reference `number`: on or off, in the monitor stream or not, and its setting (None: no change). Its flow changes at once.
/// The other references do not change.
///
/// Why: each reference works alone (user, 2026-12-09: "none of these should work in partnership with one another").
pub fn set_reference_tone(number: usize, active: bool, listen: Option<bool>, specification: Option<ToneSpecification>) -> Result<(), String> {
    if number >= REFERENCE_TONES {
        return Err(format!("ref {number}: the POD-33 has REF 0 … {}", REFERENCE_TONES - 1));
    }
    let flow = {
        let mut data = patchbay_data();
        let tone = &mut data.reference_tones[number];
        // The same setting again (a page sends what it has when it connects): nothing starts again. (User, 2026-12-09:
        // "no tap for a few seconds": four references that each started the tone and the monitor again held the page's
        // connections for approximately 5 s.)
        if tone.active == active && listen.is_none_or(|value| value == tone.listen) && specification.as_ref().is_none_or(|value| *value == tone.specification) {
            return Ok(());
        }
        tone.active = active;
        if let Some(value) = listen { tone.listen = value; }
        if let Some(value) = specification { tone.specification = value; }
        tone.active.then(|| tone.specification.to_json())
    };
    let _ = guard(|| services::mxl().set_reference_tone(number, flow.clone()));
    let _ = guard(|| services::mxl().start_generator("tone"));
    restart_monitor();
    Ok(())
}

/// Starts the monitor stream again: the sum of each reference that is on and listened to (none: no stream).
///
/// Why: a change of a reference changes what the monitor plays.
fn restart_monitor() {
    let specifications: Vec<ToneSpecification> = {
        let mut data = patchbay_data();
        if let Some(process_id) = data.tone_process_id.take() {
            terminate_then_kill(process_id);
        }
        data.reference_tones.iter().filter(|tone| tone.active && tone.listen).map(|tone| tone.specification.clone()).collect()
    };
    if !specifications.is_empty() {
        wbs_common::spawn_named("patch-tone", move || tone_stream_worker(specifications));
    }
}

/// Gives `chunk` s16le stereo frames of a tone under its identity pattern. `count` is the sample count since 1970.
///
/// Why: the listening stream must have the same gaps as the flow (wbs_generators::identity::stereo_pair makes both).
fn identity_chunk(specification: &ToneSpecification, amplitude: f64, count: &mut u64, chunk: usize) -> Vec<u8> {
    let pitches = (specification.frequency, specification.frequency_right.unwrap_or(specification.frequency));
    let mut raw = Vec::with_capacity(chunk * 4);
    for _ in 0..chunk {
        let (left, right) = wbs_generators::identity::stereo_pair(specification.identity, *count, 48000, pitches, amplitude);
        let (left, right) = match specification.channel.as_str() {
            "left" => (left, 0.0),
            "right" => (0.0, right),
            "invert" => (left, -right),
            _ => (left, right),
        };
        *count += 1;
        raw.extend_from_slice(&((left * 32767.0) as i16).to_le_bytes());
        raw.extend_from_slice(&((right * 32767.0) as i16).to_le_bytes());
    }
    raw
}

/// The sample count that a reference of the listening stream goes on from: on the clock again after 2 milliseconds of
/// drift, in the pattern (the count since 1970) or in the second (beeps and pulses).
fn count_on_the_clock(specification: &ToneSpecification, count: u64) -> u64 {
    use wbs_generators::identity::{clock_sample, locked_count};
    if specification.identity != StereoIdentity::None {
        locked_count(count, clock_sample(48000), specification.identity.cycle_milliseconds() * 48, 96)
    } else if specification.beep_hertz > 0.0 || specification.pulses_per_second > 0.0 {
        locked_count(count, ntp_sample(), 48000, 96)
    } else {
        count
    }
}

/// Gives `chunk` s16le stereo frames of a ToneSpec. `phase` is (left phase, right phase, sample count).
///
/// Why: the monitor stream plays these frames. The function is separate so that a test can check it.
pub fn tone_specification_chunk(specification: &ToneSpecification, phase: &mut (f64, f64, u64), chunk: usize) -> Vec<u8> {
    let two_pi = 2.0 * std::f64::consts::PI;
    let amplitude = if specification.level_decibels <= -90.0 { 0.0 } else { 10f64.powf(specification.level_decibels / 20.0) };
    if specification.identity != StereoIdentity::None { return identity_chunk(specification, amplitude, &mut phase.2, chunk); }
    let (step_left, step_right) = (two_pi * specification.frequency / 48000.0, two_pi * specification.frequency_right.unwrap_or(specification.frequency) / 48000.0);
    let mut raw = Vec::with_capacity(chunk * 4);
    for _ in 0..chunk {
        let mut left = if specification.frequency > 0.0 { amplitude * phase.0.sin() } else { 0.0 };
        let mut right = if specification.frequency > 0.0 { amplitude * phase.1.sin() } else { 0.0 };
        if specification.pulses_per_second > 0.0 {
            // The pulse: a PPS_HZ square wave. Its phase also counts from the second.
            let square = if (phase.2 as f64 * PULSE_HERTZ / 48000.0).fract() < 0.5 { amplitude } else { -amplitude };
            (left, right) = (square, if specification.beep_left { right } else { square });
        }
        if (specification.beep_hertz > 0.0 || specification.pulses_per_second > 0.0) && gated_off(specification, phase.2) {
            left = 0.0;
            if !specification.beep_left {
                right = 0.0;
            }
        }
        phase.2 += 1;
        match specification.channel.as_str() {
            "left" => right = 0.0,
            "right" => left = 0.0,
            "invert" => right = -right,
            _ => {}
        }
        raw.extend_from_slice(&((left * 32767.0) as i16).to_le_bytes());
        raw.extend_from_slice(&((right * 32767.0) as i16).to_le_bytes());
        phase.0 = (phase.0 + step_left) % two_pi;
        phase.1 = (phase.1 + step_right) % two_pi;
    }
    raw
}

/// Stops the monitor stream: no reference is listened to. Each reference's own flow keeps playing as set.
///
/// Why: the toggle, Reset All, the teardown and the watchdog stop the sound into the TAP's input.
pub fn stop_test_tone() {
    let mut data = patchbay_data();
    for tone in data.reference_tones.iter_mut() {
        tone.listen = false;
    }
    if let Some(process_id) = data.tone_process_id.take() {
        terminate_then_kill(process_id);
    }
}

/// Gives `chunk` s16le stereo frames of a -18 dBFS sine (the chunk of Python _tone_stream_worker).
///
/// Why: a test checks the samples against the Python.
pub fn tone_chunk(phase: &mut f64, step: f64, chunk: usize) -> Vec<u8> {
    let amplitude = 32767.0 * 0.12589; // The -18 dBFS reference level.
    let mut raw = Vec::with_capacity(chunk * 4);
    for _ in 0..chunk {
        let value = (amplitude * phase.sin()) as i16;
        raw.extend_from_slice(&value.to_le_bytes());
        raw.extend_from_slice(&value.to_le_bytes());
        *phase = (*phase + step) % (2.0 * std::f64::consts::PI);
    }
    raw
}

/// Plays the monitor stream: the sum of `specifications` into a pacat, until a new stream replaces it.
///
/// Why: the user hears the references that are listened to. The beeps and pulses lock again to the UTC second when they
/// drift more than 2 milliseconds.
fn tone_stream_worker(specifications: Vec<ToneSpecification>) {
    let frequencies = specifications.iter().map(|specification| specification.frequency.to_string()).collect::<Vec<_>>().join(" + ");
    if dry_run() {
        println!("[DRY RUN] pacat --playback --device=wbs_input_bus (Ward-Beck Test Tone {frequencies} Hz)");
        return;
    }
    let (mut child, _link) = match spawn_pacat(48000, "Ward-Beck Test Tone") {
        Ok(spawned) => spawned,
        Err(error) => {
            eprintln!("[Ward-Beck Tone] Error: {error}");
            return;
        }
    };
    let process_id = child.id();
    patchbay_data().tone_process_id = Some(process_id);
    let mut phases = vec![(0.0f64, 0.0f64, 0u64); specifications.len()];
    let mut stdin = child.stdin.take();
    loop {
        let active = patchbay_data().tone_process_id == Some(process_id);
        if !active || !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        // The sum of each reference listened to. Each reference has its own phase. The beeps and pulses are on the UTC second; they
        // lock again after 2 milliseconds of drift.
        let mut sum = vec![0i32; 512];
        for (specification, phase) in specifications.iter().zip(phases.iter_mut()) {
            phase.2 = count_on_the_clock(specification, phase.2);
            let chunk = tone_specification_chunk(specification, phase, 256);
            for (index, value) in sum.iter_mut().enumerate() {
                *value += i16::from_le_bytes([chunk[2 * index], chunk[2 * index + 1]]) as i32;
            }
        }
        let raw: Vec<u8> = sum.iter().flat_map(|value| (*value).clamp(-32768, 32767).to_le_bytes()[..2].to_vec()).collect();
        match stdin.as_mut() {
            Some(input) => {
                if input.write_all(&raw).and_then(|_| input.flush()).is_err() {
                    break;
                }
            }
            None => break,
        }
    }
    {
        let mut data = patchbay_data();
        if data.tone_process_id == Some(process_id) {
            kill_process(process_id, wbs_sys::SIGTERM);
            data.tone_process_id = None;
        }
    }
    drop(stdin);
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use wbs_generators::identity::stereo_gate;

    /// Checks the listening stream under a pattern: each frame is silent exactly where the gate of the flow is off.
    #[test]
    fn the_listening_stream_has_the_gaps_of_the_flow() {
        let body = json!({"freq": 1000, "level_db": -18, "identity": "ebu_stereo", "beep_hz": 2, "pps": 10});
        let specification = ToneSpecification::from_body(body.as_object().expect("an object")).expect("a known pattern");
        assert_eq!(specification.to_json()["identity"], "ebu_stereo");
        let start = 1_800_000_000u64 * 48000 + 11_000;
        let mut phase = (0.0, 0.0, start);
        let chunk = tone_specification_chunk(&specification, &mut phase, 3 * 48000);
        assert_eq!(phase.2, start + 3 * 48000);
        let mut gap = 0;
        for (index, frame) in chunk.chunks(4).enumerate() {
            let (left, right) = (i16::from_le_bytes([frame[0], frame[1]]), i16::from_le_bytes([frame[2], frame[3]]));
            let (left_on, _) = stereo_gate(StereoIdentity::EbuStereo, start + index as u64, 48000);
            if !left_on { assert_eq!(left, 0, "the left plays in its gap at frame {index}"); gap += 1; }
            // in the gap of the left the right goes on: this is how a crossed pair is seen
            if !left_on && (11_000 + index) % 48 == 12 { assert!(right > 4000, "the right is silent in the gap of the left"); }
        }
        assert_eq!(gap, 12_000, "250 milliseconds of gap in 3 seconds");
    }

    /// Checks the words of `identity`: missing or null is none, an unknown word is an error, and an old body plays as before.
    #[test]
    fn an_unknown_pattern_is_an_error() {
        let read = |body: Value| ToneSpecification::from_body(body.as_object().expect("an object"));
        assert_eq!(read(json!({"freq": 1000})).expect("an old body").identity, StereoIdentity::None);
        assert_eq!(read(json!({"freq": 1000, "identity": null})).expect("null").identity, StereoIdentity::None);
        assert_eq!(read(json!({"identity": "glits"})).expect("glits").identity, StereoIdentity::Glits);
        assert!(read(json!({"identity": "left_once"})).expect_err("an unknown word").contains("use none, ebu_stereo or glits"));
        assert!(read(json!({"identity": 2})).is_err());
        let old = read(json!({"freq": 1000, "beep_hz": 2, "beep_left": true})).expect("an old body");
        assert_eq!(old, ToneSpecification { beep_hertz: 2.0, beep_left: true, ..Default::default() });
        // the count of a reference with a pattern goes to the clock; a steady tone keeps its own
        assert_eq!(count_on_the_clock(&ToneSpecification::default(), 5), 5);
        assert!(count_on_the_clock(&read(json!({"identity": "glits"})).expect("glits"), 5) > 1_700_000_000 * 48000);
    }
}
