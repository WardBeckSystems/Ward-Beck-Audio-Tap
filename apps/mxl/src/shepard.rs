// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The two Shepard diagonals beside the PHASE meter: ASCENDING and DESCENDING (Generators crate, `shepard`). Each has
//! eight channels, one voice on each, one octave apart. Pitch and level go up together, or down together, for ever.
//! The flows: `wbs-flow-shepard-up` and `wbs-flow-shepard-down` (48 kilohertz, 8 channels).
//!
//! API (Application Programming Interface):
//! - GET  /api/shepard: {up: {active, running, refused, flow_id, label, level_db, octave_s}, down: {…}, channels}
//! - GET  /api/shepard/settings: {up: {active, level_db, octave_s}, down: {…}}; gives no ring (the parameter registry
//!   reads it)
//! - POST /api/shepard {"dir": "up" | "down", any of: "active": true / false, "level_db": -60 … 0 (the loudest voice),
//!   "octave_s": 0.5 … 60 (the seconds that a voice takes for one octave)}
//!
//! Both start on (as the reference tones beside them). The Tap keeps the settings in shepard.json beside the log.
//!
//! Why a separate file: they are one job with their own flows, store and API. Users: plugin.rs (the routes),
//! spitters.rs (the hooks), lib.rs (the devices), graph.rs and service.rs (`describe`).

use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use wbs_generators::shepard::{Direction, Shepard, LEVEL_RANGE, OCTAVE_SECONDS_RANGE, VOICES};

use super::{current_tai_nanoseconds, sleep_until, MxlFlow};

/// The two generators: (the name in the API, the flow id, the label, the direction). Why: the one list of both.
const BOTH: [(&str, &str, &str, Direction); 2] = [
    ("up", "wbs-flow-shepard-up", "WBS Shepard Tone Ascending (8 ch)", Direction::Up),
    ("down", "wbs-flow-shepard-down", "WBS Shepard Tone Descending (8 ch)", Direction::Down),
];
/// The sample rate of the flows, in hertz. Why: the synthesizer and the flow use the same rate.
const RATE: u32 = 48000;
/// The frames of each pass of a worker. Why: the pace of the worker is one quantum.
const QUANTUM: usize = 256;

/// The setting of one generator. Why: the API changes it, the worker reads it and shepard.json keeps it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShepardSettings {
    active: bool,
    level_decibels: f64,
    octave_seconds: f64,
}

impl Default for ShepardSettings {
    /// Gives on, −12 dBFS (decibels relative to full scale), 5 seconds for each octave. Why: eight voices on two loudspeakers then stay below full scale.
    fn default() -> Self {
        ShepardSettings { active: true, level_decibels: -12.0, octave_seconds: 5.0 }
    }
}

impl ShepardSettings {
    /// Takes the fields of `fields`; a field that is not there stays. Why: the POST and the load read the same form.
    pub(crate) fn merge(mut self, fields: &Map<String, Value>) -> Result<ShepardSettings, String> {
        let number_in = |key: &str, (lowest, highest): (f64, f64), now: f64| match fields.get(key) {
            None | Some(Value::Null) => Ok(now),
            Some(value) => value.as_f64().map(|number| number.clamp(lowest, highest)).ok_or_else(|| format!("{key}: a number")),
        };
        self.level_decibels = number_in("level_db", LEVEL_RANGE, self.level_decibels)?;
        self.octave_seconds = number_in("octave_s", OCTAVE_SECONDS_RANGE, self.octave_seconds)?;
        match fields.get("active") {
            None | Some(Value::Null) => {}
            Some(Value::Bool(active)) => self.active = *active,
            Some(_) => return Err("active: true / false".into()),
        }
        Ok(self)
    }

    /// Gives the setting as JSON (JavaScript Object Notation). Why: the status and the store.
    pub(crate) fn json(&self) -> Value {
        json!({"active": self.active, "level_db": self.level_decibels, "octave_s": self.octave_seconds})
    }
}

/// One generator: its flow, its setting and its worker. Why: each of the two works alone.
struct ShepardOutput {
    generator_index: usize,
    flow: Arc<MxlFlow>,
    settings: Mutex<ShepardSettings>,
    run: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// The two generators, made at the first use. Why: there is one pair for each Tap.
static OUTPUTS: OnceLock<Vec<Arc<ShepardOutput>>> = OnceLock::new();

/// Gives the pair, and makes it (with the saved settings) at the first call. Why: the hooks and the API share it.
fn outputs_for(base: &str, domain_id: &str) -> &'static [Arc<ShepardOutput>] {
    OUTPUTS.get_or_init(|| make(base, domain_id, load()))
}

/// Makes a pair in this domain. Why: apart from the global pair, so that a test can run its own.
fn make(base: &str, domain_id: &str, settings_pair: [ShepardSettings; 2]) -> Vec<Arc<ShepardOutput>> {
    BOTH.iter()
        .enumerate()
        .map(|(generator_index, &(_, id, label, _))| {
            Arc::new(ShepardOutput {
                generator_index,
                flow: Arc::new(MxlFlow::new(base, domain_id, id, label, RATE, VOICES, RATE as usize * 10, QUANTUM, "generator")),
                settings: Mutex::new(settings_pair[generator_index]),
                run: AtomicBool::new(false),
                thread: Mutex::new(None),
            })
        })
        .collect()
}

/// Gives the pair in the engine's domain. Why: the API uses it.
fn outputs() -> &'static [Arc<ShepardOutput>] {
    let media_engine = super::engine();
    outputs_for(&media_engine.shared_memory_base_directory(), &media_engine.domain_id())
}

/// Gives the pair if it is made. Why: the hooks and the lists must not make it.
fn made() -> &'static [Arc<ShepardOutput>] {
    OUTPUTS.get().map(|outputs| outputs.as_slice()).unwrap_or_default()
}

/// Gives the flows after they are made. Why: the hook of spitters.rs lists them.
pub fn live_flows() -> Vec<Arc<MxlFlow>> {
    made().iter().map(|output| output.flow.clone()).collect()
}

/// The hook for the engine start: it opens the flows and plays the generators that are on. Why: see spitters.rs.
pub fn on_engine_start(base: &str, domain_id: &str) {
    follow(outputs_for(base, domain_id), true);
}

/// Follows the test signal switch (transmit of the install profile and TEST MODE). Why: see spitters.rs.
pub fn on_transmit(allowed: bool) {
    follow(made(), allowed);
}

/// Plays the generators that are on, or stops all with a clear ring (`active` is kept).
/// Why: the start, the switch and the tests use one path.
fn follow(outputs: &[Arc<ShepardOutput>], allowed: bool) {
    for output in outputs {
        if allowed {
            output.flow.ensure_open();
            if output.settings.lock().unwrap().active {
                output.clone().start_worker();
            }
        } else {
            output.stop_worker();
            output.flow.clear();
        }
    }
}

/// The hook for the engine stop: the workers stop and the flows close. Why: see spitters.rs.
pub fn on_engine_stop() {
    for output in made() {
        output.stop_worker();
        output.flow.close();
    }
}

/// Gives the path of shepard.json, beside the log. Why: the settings stay after a restart.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("shepard.json")
}

/// Reads the saved settings; what is not there is the default. Why: a restart plays what played.
fn load() -> [ShepardSettings; 2] {
    let saved: Value = std::fs::read_to_string(save_path()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    BOTH.map(|(direction, ..)| saved[direction].as_object().and_then(|fields| ShepardSettings::default().merge(fields).ok()).unwrap_or_default())
}

/// Writes the settings of both. Why: each change is kept.
fn save(outputs: &[Arc<ShepardOutput>]) {
    let saved: Map<String, Value> = outputs.iter().map(|output| (BOTH[output.generator_index].0.to_string(), output.settings.lock().unwrap().json())).collect();
    let _ = std::fs::write(save_path(), Value::Object(saved).to_string());
}

/// Gives both as devices (GET /api/plugins). They are idle before their flows are made.
/// Why: each plugin lists its instances.
pub fn devices() -> Vec<wbs_plugin::Device> {
    BOTH.iter()
        .enumerate()
        .map(|(generator_index, &(_, id, label, _))| wbs_plugin::Device {
            id: id.trim_start_matches("wbs-flow-").to_string(),
            label: label.into(),
            kind: "generator".into(),
            on: made().get(generator_index).is_some_and(|output| output.running()),
            writes: vec![id.into()],
            endpoints: vec!["/api/shepard".into()],
            extra: json!({"channels": VOICES, "rate": RATE}),
            ..Default::default()
        })
        .collect()
}

/// Gives the answer of GET /api/shepard (see the file comment). A generator that is on gets its ring: the bars of the
/// faces need audio to measure (rings on want, XTM.WBSps.ca#62). Why: the two faces show it.
pub fn status() -> Value {
    let mut answer = json!({"channels": VOICES, "refused": wbs_common::profile::refuse_test_signal()});
    for output in outputs() {
        let (direction, id, label, _) = BOTH[output.generator_index];
        let mut entry = output.settings.lock().unwrap().json();
        if output.running() {
            output.flow.birth();
        }
        entry["running"] = json!(output.running());
        entry["flow_id"] = json!(id);
        entry["label"] = json!(label);
        answer[direction] = entry;
    }
    answer
}

/// Gives the answer of GET /api/shepard/settings: the settings of both, from the pair if it is made, else from the
/// store. It makes no flow and gives no ring.
///
/// Why: the parameter registry reads it on its own, with nobody looking (rings on want, XTM.WBSps.ca#62).
pub fn settings() -> Value {
    match made() {
        [up, down] => settings_json([*up.settings.lock().unwrap(), *down.settings.lock().unwrap()]),
        _ => settings_json(load()),
    }
}

/// Gives the settings of both under their names in the API. Why: `settings` and the test of the parameters use it.
pub(crate) fn settings_json([up, down]: [ShepardSettings; 2]) -> Value {
    json!({BOTH[0].0: up.json(), BOTH[1].0: down.json()})
}

/// Applies a POST /api/shepard (see the file comment) and gives the new status. Why: the keys and knobs of the faces.
pub fn post(body: &Map<String, Value>) -> Result<Value, String> {
    let direction = body.get("dir").and_then(Value::as_str).unwrap_or("");
    let generator_index = BOTH.iter().position(|both_entry| both_entry.0 == direction).ok_or("dir: up / down")?;
    let output = &outputs()[generator_index];
    let active = {
        let mut current = output.settings.lock().unwrap();
        *current = current.merge(body)?;
        current.active
    };
    save(outputs());
    if active {
        output.flow.ensure_open();
        output.clone().start_worker();
    } else if output.running() {
        output.stop_worker();
        output.flow.clear();
    }
    Ok(status())
}

impl ShepardOutput {
    /// Gives true while the worker runs. Why: the status and the device show it.
    fn running(&self) -> bool {
        self.thread.lock().unwrap().as_ref().is_some_and(|handle| !handle.is_finished())
    }

    /// Starts the worker when none runs and test signals are allowed. Why: the hooks and the POST start it.
    fn start_worker(self: Arc<Self>) {
        if wbs_common::profile::refuse_test_signal().is_some() {
            return;
        }
        let mut slot = self.thread.lock().unwrap();
        if slot.as_ref().is_some_and(|handle| !handle.is_finished()) {
            return;
        }
        self.run.store(true, Ordering::Release);
        let worker_self = self.clone();
        *slot = Some(wbs_common::spawn_named(&format!("mxl-shepard-{}", BOTH[self.generator_index].0), move || worker_self.worker()));
    }

    /// Stops the worker and waits for it. Why: the hooks and the POST stop it.
    fn stop_worker(&self) {
        self.run.store(false, Ordering::Release);
        let handle = self.thread.lock().unwrap().take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    /// Plays into the flow, one quantum at a time, paced in real time, from the place that TAI (International Atomic Time) gives.
    /// Why: the flow must carry live audio on the MXL (Media eXchange Layer) clock.
    fn worker(&self) {
        let settings = *self.settings.lock().unwrap();
        let mut synthesizer = Shepard::new(RATE, BOTH[self.generator_index].3, settings.level_decibels, settings.octave_seconds);
        synthesizer.set_position(((current_tai_nanoseconds() as u128 * RATE as u128) / 1_000_000_000u128) as u64);
        let mut voice_buffers = vec![vec![0.0f64; QUANTUM]; VOICES];
        let interval = QUANTUM as f64 / RATE as f64;
        let mut start = Instant::now();
        let mut block_index = 0u64;
        while self.run.load(Ordering::Acquire) && !wbs_common::is_shutting_down() {
            let settings = *self.settings.lock().unwrap();
            synthesizer.set(settings.level_decibels, settings.octave_seconds);
            synthesizer.fill(&mut voice_buffers);
            self.flow.write_planar(&voice_buffers);
            self.flow.meter_read(4800);
            block_index += 1;
            sleep_until(&mut start, &mut block_index, interval);
        }
    }
}

/// Gives the words of the signal path for one of the two flows. Why: the signal map shows what the flow carries.
pub fn what(flow_id: &str) -> Option<(&'static str, &'static str)> {
    match flow_id {
        "wbs-flow-shepard-up" => Some(("Shepard Ascending", "Shepard tone ascending: eight voices an octave apart, 40 Hz ... 10 kHz, pitch and level rise together without end")),
        "wbs-flow-shepard-down" => Some(("Shepard Descending", "Shepard tone descending: eight voices an octave apart, 10 kHz ... 40 Hz, pitch and level fall together without end")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A setting keeps what the body does not name, holds the limits, and refuses a wrong type.
    #[test]
    fn a_setting_merges_and_holds_its_limits() {
        let fields_of = |body: Value| body.as_object().unwrap().clone();
        let settings = ShepardSettings::default().merge(&fields_of(json!({"level_db": 9, "octave_s": 0.01}))).unwrap();
        assert_eq!(settings, ShepardSettings { active: true, level_decibels: 0.0, octave_seconds: 0.5 });
        assert!(!settings.merge(&fields_of(json!({"active": false}))).unwrap().active);
        assert!(settings.merge(&fields_of(json!({"octave_s": "fast"}))).is_err());
    }

    /// Both play eight channels into their own rings. Each channel of the staircase is live, and off is silent.
    #[test]
    fn both_play_and_stop() {
        wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Full); // the default profile transmits nothing
        wbs_common::profile::set_test_mode_unsaved(true);
        let base = crate::tests::scratch("shepard");
        let pair = make(&base, "dom", [ShepardSettings::default(); 2]);
        follow(&pair, true);
        pair.iter().for_each(|output| output.flow.birth());
        std::thread::sleep(std::time::Duration::from_millis(250));
        for output in &pair {
            assert!(output.running());
            let planar = output.flow.read_planar(0, 4800);
            assert_eq!(planar.len(), VOICES);
            let live = planar.iter().filter(|channel| channel.iter().any(|sample| sample.abs() > 1e-4)).count();
            assert!(live >= VOICES - 1, "{}: {live} channels", BOTH[output.generator_index].0);
        }
        for output in &pair {
            output.stop_worker();
            assert!(!output.running());
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
