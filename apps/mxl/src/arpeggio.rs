// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Bit Spitter's arpeggio output: an 8-channel song (Generators crate, `arpeggio`), one track for each channel.
//! Each track is a 4-bar × 4-octave note roll. The song goes into its own MXL (Media eXchange Layer) flow
//! `wbs-flow-bit-spitter-arp` (48 kilohertz, 8 channels). Its own AES67 (Audio Engineering Society standard 67) transmitter sends it (aes67, .22; its ipMXL-67-30-gst twin .122).
//!
//! API (Application Programming Interface):
//! - GET  /api/arpeggio: {active, running, flow_id, step, bpm, base_midi, seed, bars, steps, octaves, waves, drums,
//!   tracks: [{name, wave, level_db, notes: [[step, length, pitch, velocity]], drum tracks also: tune_hz, decay_ms}]}
//! - POST /api/arpeggio, any of: {"active": true / false, "bpm": number, "base_midi": number, "generate": seed, "clear": true,
//!   "toggle": {"track", "step", "pitch" (not for a drum), "len"?},
//!   "tracks": [null | {"name"?, "wave"?, "level_db"?, "tune_hz"?, "decay_ms"?, "notes"?}]}
//!
//! The song:
//! - A track is a tone (wave sine | triangle | saw | square | pluck) or a drum (wave kick | snare | hat_closed |
//!   hat_open). A drum's notes are hits. A drum has a tune and a decay in addition to its level.
//! - A new song is four tones (bass, arp, pad, melody) and a kit (kick, snare, closed and open hat).
//! - The Tap keeps the song in arpeggio.json beside the log, so that a song stays after a restart.
//!
//! Why a separate file: the arpeggio is one generator with its own flow, store and API. Users: plugin.rs (the
//! routes), spitters.rs (the hooks), lib.rs (the device), service.rs and graph.rs (`describe`).

use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use wbs_common as util;
use wbs_generators::arpeggio::{ArpeggioSynthesizer, Note, Song, Wave, BARS, OCTAVES, PITCHES, STEPS, TRACKS};

use super::{sleep_until, MxlFlow};

/// The id of the arpeggio flow. Why: the transmitter and the router find the flow by it.
pub const FLOW_ID: &str = "wbs-flow-bit-spitter-arp";
/// The label of the arpeggio flow. Why: the router and the meters show it.
pub const LABEL: &str = "M452M Bit Spitter Arpeggio (8 ch)";
/// The sample rate of the flow, in hertz. Why: the synthesizer and the flow use the same rate.
const RATE: u32 = 48000;
/// The frames of each pass of the worker. Why: the pace of the worker is one quantum.
const QUANTUM: usize = 256;

/// The state that the API changes: on/off, the song and its revision. Why: the worker reads it at each pass.
struct State {
    active: bool,
    song: Song,
    /// One more at each change. The worker then takes the new song.
    revision: u64,
}

/// The arpeggio output: its flow, its state, the current step and its worker thread.
/// Why: one object holds the generator, so that the hooks and the API use the same output.
pub struct ArpeggioOutput {
    flow: Arc<MxlFlow>,
    state: Mutex<State>,
    step: AtomicUsize,
    run: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// The arpeggio output, made at the first use. Why: there is one arpeggio for each Tap.
static OUTPUT: OnceLock<Arc<ArpeggioOutput>> = OnceLock::new();

/// Gives the output, and makes it (with the saved song) at the first call. Why: the hooks and the API share it.
fn output_for(base: &str, domain_id: &str) -> &'static Arc<ArpeggioOutput> {
    OUTPUT.get_or_init(|| {
        Arc::new(ArpeggioOutput {
            flow: Arc::new(MxlFlow::new(base, domain_id, FLOW_ID, LABEL, RATE, TRACKS, RATE as usize * 10, QUANTUM, "generator")),
            state: Mutex::new(State { active: false, song: load().unwrap_or_default(), revision: 0 }),
            step: AtomicUsize::new(0),
            run: AtomicBool::new(false),
            thread: Mutex::new(None),
        })
    })
}

/// Gives the output in the engine's domain. Why: the API uses it.
fn output() -> &'static Arc<ArpeggioOutput> {
    let media_engine = super::engine();
    output_for(&media_engine.shared_memory_base_directory(), &media_engine.domain_id())
}

/// Gives the flow, after it is made (None before). Why: the hook of spitters.rs lists it.
pub fn live_flow() -> Option<Arc<MxlFlow>> {
    OUTPUT.get().map(|arpeggio_output| arpeggio_output.flow.clone())
}

/// The hook for the engine start: it opens the flow, and plays the song when it was on.
/// Why: spitters.rs calls it from the engine start.
pub fn on_engine_start(base: &str, domain_id: &str) {
    let arpeggio_output = output_for(base, domain_id);
    arpeggio_output.flow.ensure_open();
    if arpeggio_output.state.lock().unwrap().active {
        arpeggio_output.clone().start_worker();
    }
}

/// Follows the test signal switch (transmit of the install profile and TEST MODE). When it is allowed again, the song
/// plays if it was on. When it is not allowed, the worker stops and the ring is cleared (`active` is kept).
///
/// Why: a Tap that must not transmit, or with TEST MODE off, must not play a generator that the router can send.
pub fn on_transmit(allowed: bool) {
    let Some(arpeggio_output) = OUTPUT.get() else { return };
    if !allowed {
        arpeggio_output.stop_worker();
        arpeggio_output.flow.clear();
    } else if arpeggio_output.state.lock().unwrap().active {
        arpeggio_output.flow.ensure_open();
        arpeggio_output.clone().start_worker();
    }
}

/// The hook for the engine stop: the worker stops and the flow closes. Why: spitters.rs calls it from the engine stop.
pub fn on_engine_stop() {
    if let Some(arpeggio_output) = OUTPUT.get() {
        arpeggio_output.stop_worker();
        arpeggio_output.flow.close();
    }
}

/// Gives the path of arpeggio.json, beside the log. Why: the song stays after a restart.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("arpeggio.json")
}

/// Reads the saved song (None when there is none or it is not valid). Why: the output starts with the saved song.
fn load() -> Option<Song> {
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(save_path()).ok()?).ok()?;
    let mut song = Song::empty();
    merge(&mut song, saved.as_object()?).ok()?;
    Some(song)
}

/// Writes the song to arpeggio.json. Why: each change of the song is kept.
fn save(song: &Song) {
    let _ = std::fs::write(save_path(), serde_json::to_string(&song_json(song)).unwrap_or_default());
}

/// Gives the song as JSON (JavaScript Object Notation) (the same form that `merge` reads). Why: the status and the save use it.
pub(crate) fn song_json(song: &Song) -> Value {
    json!({
        "bpm": song.bpm,
        "base_midi": song.base_midi,
        "seed": song.seed,
        "tracks": song.tracks.iter().map(|track| {
            let mut track_json = json!({
                "name": track.name,
                "wave": track.wave.name(),
                "level_db": track.level_decibels,
                "notes": track.notes.iter().map(|note| json!([note.step, note.length, note.pitch, (note.velocity * 100.0).round() / 100.0])).collect::<Vec<_>>(),
            });
            if track.wave.is_drum() {
                track_json["tune_hz"] = json!(track.tune_hertz);
                track_json["decay_ms"] = json!(track.decay_milliseconds);
            }
            track_json
        }).collect::<Vec<_>>(),
    })
}

/// Merges song fields (bpm, base_midi, tracks) into `song`. Gives an error for a field that is not valid.
/// Why: the POST and the load read songs with it.
pub(crate) fn merge(song: &mut Song, fields: &Map<String, Value>) -> Result<(), String> {
    if let Some(value) = fields.get("bpm") {
        song.bpm = value.as_f64().ok_or("bpm: not a number")?.clamp(20.0, 300.0);
    }
    if let Some(value) = fields.get("base_midi") {
        song.base_midi = value.as_u64().ok_or("base_midi: not a number")?.clamp(12, 127 - PITCHES as u64) as u8;
    }
    if let Some(value) = fields.get("seed").and_then(|value| value.as_u64()) {
        song.seed = value;
    }
    match fields.get("tracks") {
        None | Some(Value::Null) => {}
        Some(Value::Array(tracks_given)) => {
            if tracks_given.len() > TRACKS {
                return Err(format!("tracks: at most {TRACKS}"));
            }
            for (track_index, track_fields) in tracks_given.iter().enumerate() {
                let Some(track_fields) = track_fields.as_object() else { continue };
                let track = &mut song.tracks[track_index];
                if let Some(name) = track_fields.get("name").and_then(|value| value.as_str()) {
                    track.name = name.chars().filter(|character| !character.is_control()).take(24).collect();
                }
                if let Some(wave) = track_fields.get("wave") {
                    let names = Wave::ALL.map(|wave| wave.name()).join(" | ");
                    track.set_wave(wave.as_str().and_then(Wave::parse).ok_or_else(|| format!("tracks[{track_index}].wave: {names}"))?);
                }
                let number_of = |key: &str| -> Result<Option<f64>, String> {
                    match track_fields.get(key) {
                        None | Some(Value::Null) => Ok(None),
                        Some(value) => value.as_f64().map(Some).ok_or_else(|| format!("tracks[{track_index}].{key}: a number")),
                    }
                };
                let (tune, decay) = (number_of("tune_hz")?, number_of("decay_ms")?);
                track.set_drum(tune, decay);
                match track_fields.get("level_db") {
                    None => {}
                    Some(Value::Null) => track.level_decibels = None,
                    Some(value) => track.level_decibels = Some(value.as_f64().ok_or_else(|| format!("tracks[{track_index}].level_db: number or null"))?.clamp(-60.0, 0.0)),
                }
                if let Some(notes_given) = track_fields.get("notes") {
                    let notes_given = notes_given.as_array().ok_or_else(|| format!("tracks[{track_index}].notes: a list"))?;
                    track.notes = notes_given
                        .iter()
                        .filter_map(|name| {
                            let tracks_given = name.as_array()?;
                            let number_at = |key: usize| tracks_given.get(key).and_then(|value| value.as_f64());
                            Some(Note::new(number_at(0)? as usize, number_at(1)? as usize, number_at(2)? as usize, number_at(3).unwrap_or(0.8)))
                        })
                        .collect();
                }
            }
        }
        Some(_) => return Err("tracks: a list".into()),
    }
    Ok(())
}

/// Gives the arpeggio as a device (GET /api/plugins). It is idle before its flow is made.
/// Why: each plugin lists its instances.
pub fn device() -> wbs_plugin::Device {
    let arpeggio_output = OUTPUT.get();
    wbs_plugin::Device {
        id: FLOW_ID.trim_start_matches("wbs-flow-").to_string(),
        label: LABEL.into(),
        kind: "generator".into(),
        on: arpeggio_output.is_some_and(|arpeggio_output| arpeggio_output.running()),
        writes: vec![FLOW_ID.into()],
        endpoints: vec!["/api/arpeggio".into()],
        extra: json!({"channels": TRACKS, "rate": RATE, "active": arpeggio_output.is_some_and(|arpeggio_output| arpeggio_output.state.lock().unwrap().active)}),
        ..Default::default()
    }
}

/// Gives the answer of GET /api/arpeggio (see the file comment). Why: the face shows the song and the step.
pub fn status() -> Value {
    let arpeggio_output = output();
    let state = arpeggio_output.state.lock().unwrap();
    let mut answer = song_json(&state.song);
    let object = answer.as_object_mut().unwrap();
    object.insert("active".into(), json!(state.active));
    object.insert("refused".into(), json!(wbs_common::profile::refuse_test_signal()));
    object.insert("running".into(), json!(arpeggio_output.running()));
    object.insert("flow_id".into(), json!(FLOW_ID));
    object.insert("label".into(), json!(LABEL));
    object.insert("channel_count".into(), json!(TRACKS));
    object.insert("sample_rate".into(), json!(RATE));
    object.insert("step".into(), json!(arpeggio_output.step.load(Ordering::Relaxed)));
    object.insert("bars".into(), json!(BARS));
    object.insert("steps".into(), json!(STEPS));
    object.insert("octaves".into(), json!(OCTAVES));
    object.insert("waves".into(), json!(Wave::TONES.map(|wave| wave.name())));
    object.insert(
        "drums".into(),
        json!(Wave::DRUMS.map(|wave| {
            let (tune_hertz, decay_milliseconds) = wave.drum_defaults();
            let (lowest, highest) = wave.tune_range();
            json!({"wave": wave.name(), "label": wave.label(), "tune_hz": tune_hertz, "decay_ms": decay_milliseconds, "tune_range": [lowest, highest], "decay_range": [10, 2000]})
        })),
    );
    answer
}

/// Applies a POST /api/arpeggio (see the file comment), saves the song and gives the new status.
/// Why: the face edits the song and switches it.
pub fn post(body: &Map<String, Value>) -> Result<Value, String> {
    let arpeggio_output = output();
    let active = {
        let mut state = arpeggio_output.state.lock().unwrap();
        let mut song = state.song.clone();
        if let Some(seed) = body.get("generate") {
            let seed = seed.as_u64().unwrap_or_else(|| (util::now_seconds() * 1000.0) as u64 % 1_000_000 + 1);
            song = Song::generate(seed);
        }
        if body.get("clear").and_then(|value| value.as_bool()) == Some(true) {
            for track in song.tracks.iter_mut() {
                track.notes.clear();
            }
            song.seed = 0;
        }
        merge(&mut song, body)?;
        if let Some(track_fields) = body.get("toggle").and_then(|value| value.as_object()) {
            let number_of = |key: &str| track_fields.get(key).and_then(|value| value.as_u64()).map(|value| value as usize);
            let track_index = number_of("track").ok_or("toggle.track")?;
            // The hits of a drum have no pitch.
            let drum = song.tracks.get(track_index).map(|track| track.wave.is_drum()).unwrap_or(false);
            let (step, pitch) = (number_of("step").ok_or("toggle.step")?, if drum { 0 } else { number_of("pitch").ok_or("toggle.pitch")? });
            if track_index >= TRACKS || step >= STEPS || pitch >= PITCHES {
                return Err(format!("toggle: track < {TRACKS}, step < {STEPS}, pitch < {PITCHES}"));
            }
            song.tracks[track_index].toggle(step, pitch, number_of("len").unwrap_or(1));
        }
        match body.get("active") {
            None | Some(Value::Null) => {}
            Some(Value::Bool(active_flag)) => state.active = *active_flag,
            Some(_) => return Err("active: true / false".into()),
        }
        if song != state.song {
            state.song = song;
            state.revision += 1;
            save(&state.song);
        }
        state.active
    };
    if active {
        arpeggio_output.flow.ensure_open();
        arpeggio_output.clone().start_worker();
    } else if arpeggio_output.running() {
        arpeggio_output.stop_worker();
        arpeggio_output.flow.clear();
    }
    Ok(status())
}

impl ArpeggioOutput {
    /// Gives true while the worker runs. Why: the status and the device show it.
    fn running(&self) -> bool {
        self.thread.lock().unwrap().as_ref().map(|handle| !handle.is_finished()).unwrap_or(false)
    }

    /// Starts the worker when no worker runs and the install profile allows transmit.
    /// Why: the hooks and the POST start the song.
    fn start_worker(self: Arc<Self>) {
        // The last check of the install profile and TEST MODE (also for the restore at start). `active` is kept, and
        // the song plays when transmit is allowed and TEST MODE is on.
        if wbs_common::profile::refuse_test_signal().is_some() {
            return;
        }
        let mut slot = self.thread.lock().unwrap();
        if slot.as_ref().map(|handle| !handle.is_finished()).unwrap_or(false) {
            return;
        }
        self.run.store(true, Ordering::Release);
        let worker_self = self.clone();
        *slot = Some(wbs_common::spawn_named("mxl-arpeggio", move || worker_self.worker()));
    }

    /// Stops the worker and waits for it. Why: the hooks and the POST stop the song.
    fn stop_worker(&self) {
        self.run.store(false, Ordering::Release);
        let handle = self.thread.lock().unwrap().take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    /// Runs the song into the flow, one quantum at a time, paced in real time. It takes a new song at each revision.
    /// Why: the flow must carry the song live on the MXL clock.
    fn worker(&self) {
        let (song, mut revision) = {
            let state = self.state.lock().unwrap();
            (state.song.clone(), state.revision)
        };
        let mut synthesizer = ArpeggioSynthesizer::new(song, RATE as f64);
        let mut channel_buffers: Vec<Vec<f64>> = Vec::new();
        let interval = QUANTUM as f64 / RATE as f64;
        let mut start = Instant::now();
        let mut block_index = 0u64;
        while self.run.load(Ordering::Acquire) && !util::is_shutting_down() {
            {
                let state = self.state.lock().unwrap();
                if state.revision != revision {
                    revision = state.revision;
                    synthesizer.set_song(state.song.clone());
                }
            }
            synthesizer.fill(&mut channel_buffers, QUANTUM);
            super::spitters::write_planar(&self.flow, &channel_buffers);
            self.flow.meter_read(4800);
            self.step.store(synthesizer.step(), Ordering::Relaxed);
            block_index += 1;
            sleep_until(&mut start, &mut block_index, interval);
        }
    }
}

/// Gives the description of the arpeggio's flow, track by track (the SDP's (Session Description Protocol) a=label / a=track-name / a=i /
/// a=synthesizer-info): the wave, the level, the number of notes and their range.
///
/// Why: the receivers of the stream see what each channel carries.
pub fn describe(flow_id: &str) -> Option<wbs_plugin::services::FlowDescription> {
    use wbs_plugin::services::{ChannelDescription, FlowDescription};
    if flow_id != FLOW_ID {
        return None;
    }
    let state = OUTPUT.get()?.state.lock().ok()?;
    let song = &state.song;
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let note = |pitch_index: usize| {
        let midi_note = song.base_midi as usize + pitch_index;
        format!("{}{}", NAMES[midi_note % 12], midi_note as i64 / 12 - 1)
    };
    let slug = |text: &str| text.chars().map(|character| if character.is_ascii_alphanumeric() { character.to_ascii_uppercase() } else { '_' }).collect::<String>();
    let channels = song
        .tracks
        .iter()
        .enumerate()
        .map(|(track_index, track)| {
            let level = track.level_decibels.map(|level_decibels| format!("{level_decibels} dBFS")).unwrap_or_else(|| "muted".into());
            if track.wave.is_drum() {
                let voice = track.wave.label();
                let tune = if track.tune_hertz >= 1000.0 { format!("{} kHz", (track.tune_hertz / 100.0).round() / 10.0) } else { format!("{} Hz", track.tune_hertz.round()) };
                let decay = format!("{} ms", track.decay_milliseconds.round());
                let who = if track.name.eq_ignore_ascii_case(voice) { voice.to_string() } else { format!("{} ({voice})", track.name) };
                return ChannelDescription {
                    label: track.name.clone(),
                    track: format!("ARP{:02}_{}", track_index + 1, slug(&track.name)),
                    information: format!("{who} at {level}, tune {tune}, decay {decay}, {} hits", track.notes.len()),
                    params: format!("Voice={voice}; Level={level}; Tune={tune}; Decay={decay}; Hits={}", track.notes.len()),
                };
            }
            let range = match (track.notes.iter().map(|note| note.pitch).min(), track.notes.iter().map(|note| note.pitch).max()) {
                (Some(lowest), Some(highest)) if lowest != highest => format!(", {}-{}", note(lowest), note(highest)),
                (Some(lowest), _) => format!(", {}", note(lowest)),
                _ => String::new(),
            };
            ChannelDescription {
                label: track.name.clone(),
                track: format!("ARP{:02}_{}", track_index + 1, slug(&track.name)),
                information: format!("{} {} at {level}, {} notes{range}", track.name, track.wave.name(), track.notes.len()),
                params: format!("Wave={}; Level={level}; Notes={}; BPM={}", track.wave.name(), track.notes.len(), song.bpm),
            }
        })
        .collect();
    Some(FlowDescription { source: format!("M452M Bit Spitter Arpeggio, {} BPM{}", song.bpm, if song.seed != 0 { format!(", song {}", song.seed) } else { String::new() }), fault: String::new(), channels })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that `merge` reads what `song_json` writes, and refuses bad values. Why: the save must load again.
    #[test]
    fn merge_reads_what_status_writes() {
        let song = Song::generate(5);
        let song_value = song_json(&song);
        let mut back = Song::empty();
        merge(&mut back, song_value.as_object().unwrap()).unwrap();
        assert_eq!(back.tracks.iter().map(|track| track.notes.len()).collect::<Vec<_>>(), song.tracks.iter().map(|track| track.notes.len()).collect::<Vec<_>>());
        assert_eq!((back.bpm, back.base_midi, back.seed), (song.bpm, song.base_midi, song.seed));
        assert!(merge(&mut back, json!({"tracks": [{"wave": "kazoo"}]}).as_object().unwrap()).is_err());
        merge(&mut back, json!({"tracks": [null, {"level_db": null}]}).as_object().unwrap()).unwrap();
        assert_eq!(back.tracks[1].level_decibels, None);
    }

    /// Checks the drum fields and the load of a song saved before the drums. Why: old saves must still load.
    #[test]
    fn drums_read_back_and_old_songs_load() {
        let mut song = Song::generate(9);
        merge(&mut song, json!({"tracks": [null, null, null, null, {"tune_hz": 64, "decay_ms": 420}, {"wave": "hat_open"}]}).as_object().unwrap()).unwrap();
        assert_eq!((song.tracks[4].tune_hertz, song.tracks[4].decay_milliseconds), (64.0, 420.0));
        assert_eq!((song.tracks[5].wave, song.tracks[5].tune_hertz), (Wave::HatOpen, 8000.0), "a new drum takes its defaults");
        let song_value = song_json(&song);
        assert_eq!(song_value["tracks"][4]["tune_hz"], json!(64.0));
        assert!(song_value["tracks"][0].get("tune_hz").is_none(), "a tone has no tune");
        let mut back = Song::empty();
        merge(&mut back, song_value.as_object().unwrap()).unwrap();
        assert_eq!(back, Song { seed: song.seed, ..song.clone() });
        // A song saved before the drums: eight tones, no tune or decay.
        let old = json!({"bpm": 108.0, "base_midi": 36, "seed": 4, "tracks": [
            {"name": "Bass", "wave": "saw", "level_db": -6.0, "notes": [[0, 3, 5, 1.0]]},
            {"name": "Arp up", "wave": "square", "level_db": -12.0, "notes": []},
            {"name": "Arp down", "wave": "triangle", "level_db": -8.0, "notes": []},
            {"name": "Pad 3rd", "wave": "sine", "level_db": -10.0, "notes": []},
            {"name": "Pad 5th", "wave": "sine", "level_db": -10.0, "notes": [[0, 16, 19, 0.6]]},
            {"name": "Melody", "wave": "pluck", "level_db": -4.0, "notes": []},
            {"name": "Sparkle", "wave": "sine", "level_db": -12.0, "notes": []},
            {"name": "Stabs", "wave": "saw", "level_db": -14.0, "notes": [[2, 1, 24, 0.6]]}]});
        let mut old_song = Song::empty();
        merge(&mut old_song, old.as_object().unwrap()).unwrap();
        assert!(old_song.tracks.iter().all(|track| !track.wave.is_drum() && track.tune_hertz == 0.0));
        assert_eq!((old_song.tracks[4].name.as_str(), old_song.tracks[4].notes.len(), old_song.tracks[7].wave), ("Pad 5th", 1, Wave::Saw));
        assert!(merge(&mut old_song, json!({"tracks": [{"tune_hz": "high"}]}).as_object().unwrap()).is_err());
    }
}
