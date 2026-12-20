// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The two Shepard diagonals beside the PHASE meter: ASCENDING and DESCENDING (Generators crate, `shepard`). Each has
//! eight channels, one voice on each, one octave apart. Pitch and level go up together, or down together, for ever.
//! The flows: `wbs-flow-shepard-up` and `wbs-flow-shepard-down` (48 kHz, 8 ch).
//!
//! API:
//! - GET  /api/shepard: {up: {active, running, refused, flow_id, label, level_db, octave_s}, down: {…}, channels}
//! - POST /api/shepard {"dir": "up" | "down", any of: "active": bool, "level_db": -60 … 0 (the loudest voice),
//!   "octave_s": 0.5 … 60 (the seconds that a voice takes for one octave)}
//!
//! Both start on (as the REF tones beside them). The Tap keeps the settings in shepard.json beside the log.
//!
//! Why a separate file: they are one job with their own flows, store and API. Users: plugin.rs (the routes),
//! spitters.rs (the hooks), lib.rs (the devices), graph.rs and service.rs (`describe`).

use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use wbs_generators::shepard::{Direction, Shepard, LEVEL_RANGE, OCTAVE_S_RANGE, VOICES};

use super::{current_tai_ns, sleep_until, MxlFlow};

/// The two generators: (the name in the API, the flow id, the label, the direction). Why: the one list of both.
const BOTH: [(&str, &str, &str, Direction); 2] = [
    ("up", "wbs-flow-shepard-up", "WBS Shepard Tone Ascending (8 ch)", Direction::Up),
    ("down", "wbs-flow-shepard-down", "WBS Shepard Tone Descending (8 ch)", Direction::Down),
];
/// The sample rate of the flows, in Hz. Why: the synth and the flow use the same rate.
const RATE: u32 = 48000;
/// The frames of each pass of a worker. Why: the pace of the worker is one quantum.
const QUANTUM: usize = 256;

/// The setting of one generator. Why: the API changes it, the worker reads it and shepard.json keeps it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spec {
    active: bool,
    level_db: f64,
    octave_s: f64,
}

impl Default for Spec {
    /// Gives on, −12 dBFS, 5 s for each octave. Why: eight voices on two loudspeakers then stay below full scale.
    fn default() -> Self {
        Spec { active: true, level_db: -12.0, octave_s: 5.0 }
    }
}

impl Spec {
    /// Takes the fields of `m`; a field that is not there stays. Why: the POST and the load read the same form.
    fn merge(mut self, m: &Map<String, Value>) -> Result<Spec, String> {
        let num = |k: &str, (lo, hi): (f64, f64), now: f64| match m.get(k) {
            None | Some(Value::Null) => Ok(now),
            Some(v) => v.as_f64().map(|x| x.clamp(lo, hi)).ok_or_else(|| format!("{k}: a number")),
        };
        self.level_db = num("level_db", LEVEL_RANGE, self.level_db)?;
        self.octave_s = num("octave_s", OCTAVE_S_RANGE, self.octave_s)?;
        match m.get("active") {
            None | Some(Value::Null) => {}
            Some(Value::Bool(b)) => self.active = *b,
            Some(_) => return Err("active: true / false".into()),
        }
        Ok(self)
    }

    /// Gives the setting as JSON. Why: the status and the store.
    fn json(&self) -> Value {
        json!({"active": self.active, "level_db": self.level_db, "octave_s": self.octave_s})
    }
}

/// One generator: its flow, its setting and its worker. Why: each of the two works alone.
struct Out {
    k: usize,
    flow: Arc<MxlFlow>,
    spec: Mutex<Spec>,
    run: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// The two generators, made at the first use. Why: there is one pair for each Tap.
static OUTS: OnceLock<Vec<Arc<Out>>> = OnceLock::new();

/// Gives the pair, and makes it (with the saved settings) at the first call. Why: the hooks and the API share it.
fn outs_for(base: &str, domain_id: &str) -> &'static [Arc<Out>] {
    OUTS.get_or_init(|| make(base, domain_id, load()))
}

/// Makes a pair in this domain. Why: apart from the global pair, so that a test can run its own.
fn make(base: &str, domain_id: &str, specs: [Spec; 2]) -> Vec<Arc<Out>> {
    BOTH.iter()
        .enumerate()
        .map(|(k, &(_, id, label, _))| {
            Arc::new(Out {
                k,
                flow: Arc::new(MxlFlow::new(base, domain_id, id, label, RATE, VOICES, RATE as usize * 10, QUANTUM, "generator")),
                spec: Mutex::new(specs[k]),
                run: AtomicBool::new(false),
                thread: Mutex::new(None),
            })
        })
        .collect()
}

/// Gives the pair in the engine's domain. Why: the API uses it.
fn outs() -> &'static [Arc<Out>] {
    let e = super::engine();
    outs_for(&e.shared_memory_base_directory(), &e.domain_id())
}

/// Gives the pair if it is made. Why: the hooks and the lists must not make it.
fn made() -> &'static [Arc<Out>] {
    OUTS.get().map(|v| v.as_slice()).unwrap_or_default()
}

/// Gives the flows after they are made. Why: the hook of spitters.rs lists them.
pub fn live_flows() -> Vec<Arc<MxlFlow>> {
    made().iter().map(|o| o.flow.clone()).collect()
}

/// The hook for the engine start: it opens the flows and plays the generators that are on. Why: see spitters.rs.
pub fn on_engine_start(base: &str, domain_id: &str) {
    follow(outs_for(base, domain_id), true);
}

/// Follows the test signal switch (transmit of the install profile and TEST MODE). Why: see spitters.rs.
pub fn on_transmit(allowed: bool) {
    follow(made(), allowed);
}

/// Plays the generators that are on, or stops all with a clear ring (`active` is kept).
/// Why: the start, the switch and the tests use one path.
fn follow(outs: &[Arc<Out>], allowed: bool) {
    for o in outs {
        if allowed {
            o.flow.ensure_open();
            if o.spec.lock().unwrap().active {
                o.clone().start_worker();
            }
        } else {
            o.stop_worker();
            o.flow.clear();
        }
    }
}

/// The hook for the engine stop: the workers stop and the flows close. Why: see spitters.rs.
pub fn on_engine_stop() {
    for o in made() {
        o.stop_worker();
        o.flow.close();
    }
}

/// Gives the path of shepard.json, beside the log. Why: the settings stay after a restart.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("shepard.json")
}

/// Reads the saved settings; what is not there is the default. Why: a restart plays what played.
fn load() -> [Spec; 2] {
    let v: Value = std::fs::read_to_string(save_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    BOTH.map(|(dir, ..)| v[dir].as_object().and_then(|m| Spec::default().merge(m).ok()).unwrap_or_default())
}

/// Writes the settings of both. Why: each change is kept.
fn save(outs: &[Arc<Out>]) {
    let v: Map<String, Value> = outs.iter().map(|o| (BOTH[o.k].0.to_string(), o.spec.lock().unwrap().json())).collect();
    let _ = std::fs::write(save_path(), Value::Object(v).to_string());
}

/// Gives both as devices (GET /api/plugins). They are idle before their flows are made.
/// Why: each plugin lists its instances.
pub fn devices() -> Vec<wbs_plugin::Device> {
    BOTH.iter()
        .enumerate()
        .map(|(k, &(_, id, label, _))| wbs_plugin::Device {
            id: id.trim_start_matches("wbs-flow-").to_string(),
            label: label.into(),
            kind: "generator".into(),
            on: made().get(k).is_some_and(|o| o.running()),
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
    let mut v = json!({"channels": VOICES, "refused": wbs_common::profile::refuse_test_signal()});
    for o in outs() {
        let (dir, id, label, _) = BOTH[o.k];
        let mut s = o.spec.lock().unwrap().json();
        if o.running() {
            o.flow.birth();
        }
        s["running"] = json!(o.running());
        s["flow_id"] = json!(id);
        s["label"] = json!(label);
        v[dir] = s;
    }
    v
}

/// Applies a POST /api/shepard (see the file comment) and gives the new status. Why: the keys and knobs of the faces.
pub fn post(body: &Map<String, Value>) -> Result<Value, String> {
    let dir = body.get("dir").and_then(Value::as_str).unwrap_or("");
    let k = BOTH.iter().position(|b| b.0 == dir).ok_or("dir: up / down")?;
    let o = &outs()[k];
    let active = {
        let mut st = o.spec.lock().unwrap();
        *st = st.merge(body)?;
        st.active
    };
    save(outs());
    if active {
        o.flow.ensure_open();
        o.clone().start_worker();
    } else if o.running() {
        o.stop_worker();
        o.flow.clear();
    }
    Ok(status())
}

impl Out {
    /// Gives true while the worker runs. Why: the status and the device show it.
    fn running(&self) -> bool {
        self.thread.lock().unwrap().as_ref().is_some_and(|h| !h.is_finished())
    }

    /// Starts the worker when none runs and test signals are allowed. Why: the hooks and the POST start it.
    fn start_worker(self: Arc<Self>) {
        if wbs_common::profile::refuse_test_signal().is_some() {
            return;
        }
        let mut slot = self.thread.lock().unwrap();
        if slot.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        self.run.store(true, Ordering::Release);
        let me = self.clone();
        *slot = Some(wbs_common::spawn_named(&format!("mxl-shepard-{}", BOTH[self.k].0), move || me.worker()));
    }

    /// Stops the worker and waits for it. Why: the hooks and the POST stop it.
    fn stop_worker(&self) {
        self.run.store(false, Ordering::Release);
        let h = self.thread.lock().unwrap().take();
        if let Some(h) = h {
            let _ = h.join();
        }
    }

    /// Plays into the flow, one quantum at a time, paced in real time, from the place that TAI gives.
    /// Why: the flow must carry live audio on the MXL clock.
    fn worker(&self) {
        let spec = *self.spec.lock().unwrap();
        let mut synth = Shepard::new(RATE, BOTH[self.k].3, spec.level_db, spec.octave_s);
        synth.set_position(((current_tai_ns() as u128 * RATE as u128) / 1_000_000_000u128) as u64);
        let mut bufs = vec![vec![0.0f64; QUANTUM]; VOICES];
        let interval = QUANTUM as f64 / RATE as f64;
        let mut start = Instant::now();
        let mut n = 0u64;
        while self.run.load(Ordering::Acquire) && !wbs_common::is_shutting_down() {
            let spec = *self.spec.lock().unwrap();
            synth.set(spec.level_db, spec.octave_s);
            synth.fill(&mut bufs);
            self.flow.write_planar(&bufs);
            self.flow.meter_read(4800);
            n += 1;
            sleep_until(&mut start, &mut n, interval);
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
        let m = |v: Value| v.as_object().unwrap().clone();
        let s = Spec::default().merge(&m(json!({"level_db": 9, "octave_s": 0.01}))).unwrap();
        assert_eq!(s, Spec { active: true, level_db: 0.0, octave_s: 0.5 });
        assert!(!s.merge(&m(json!({"active": false}))).unwrap().active);
        assert!(s.merge(&m(json!({"octave_s": "fast"}))).is_err());
    }

    /// Both play eight channels into their own rings. Each channel of the staircase is live, and off is silent.
    #[test]
    fn both_play_and_stop() {
        wbs_common::profile::set_test_mode_unsaved(true);
        let base = crate::tests::scratch("shepard");
        let pair = make(&base, "dom", [Spec::default(); 2]);
        follow(&pair, true);
        pair.iter().for_each(|o| o.flow.birth());
        std::thread::sleep(std::time::Duration::from_millis(250));
        for o in &pair {
            assert!(o.running());
            let x = o.flow.read_planar(0, 4800);
            assert_eq!(x.len(), VOICES);
            let live = x.iter().filter(|c| c.iter().any(|v| v.abs() > 1e-4)).count();
            assert!(live >= VOICES - 1, "{}: {live} channels", BOTH[o.k].0);
        }
        for o in &pair {
            o.stop_worker();
            assert!(!o.running());
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
