// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Bit Spitter's arpeggio output: an 8-channel song (Generators crate, `arpeggio`),
//! one track per channel, each a 4-bar × 4-octave note roll, written into its own MXL
//! flow `wbs-flow-bit-spitter-arp` (48 kHz, 8 ch) and sent by its own AES67 transmitter
//! (aes67, .22; its ipMXL-67-30-gst twin .122).
//!
//! GET  /api/arpeggio   {active, running, flow_id, step, bpm, base_midi, seed, bars, steps,
//!                       octaves, waves, drums, tracks: [{name, wave, level_db, notes: [[step, len, pitch, vel]],
//!                       drum tracks also: tune_hz, decay_ms}]}
//! POST /api/arpeggio   any of: {"active": bool, "bpm": n, "base_midi": n, "generate": seed,
//!                       "clear": true, "toggle": {"track", "step", "pitch" (not for a drum), "len"?},
//!                       "tracks": [null | {"name"?, "wave"?, "level_db"?, "tune_hz"?, "decay_ms"?, "notes"?}]}
//! A track is a tone (wave sine | triangle | saw | square | pluck) or a drum (wave kick | snare |
//! hat_closed | hat_open): a drum's notes are hits, and it has a tune and a decay beside its level.
//! A new song is four tones (bass, arp, pad, melody) and a kit (kick, snare, closed and open hat).
//! The song is kept in arpeggio.json beside the log, so a song written survives a restart.

use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use wbs_common as util;
use wbs_generators::arpeggio::{ArpSynth, Note, Song, Wave, BARS, OCTAVES, PITCHES, STEPS, TRACKS};

use super::{sleep_until, MxlFlow};

pub const FLOW_ID: &str = "wbs-flow-bit-spitter-arp";
pub const LABEL: &str = "ABS-1 Bit Spitter Arpeggio (8 ch)";
const RATE: u32 = 48000;
const QUANTUM: usize = 256;

struct State {
    active: bool,
    song: Song,
    /// Bumped on every change: the worker picks the song up.
    rev: u64,
}

pub struct ArpOut {
    flow: Arc<MxlFlow>,
    state: Mutex<State>,
    step: AtomicUsize,
    run: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

static OUT: OnceLock<Arc<ArpOut>> = OnceLock::new();

fn out_for(base: &str, domain_id: &str) -> &'static Arc<ArpOut> {
    OUT.get_or_init(|| {
        Arc::new(ArpOut {
            flow: Arc::new(MxlFlow::new(base, domain_id, FLOW_ID, LABEL, RATE, TRACKS, RATE as usize * 10, QUANTUM, "generator")),
            state: Mutex::new(State { active: false, song: load().unwrap_or_default(), rev: 0 }),
            step: AtomicUsize::new(0),
            run: AtomicBool::new(false),
            thread: Mutex::new(None),
        })
    })
}

fn out() -> &'static Arc<ArpOut> {
    let e = super::engine();
    out_for(&e.shm_base_dir(), &e.domain_id())
}

/// Hook: the flow, once it exists.
pub fn live_flow() -> Option<Arc<MxlFlow>> {
    OUT.get().map(|o| o.flow.clone())
}

/// Hook: the engine started.
pub fn on_engine_start(base: &str, domain_id: &str) {
    let o = out_for(base, domain_id);
    o.flow.ensure_open();
    if o.state.lock().unwrap().active {
        o.clone().start_worker();
    }
}

/// The profile allows transmitters again (play the song if it was left active) or no longer (stop, `active` kept).
pub fn on_transmit(allowed: bool) {
    let Some(o) = OUT.get() else { return };
    if !allowed {
        o.stop_worker();
        o.flow.clear();
    } else if o.state.lock().unwrap().active {
        o.flow.ensure_open();
        o.clone().start_worker();
    }
}

/// Hook: the engine stopped.
pub fn on_engine_stop() {
    if let Some(o) = OUT.get() {
        o.stop_worker();
        o.flow.close();
    }
}

fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("arpeggio.json")
}

fn load() -> Option<Song> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(save_path()).ok()?).ok()?;
    let mut s = Song::empty();
    merge(&mut s, v.as_object()?).ok()?;
    Some(s)
}

fn save(s: &Song) {
    let _ = std::fs::write(save_path(), serde_json::to_string(&song_json(s)).unwrap_or_default());
}

fn song_json(s: &Song) -> Value {
    json!({
        "bpm": s.bpm,
        "base_midi": s.base_midi,
        "seed": s.seed,
        "tracks": s.tracks.iter().map(|t| {
            let mut v = json!({
                "name": t.name,
                "wave": t.wave.name(),
                "level_db": t.level_db,
                "notes": t.notes.iter().map(|n| json!([n.step, n.len, n.pitch, (n.vel * 100.0).round() / 100.0])).collect::<Vec<_>>(),
            });
            if t.wave.is_drum() {
                v["tune_hz"] = json!(t.tune_hz);
                v["decay_ms"] = json!(t.decay_ms);
            }
            v
        }).collect::<Vec<_>>(),
    })
}

/// Merges song fields (bpm, base_midi, tracks) into `s`.
fn merge(s: &mut Song, m: &Map<String, Value>) -> Result<(), String> {
    if let Some(v) = m.get("bpm") {
        s.bpm = v.as_f64().ok_or("bpm: not a number")?.clamp(20.0, 300.0);
    }
    if let Some(v) = m.get("base_midi") {
        s.base_midi = v.as_u64().ok_or("base_midi: not a number")?.clamp(12, 127 - PITCHES as u64) as u8;
    }
    if let Some(v) = m.get("seed").and_then(|v| v.as_u64()) {
        s.seed = v;
    }
    match m.get("tracks") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            if a.len() > TRACKS {
                return Err(format!("tracks: at most {TRACKS}"));
            }
            for (i, t) in a.iter().enumerate() {
                let Some(t) = t.as_object() else { continue };
                let tr = &mut s.tracks[i];
                if let Some(n) = t.get("name").and_then(|v| v.as_str()) {
                    tr.name = n.chars().filter(|c| !c.is_control()).take(24).collect();
                }
                if let Some(w) = t.get("wave") {
                    let names = Wave::ALL.map(|w| w.name()).join(" | ");
                    tr.set_wave(w.as_str().and_then(Wave::parse).ok_or_else(|| format!("tracks[{i}].wave: {names}"))?);
                }
                let num = |k: &str| -> Result<Option<f64>, String> {
                    match t.get(k) {
                        None | Some(Value::Null) => Ok(None),
                        Some(v) => v.as_f64().map(Some).ok_or_else(|| format!("tracks[{i}].{k}: a number")),
                    }
                };
                let (tune, decay) = (num("tune_hz")?, num("decay_ms")?);
                tr.set_drum(tune, decay);
                match t.get("level_db") {
                    None => {}
                    Some(Value::Null) => tr.level_db = None,
                    Some(v) => tr.level_db = Some(v.as_f64().ok_or_else(|| format!("tracks[{i}].level_db: number or null"))?.clamp(-60.0, 0.0)),
                }
                if let Some(ns) = t.get("notes") {
                    let ns = ns.as_array().ok_or_else(|| format!("tracks[{i}].notes: a list"))?;
                    tr.notes = ns
                        .iter()
                        .filter_map(|n| {
                            let a = n.as_array()?;
                            let g = |k: usize| a.get(k).and_then(|v| v.as_f64());
                            Some(Note::new(g(0)? as usize, g(1)? as usize, g(2)? as usize, g(3).unwrap_or(0.8)))
                        })
                        .collect();
                }
            }
        }
        Some(_) => return Err("tracks: a list".into()),
    }
    Ok(())
}

/// The arpeggio as a device (GET /api/plugins); idle before its flow is made.
pub fn device() -> wbs_plugin::Device {
    let o = OUT.get();
    wbs_plugin::Device {
        id: FLOW_ID.trim_start_matches("wbs-flow-").to_string(),
        label: LABEL.into(),
        kind: "generator".into(),
        on: o.is_some_and(|o| o.running()),
        writes: vec![FLOW_ID.into()],
        endpoints: vec!["/api/arpeggio".into()],
        extra: json!({"channels": TRACKS, "rate": RATE, "active": o.is_some_and(|o| o.state.lock().unwrap().active)}),
        ..Default::default()
    }
}

/// GET /api/arpeggio
pub fn status() -> Value {
    let o = out();
    let st = o.state.lock().unwrap();
    let mut v = song_json(&st.song);
    let m = v.as_object_mut().unwrap();
    m.insert("active".into(), json!(st.active));
    m.insert("refused".into(), json!(wbs_common::profile::refuse_transmit()));
    m.insert("running".into(), json!(o.running()));
    m.insert("flow_id".into(), json!(FLOW_ID));
    m.insert("label".into(), json!(LABEL));
    m.insert("channel_count".into(), json!(TRACKS));
    m.insert("sample_rate".into(), json!(RATE));
    m.insert("step".into(), json!(o.step.load(Ordering::Relaxed)));
    m.insert("bars".into(), json!(BARS));
    m.insert("steps".into(), json!(STEPS));
    m.insert("octaves".into(), json!(OCTAVES));
    m.insert("waves".into(), json!(Wave::TONES.map(|w| w.name())));
    m.insert(
        "drums".into(),
        json!(Wave::DRUMS.map(|w| {
            let (tune_hz, decay_ms) = w.drum_defaults();
            let (lo, hi) = w.tune_range();
            json!({"wave": w.name(), "label": w.label(), "tune_hz": tune_hz, "decay_ms": decay_ms, "tune_range": [lo, hi], "decay_range": [10, 2000]})
        })),
    );
    v
}

/// POST /api/arpeggio
pub fn post(body: &Map<String, Value>) -> Result<Value, String> {
    let o = out();
    let active = {
        let mut st = o.state.lock().unwrap();
        let mut song = st.song.clone();
        if let Some(seed) = body.get("generate") {
            let seed = seed.as_u64().unwrap_or_else(|| (util::now_f64() * 1000.0) as u64 % 1_000_000 + 1);
            song = Song::generate(seed);
        }
        if body.get("clear").and_then(|v| v.as_bool()) == Some(true) {
            for t in song.tracks.iter_mut() {
                t.notes.clear();
            }
            song.seed = 0;
        }
        merge(&mut song, body)?;
        if let Some(t) = body.get("toggle").and_then(|v| v.as_object()) {
            let g = |k: &str| t.get(k).and_then(|v| v.as_u64()).map(|v| v as usize);
            let tr = g("track").ok_or("toggle.track")?;
            // A drum's hits have no pitch
            let drum = song.tracks.get(tr).map(|t| t.wave.is_drum()).unwrap_or(false);
            let (step, pitch) = (g("step").ok_or("toggle.step")?, if drum { 0 } else { g("pitch").ok_or("toggle.pitch")? });
            if tr >= TRACKS || step >= STEPS || pitch >= PITCHES {
                return Err(format!("toggle: track < {TRACKS}, step < {STEPS}, pitch < {PITCHES}"));
            }
            song.tracks[tr].toggle(step, pitch, g("len").unwrap_or(1));
        }
        match body.get("active") {
            None | Some(Value::Null) => {}
            Some(Value::Bool(b)) => st.active = *b,
            Some(_) => return Err("active: true / false".into()),
        }
        if song != st.song {
            st.song = song;
            st.rev += 1;
            save(&st.song);
        }
        st.active
    };
    if active {
        o.flow.ensure_open();
        o.clone().start_worker();
    } else if o.running() {
        o.stop_worker();
        o.flow.clear();
    }
    Ok(status())
}

impl ArpOut {
    fn running(&self) -> bool {
        self.thread.lock().unwrap().as_ref().map(|h| !h.is_finished()).unwrap_or(false)
    }

    fn start_worker(self: Arc<Self>) {
        // the install profile's backstop (the restore at start included): `active` is kept, played when allowed
        if wbs_common::profile::refuse_transmit().is_some() {
            return;
        }
        let mut slot = self.thread.lock().unwrap();
        if slot.as_ref().map(|h| !h.is_finished()).unwrap_or(false) {
            return;
        }
        self.run.store(true, Ordering::Release);
        let me = self.clone();
        *slot = Some(std::thread::spawn(move || me.worker()));
    }

    fn stop_worker(&self) {
        self.run.store(false, Ordering::Release);
        let h = self.thread.lock().unwrap().take();
        if let Some(h) = h {
            let _ = h.join();
        }
    }

    fn worker(&self) {
        let (song, mut rev) = {
            let st = self.state.lock().unwrap();
            (st.song.clone(), st.rev)
        };
        let mut synth = ArpSynth::new(song, RATE as f64);
        let mut buf: Vec<Vec<f64>> = Vec::new();
        let interval = QUANTUM as f64 / RATE as f64;
        let mut start = Instant::now();
        let mut k = 0u64;
        while self.run.load(Ordering::Acquire) && !util::is_shutting_down() {
            {
                let st = self.state.lock().unwrap();
                if st.rev != rev {
                    rev = st.rev;
                    synth.set_song(st.song.clone());
                }
            }
            synth.fill(&mut buf, QUANTUM);
            super::spitters::write_planar(&self.flow, &buf);
            self.flow.meter_read(4800);
            self.step.store(synth.step(), Ordering::Relaxed);
            k += 1;
            sleep_until(&mut start, &mut k, interval);
        }
    }
}

/// The arpeggio's flow described track by track (the SDP's a=label / a=track-name / a=i /
/// a=synth-info): wave, level, how many notes and their range.
pub fn describe(flow_id: &str) -> Option<wbs_plugin::services::FlowDesc> {
    use wbs_plugin::services::{ChannelDesc, FlowDesc};
    if flow_id != FLOW_ID {
        return None;
    }
    let st = OUT.get()?.state.lock().ok()?;
    let s = &st.song;
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let note = |p: usize| {
        let m = s.base_midi as usize + p;
        format!("{}{}", NAMES[m % 12], m as i64 / 12 - 1)
    };
    let slug = |t: &str| t.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect::<String>();
    let channels = s
        .tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let level = t.level_db.map(|l| format!("{l} dBFS")).unwrap_or_else(|| "muted".into());
            if t.wave.is_drum() {
                let voice = t.wave.label();
                let tune = if t.tune_hz >= 1000.0 { format!("{} kHz", (t.tune_hz / 100.0).round() / 10.0) } else { format!("{} Hz", t.tune_hz.round()) };
                let decay = format!("{} ms", t.decay_ms.round());
                let who = if t.name.eq_ignore_ascii_case(voice) { voice.to_string() } else { format!("{} ({voice})", t.name) };
                return ChannelDesc {
                    label: t.name.clone(),
                    track: format!("ARP{:02}_{}", i + 1, slug(&t.name)),
                    info: format!("{who} at {level}, tune {tune}, decay {decay}, {} hits", t.notes.len()),
                    params: format!("Voice={voice}; Level={level}; Tune={tune}; Decay={decay}; Hits={}", t.notes.len()),
                };
            }
            let range = match (t.notes.iter().map(|n| n.pitch).min(), t.notes.iter().map(|n| n.pitch).max()) {
                (Some(lo), Some(hi)) if lo != hi => format!(", {}-{}", note(lo), note(hi)),
                (Some(lo), _) => format!(", {}", note(lo)),
                _ => String::new(),
            };
            ChannelDesc {
                label: t.name.clone(),
                track: format!("ARP{:02}_{}", i + 1, slug(&t.name)),
                info: format!("{} {} at {level}, {} notes{range}", t.name, t.wave.name(), t.notes.len()),
                params: format!("Wave={}; Level={level}; Notes={}; BPM={}", t.wave.name(), t.notes.len(), s.bpm),
            }
        })
        .collect();
    Some(FlowDesc { source: format!("ABS-1 Bit Spitter Arpeggio, {} BPM{}", s.bpm, if s.seed != 0 { format!(", song {}", s.seed) } else { String::new() }), fault: String::new(), channels })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_reads_what_status_writes() {
        let s = Song::generate(5);
        let v = song_json(&s);
        let mut back = Song::empty();
        merge(&mut back, v.as_object().unwrap()).unwrap();
        assert_eq!(back.tracks.iter().map(|t| t.notes.len()).collect::<Vec<_>>(), s.tracks.iter().map(|t| t.notes.len()).collect::<Vec<_>>());
        assert_eq!((back.bpm, back.base_midi, back.seed), (s.bpm, s.base_midi, s.seed));
        assert!(merge(&mut back, json!({"tracks": [{"wave": "kazoo"}]}).as_object().unwrap()).is_err());
        merge(&mut back, json!({"tracks": [null, {"level_db": null}]}).as_object().unwrap()).unwrap();
        assert_eq!(back.tracks[1].level_db, None);
    }

    #[test]
    fn drums_read_back_and_old_songs_load() {
        let mut s = Song::generate(9);
        merge(&mut s, json!({"tracks": [null, null, null, null, {"tune_hz": 64, "decay_ms": 420}, {"wave": "hat_open"}]}).as_object().unwrap()).unwrap();
        assert_eq!((s.tracks[4].tune_hz, s.tracks[4].decay_ms), (64.0, 420.0));
        assert_eq!((s.tracks[5].wave, s.tracks[5].tune_hz), (Wave::HatOpen, 8000.0), "a new drum takes its defaults");
        let v = song_json(&s);
        assert_eq!(v["tracks"][4]["tune_hz"], json!(64.0));
        assert!(v["tracks"][0].get("tune_hz").is_none(), "a tone has no tune");
        let mut back = Song::empty();
        merge(&mut back, v.as_object().unwrap()).unwrap();
        assert_eq!(back, Song { seed: s.seed, ..s.clone() });
        // A song saved before the drums: eight tones, no tune or decay anywhere
        let old = json!({"bpm": 108.0, "base_midi": 36, "seed": 4, "tracks": [
            {"name": "Bass", "wave": "saw", "level_db": -6.0, "notes": [[0, 3, 5, 1.0]]},
            {"name": "Arp up", "wave": "square", "level_db": -12.0, "notes": []},
            {"name": "Arp down", "wave": "triangle", "level_db": -8.0, "notes": []},
            {"name": "Pad 3rd", "wave": "sine", "level_db": -10.0, "notes": []},
            {"name": "Pad 5th", "wave": "sine", "level_db": -10.0, "notes": [[0, 16, 19, 0.6]]},
            {"name": "Melody", "wave": "pluck", "level_db": -4.0, "notes": []},
            {"name": "Sparkle", "wave": "sine", "level_db": -12.0, "notes": []},
            {"name": "Stabs", "wave": "saw", "level_db": -14.0, "notes": [[2, 1, 24, 0.6]]}]});
        let mut o = Song::empty();
        merge(&mut o, old.as_object().unwrap()).unwrap();
        assert!(o.tracks.iter().all(|t| !t.wave.is_drum() && t.tune_hz == 0.0));
        assert_eq!((o.tracks[4].name.as_str(), o.tracks[4].notes.len(), o.tracks[7].wave), ("Pad 5th", 1, Wave::Saw));
        assert!(merge(&mut o, json!({"tracks": [{"tune_hz": "high"}]}).as_object().unwrap()).is_err());
    }
}
