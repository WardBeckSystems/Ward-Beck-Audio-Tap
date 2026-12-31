// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The AUDIO FOLLOW's input and output: it reads the detectors, runs the follow (follow.rs) and carries out what the
//! follow asks of the mixer, the PTZ (Pan-Tilt-Zoom) engine and the STATEBASE.
//!
//! Why a separate file: follow.rs has no input and no output, so its tests drive it with fake detector states. This
//! file is the part that reads and sends, apart from the keys (engine.rs) and the FlowXer client (flowxer.rs).
//!
//! What a GPI (General Purpose Interface) reads, every `TICK`:
//! - TURRET n: the new samples of the MXL (Media eXchange Layer) flow `wbs-coms-mic<n>`, through the Tap's MXL reader
//!   (the same `wbs_plugin::services::mxl()` the M458S detectors read); the peak of the tick over the THRESHOLD is
//!   talking. COMS gates that flow with the turret's MICROPHONE keys, so a closed microphone is silence there.
//! - M458S n: GET /api/signal-presence, its detector's state "present" (in this process or another rack's).
//! - A566 n: GET /api/a566, its input's DIALOG lamp.
//!
//! What it sends: the camera to preview and a CUT or AUTO through the mixer's own POST (so FlowXer, the IS-07
//! tallies and the TALLY bucket all follow, and through `tally.cams` the PTZ keys light), a PTZ preset recall as
//! POST /api/ptz/<camera>/preset {"recall": k}. The PTZ camera of a mixer source is the TALLY bucket's map (source →
//! lamp → camera, GET /api/tally); with no TALLY in the Tap, the PTZ camera of the same number.

use crate::follow::{Action, AudioFollow, Detector, Take, GPIS};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The tick of the detectors. Why: 50 milliseconds reads are small, and a cut 50 milliseconds late is not seen.
pub const TICK: Duration = Duration::from_millis(50);
/// The STATEBASE key of the follow's settings (names and picks, #185). Why: one name for the save, the restore and
/// the .WBS console file.
pub const STATEBASE_KEY: &str = "vmix.follow";
/// The longest wait for the STATEBASE at the start. Why: the racks start together; after this the Tap goes on without.
const STATEBASE_WAIT: Duration = Duration::from_secs(60);
/// How long the TALLY bucket's source → camera map is kept before it is read again.
const CAMERA_MAP_KEEP: Duration = Duration::from_secs(5);

/// True once the STATEBASE restore is done (or given up). Why: no save before it, so a fresh start does not
/// overwrite the kept settings.
static RESTORED: AtomicBool = AtomicBool::new(false);

/// The microphone flow of turret `number`. Why: COMS names them so (`wbs-coms-mic1` … 8).
pub fn turret_flow(number: usize) -> String {
    format!("wbs-coms-mic{number}")
}

/// The most samples of all channels together that one tick reads. Why: another program can have a flow of this name with
/// many channels and a long ring, and what is read is memory.
const MOST_SAMPLES: usize = 5 * 48_000 * 64;

/// The reader of one turret's microphone flow between ticks: its flow and where the last read stopped.
#[derive(Default)]
struct FlowReader {
    flow: String,
    last_head: Option<usize>,
}

impl FlowReader {
    /// Reads the samples written since the last tick and gives their peak in dBFS (decibels below full scale; None:
    /// none came, or silence). Why: the level of the turret's microphone for the THRESHOLD.
    fn peak_decibels(&mut self, flow: &str) -> Option<f64> {
        if self.flow != flow {
            self.flow = flow.to_string();
            self.last_head = None;
        }
        let reader = wbs_plugin::services::mxl();
        let information = reader.flow_information(flow)?;
        let head = reader.write_head(flow)?;
        let length = information.buffer_length;
        if length == 0 {
            return None;
        }
        let last = self.last_head.replace(head)?;
        let count = (head + length - last) % length;
        // a reader more than half a ring behind, or behind by more than one read may hold, skips to the live edge
        if count == 0 || count > length / 2 || count > MOST_SAMPLES / information.channel_count.max(1) {
            return None;
        }
        let peak = reader.read_planar(flow, last, count).iter().flatten().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        (peak > 0.0).then(|| 20.0 * (peak as f64).log10())
    }
}

/// Reads a JSON (JavaScript Object Notation) GET of another plugin (this process or another rack's). Why: the M458S, the A566, the PTZ engine
/// and the TALLY bucket are other crates; the routes keep them apart.
fn get_json(path: &str) -> Option<Value> {
    match wbs_plugin::route_get(path, "")? {
        Ok(wbs_plugin::Reply::Json(_, bytes)) => serde_json::from_slice(&bytes).ok(),
        _ => None,
    }
}

/// The detectors' raw states and the turrets' levels of one tick. Why: `drive` takes the states; GET shows the levels.
pub struct Reading {
    pub talking: [bool; GPIS],
    pub levels: [Option<f64>; GPIS],
}

/// Reads every GPI's detector once. Why: each tick of the thread.
fn read_detectors(follow: &AudioFollow, readers: &mut [FlowReader]) -> Reading {
    let mut reading = Reading { talking: [false; GPIS], levels: [None; GPIS] };
    let uses = |wanted: fn(&Detector) -> bool| follow.gpis.iter().any(|settings| wanted(&settings.detector));
    let presence = uses(|detector| matches!(detector, Detector::Presence(_))).then(|| get_json("/api/signal-presence")).flatten();
    let automix = uses(|detector| matches!(detector, Detector::Automix(_))).then(|| get_json("/api/a566")).flatten();
    for (index, settings) in follow.gpis.iter().enumerate() {
        reading.talking[index] = match settings.detector {
            Detector::Off => false,
            Detector::Turret(number) => {
                let level = readers[index].peak_decibels(&turret_flow(number));
                reading.levels[index] = level;
                level.is_some_and(|level| level >= settings.threshold_decibels)
            }
            Detector::Presence(number) => presence.as_ref().is_some_and(|state| state["detectors"][number - 1]["state"] == "present"),
            Detector::Automix(number) => automix.as_ref().is_some_and(|state| state["channels"][number - 1]["dialog"] == true),
        };
    }
    reading
}

/// The PTZ camera of mixer source `source`: the TALLY bucket's lamp that shows the source names it; else the PTZ
/// camera of the same number when the PTZ engine has one (None: no PTZ camera). Why: the preset recall and the
/// "not ready" of SET B's stand-in.
fn ptz_camera_of(source: usize, ptz: &Value) -> Option<u32> {
    type Kept = Option<(Instant, Value)>;
    static KEPT: std::sync::Mutex<Kept> = std::sync::Mutex::new(None);
    let tally = {
        let mut kept = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if kept.as_ref().is_none_or(|(at, _)| at.elapsed() >= CAMERA_MAP_KEEP) {
            *kept = Some((Instant::now(), get_json("/api/tally").unwrap_or(Value::Null)));
        }
        kept.as_ref().map(|(_, tally)| tally.clone()).unwrap_or(Value::Null)
    };
    let lamps = tally["map"].as_array().into_iter().flatten().zip(tally["cams"].as_array().into_iter().flatten());
    for (lamp_source, camera) in lamps {
        if lamp_source.as_u64() == Some(source as u64) {
            if let Some(camera) = camera.as_u64().filter(|camera| *camera > 0) {
                return Some(camera as u32);
            }
        }
    }
    ptz["cameras"].get(source.to_string()).map(|_| source as u32)
}

/// True when the camera of mixer source `source` is still: no PTZ, or a PTZ not moving and not on its way to a
/// preset. Why: SET B stands in for a PTZ still moving (#226).
fn camera_ready(source: usize, ptz: &Value) -> bool {
    match ptz_camera_of(source, ptz) {
        Some(camera) => {
            let state = &ptz["cameras"][camera.to_string()];
            !(state["moving"] == true || state["flying"] == true || !state["going_to"].is_null())
        }
        None => true,
    }
}

/// One step of the follow at `now` seconds with the detectors' states, then what it asks is done. Gives the actions.
///
/// Why: the thread calls it each tick; the tests (and a LOGIC script) call it with fake states.
pub fn drive(reading: &Reading, now: f64) -> Vec<Action> {
    let wants_ptz = {
        let state = crate::lock();
        state.follow.auto_follow && (reading.talking.iter().any(|talking| *talking) || state.follow.running.iter().any(|running| running.on))
    };
    let ptz = if wants_ptz { get_json("/api/ptz").unwrap_or(Value::Null) } else { Value::Null };
    let ready = |source: usize| camera_ready(source, &ptz);
    let (actions, preview) = {
        let mut state = crate::lock();
        // the AUDIO FOLLOW cuts the programme, M/E 1, whichever M/E the panel is on
        let programme = state.mixer.bank(0);
        let program = programme.program_source;
        for (running, level) in state.follow.running.iter_mut().zip(reading.levels) {
            running.level_decibels = level;
        }
        let (changed, actions) = state.follow.step(now, &reading.talking, program, &ready);
        if !changed.is_empty() {
            publish(&state.follow);
        }
        (actions, programme.preview_source)
    };
    let mut preview = preview;
    for action in &actions {
        let body = |value: Value| value.as_object().cloned().unwrap_or_default();
        let result = match action {
            Action::Preview(source) => {
                preview = *source;
                crate::post(&body(json!({"pvw": source, "me": 1})))
            }
            Action::Take(source, take) => {
                let mut result = Ok(Value::Null);
                if preview != *source {
                    result = crate::post(&body(json!({"pvw": source, "me": 1})));
                }
                let key = if *take == Take::Cut { "cut" } else { "auto" };
                result.and_then(|_| crate::post(&body(json!({ key: true, "me": 1 }))))
            }
            Action::RecallPreset { source, preset } => match ptz_camera_of(*source, &ptz) {
                Some(camera) => match wbs_plugin::route_post(&format!("/api/ptz/{camera}/preset"), &json!({"recall": preset}).to_string()) {
                    Some(Ok(_)) | None => Ok(Value::Null),
                    Some(Err(error)) => Err(format!("PTZ camera {camera} preset {preset}: {error:?}")),
                },
                None => Ok(Value::Null),
            },
        };
        if let Err(error) = result {
            wbs_log::log_limited(wbs_log::Level::Warn, "vmix", "follow", Duration::from_secs(10), &format!("AUDIO FOLLOW {action:?}: {error}"));
        }
    }
    if !actions.is_empty() {
        publish(&crate::lock().follow);
    }
    actions
}

/// Puts each GPI's lamp and whether its camera is on air into the tally store (IS-07). `set` sends only changes.
///
/// Why: #225 "an IS-07 tally (its state)"; another system (or a turret's lamp) reads who talks without asking.
pub fn publish(follow: &AudioFollow) {
    let program = wbs_tally::value("vmix/pgm").and_then(|value| value.as_u64()).unwrap_or(0) as usize;
    for (index, (settings, running)) in follow.gpis.iter().zip(&follow.running).enumerate() {
        let number = index + 1;
        let label = settings.detector.label();
        wbs_tally::set(&format!("vmix/gpi/{number}/on"), &format!("VISION MIXER · GPI {number} · {label}"), "VISION MIXER", json!(running.on), "tap");
        let on_air = program > 0 && (settings.first_set_camera == program || settings.second_set_camera == program);
        wbs_tally::set(&format!("vmix/gpi/{number}/program"), &format!("VISION MIXER · GPI {number} · CAMERA ON AIR"), "VISION MIXER", json!(on_air), "tap");
    }
    // each turret's own lamp (COMS reads it for the M755): red while a camera of a GPI that listens to it is on air
    for turret in 1..=GPIS {
        let on_air = program > 0
            && follow.gpis.iter().any(|settings| settings.detector == Detector::Turret(turret) && (settings.first_set_camera == program || settings.second_set_camera == program));
        wbs_tally::set(&format!("vmix/program/{}", turret_flow(turret)), &format!("VISION MIXER · STATION {turret} · CAMERA ON AIR"), "VISION MIXER", json!(on_air), "tap");
    }
}

/// Saves the follow's settings in the STATEBASE. Gives true when saved; false before the restore or with no
/// STATEBASE. Why: names and picks live in the STATEBASE (#185), and the .WBS console file carries it.
pub fn save_statebase(follow: &AudioFollow) -> bool {
    if !RESTORED.load(Ordering::Acquire) {
        return false;
    }
    matches!(wbs_plugin::route_post("/api/statebase", &json!({ STATEBASE_KEY: follow.settings_json() }).to_string()), Some(Ok(_)))
}

/// Asks the STATEBASE for the kept settings until it answers (another rack's process may start later), then puts
/// them in. Why: the picks are the same in every window and after a restart.
fn restore_later() {
    wbs_plugin::spawn_named("vmix-follow-restore", || {
        let started = Instant::now();
        while started.elapsed() < STATEBASE_WAIT {
            if let Some(statebase) = get_json("/api/statebase") {
                let kept = &statebase["values"][STATEBASE_KEY];
                if kept.is_object() {
                    let mut state = crate::lock();
                    state.follow.take_settings(&AudioFollow::from_settings(kept));
                    publish(&state.follow);
                }
                RESTORED.store(true, Ordering::Release);
                return;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        wbs_log::warn("vmix", "no STATEBASE answered: the AUDIO FOLLOW picks are kept in vmix.json only this run");
        RESTORED.store(true, Ordering::Release);
    });
}

/// Starts the restore and the detector thread. Why: lib.rs `start` calls it once.
pub fn start() {
    restore_later();
    publish(&crate::lock().follow);
    wbs_plugin::spawn_named("vmix-follow", || {
        let clock = Instant::now();
        let mut readers: Vec<FlowReader> = (0..GPIS).map(|_| FlowReader::default()).collect();
        loop {
            std::thread::sleep(TICK);
            if wbs_common::is_shutting_down() {
                return;
            }
            let follow = crate::lock().follow.clone();
            let reading = read_detectors(&follow, &mut readers);
            drive(&reading, clock.elapsed().as_secs_f64());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// A fake MXL reader: turret 1's microphone flow carries speech at −20 dBFS, turret 2's flow is silent, the rest are not
    /// there. Each look at the head moves it 2400 frames (50 milliseconds at 48 kHz).
    struct FakeMxl {
        head: AtomicUsize,
        /// The head of a flow of 1024 channels, 20000 frames further at each look.
        wide_head: AtomicUsize,
    }
    const RING: usize = 48_000;
    const WIDE_RING: usize = 480_000;
    impl wbs_plugin::services::Mxl for FakeMxl {
        fn flow_information(&self, flow_id: &str) -> Option<wbs_plugin::services::FlowInformation> {
            if flow_id == "wide" {
                return Some(wbs_plugin::services::FlowInformation { flow_id: flow_id.into(), channel_count: 1024, sample_rate: 48_000, buffer_length: WIDE_RING, ..Default::default() });
            }
            ["wbs-coms-mic1", "wbs-coms-mic2"].contains(&flow_id).then(|| wbs_plugin::services::FlowInformation {
                flow_id: flow_id.into(), channel_count: 1, sample_rate: 48_000, buffer_length: RING, ..Default::default()
            })
        }
        fn write_head(&self, flow_id: &str) -> Option<usize> {
            if flow_id == "wide" {
                return Some(self.wide_head.fetch_add(20_000, Ordering::Relaxed) % WIDE_RING);
            }
            self.flow_information(flow_id).map(|_| self.head.fetch_add(2400, Ordering::Relaxed) % RING)
        }
        fn read_planar(&self, flow_id: &str, _start: usize, count: usize) -> Vec<Vec<f32>> {
            assert_ne!(flow_id, "wide", "one read of {count} frames of 1024 channels");
            let amplitude = if flow_id == "wbs-coms-mic1" { 0.1 } else { 0.0 };
            vec![(0..count).map(|frame| if frame % 2 == 0 { amplitude } else { -amplitude }).collect()]
        }
    }

    /// A turret talks when the new samples of its microphone flow peak over the THRESHOLD; a silent or missing flow does not.
    #[test]
    fn turret_microphone_flows_are_read_through_the_mxl_reader() {
        wbs_plugin::services::provide_mxl(Box::new(FakeMxl { head: AtomicUsize::new(0), wide_head: AtomicUsize::new(0) }));
        let mut follow = AudioFollow::default();
        let mut readers: Vec<FlowReader> = (0..GPIS).map(|_| FlowReader::default()).collect();
        // the first look only finds where the heads are
        let first = read_detectors(&follow, &mut readers);
        assert!(!first.talking.iter().any(|talking| *talking));
        let reading = read_detectors(&follow, &mut readers);
        assert_eq!(reading.talking, [true, false, false, false, false, false, false, false]);
        assert!((reading.levels[0].unwrap() + 20.0).abs() < 0.01, "{:?}", reading.levels[0]);
        assert_eq!(reading.levels[1], None, "silence has no level");
        // a THRESHOLD over the speech: not talking
        follow.apply(serde_json::json!({"gpi": 1, "threshold_db": -10}).as_object().unwrap()).unwrap();
        assert!(!read_detectors(&follow, &mut readers).talking[0]);
        // a flow of many channels that is far ahead is not read
        let mut wide = FlowReader::default();
        assert_eq!((wide.peak_decibels("wide"), wide.peak_decibels("wide")), (None, None));
        // OFF reads nothing
        follow.apply(serde_json::json!({"gpi": 1, "source": "off"}).as_object().unwrap()).unwrap();
        assert!(!read_detectors(&follow, &mut readers).talking[0]);
    }
}
