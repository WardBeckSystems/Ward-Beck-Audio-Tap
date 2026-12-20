// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! AUDIO FOLLOW (X737): each announcer's audio detector drives a GPI (General Purpose Interface) of the VISION MIXER, and
//! each GPI cuts to the cameras in front of that announcer. No input and no output here: the detector states come in,
//! the mixer actions go out, so the tests drive it with fake detector states.
//!
//! Why: XTM.WBSps.ca#225 ("each audio detector is tied to a GPI of the switcher") and #226 ("then ties to a camera",
//! "a second set of cameras"). The announcers sit at the eight M7886 Announcer Turrets of COMS; the cameras stand in
//! front of them.
//!
//! - DETECTOR (per GPI): the raw state (speech over the THRESHOLD on the turret's microphone flow, or another detector's
//!   lamp) must hold for the ATTACK to turn the GPI on; it must be gone for the RELEASE to turn it off.
//! - SET A / SET B: each GPI names a camera (a mixer source) in each set; the GPIs cut to the set that is lit. The
//!   other set stands in when the picked camera is OFF or not ready (a PTZ (Pan-Tilt-Zoom) head still moving).
//! - AUTO-FOLLOW: a GPI that comes on puts its camera on preset (preview) and recalls its PTZ preset; once it has
//!   stayed on for its HOLD-OFF (and the last take is HOLD-OFF old) the camera goes to programme by CUT or
//!   AUTO. The last announcer to start talking wins. All quiet for WIDE AFTER: the WIDE camera (0: stay).
//!   Off: the lamps only; the director cuts.

use serde_json::{json, Value};

/// The GPI inputs of the VISION MIXER: one per announcer turret (COMS has eight M7886).
pub const GPIS: usize = 8;
/// The turrets, the M458S presence detectors and the A566 automixer inputs that a GPI can follow (eight of each).
pub const DETECTORS_PER_KIND: usize = 8;
/// The PTZ presets a GPI can recall (the PTZ engine keeps six per camera).
pub const PTZ_PRESETS: usize = 6;
/// The THRESHOLD range, dBFS (decibels below full scale).
pub const THRESHOLD_RANGE: (f64, f64) = (-70.0, 0.0);
/// The ATTACK range, milliseconds.
pub const ATTACK_RANGE: (f64, f64) = (0.0, 2000.0);
/// The RELEASE range, milliseconds.
pub const RELEASE_RANGE: (f64, f64) = (0.0, 5000.0);
/// The HOLD-OFF range, seconds (the orange knob).
pub const HOLD_OFF_RANGE: (f64, f64) = (0.0, 10.0);
/// The WIDE AFTER range, seconds.
pub const WIDE_AFTER_RANGE: (f64, f64) = (0.5, 60.0);

/// What a GPI follows. Why: the SOURCE ring of each GPI; the turrets come first and by default (#225).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detector {
    Off,
    /// M7886 Announcer Turret n: speech over the THRESHOLD on its microphone flow `wbs-coms-microphone<n>` (the turret's MICROPHONE keys
    /// gate that flow, so speech there means the microphone is open and the announcer talks)
    Turret(usize),
    /// M458S SIGNAL PRESENCE detector n: its state is "present"
    Presence(usize),
    /// A566 automixer input n: its DIALOG lamp
    Automix(usize),
}

impl Detector {
    /// Every detector in the order of the ring: OFF, TURRET 1-8, M458S 1-8, A566 1-8.
    pub fn every() -> Vec<Detector> {
        let numbers = 1..=DETECTORS_PER_KIND;
        std::iter::once(Detector::Off)
            .chain(numbers.clone().map(Detector::Turret))
            .chain(numbers.clone().map(Detector::Presence))
            .chain(numbers.map(Detector::Automix))
            .collect()
    }
    /// The word in the API (Application Programming Interface) and the IS-12 parameter ("turret-3"). Why: one word per pick for every protocol.
    pub fn word(self) -> String {
        match self {
            Detector::Off => "off".into(),
            Detector::Turret(number) => format!("turret-{number}"),
            Detector::Presence(number) => format!("presence-{number}"),
            Detector::Automix(number) => format!("automix-{number}"),
        }
    }
    /// The label on the face's ring ("TURRET 3"). Why: the yellow label of the turret is the face's; this is the default.
    pub fn label(self) -> String {
        match self {
            Detector::Off => "OFF".into(),
            Detector::Turret(number) => format!("TURRET {number}"),
            Detector::Presence(number) => format!("M458S {number}"),
            Detector::Automix(number) => format!("A566 {number}"),
        }
    }
    /// Reads a word ("turret-3"; "off"). Why: the POST body and the IS-12 parameter.
    pub fn parse(text: &str) -> Option<Detector> {
        let lower = text.trim().to_ascii_lowercase();
        if lower == "off" {
            return Some(Detector::Off);
        }
        let (kind, number) = lower.rsplit_once('-')?;
        let number: usize = number.parse().ok().filter(|number| (1..=DETECTORS_PER_KIND).contains(number))?;
        match kind {
            "turret" => Some(Detector::Turret(number)),
            "presence" => Some(Detector::Presence(number)),
            "automix" => Some(Detector::Automix(number)),
            _ => None,
        }
    }
}

/// The camera set the GPIs cut to. Why: the SET A / SET B keys (A the close-ups, B the other angle).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraSet {
    A,
    B,
}

/// How the follow takes a camera to programme. Why: the CUT / AUTO keys of the module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    Cut,
    Auto,
}

/// The settings of one GPI. Why: its SOURCE ring, its knobs and its two camera rings.
#[derive(Clone, Debug, PartialEq)]
pub struct GpiSettings {
    pub detector: Detector,
    /// dBFS: the speech level of a turret's microphone flow that counts as talking
    pub threshold_decibels: f64,
    /// how long the raw state must hold before the GPI comes on
    pub attack_milliseconds: f64,
    /// how long the raw state must be gone before the GPI goes off
    pub release_milliseconds: f64,
    /// the GPI must be on this long before its camera is taken, and no take comes sooner after the last
    pub hold_off_seconds: f64,
    /// the camera (a mixer source, 1-based) in SET A; 0 = OFF
    pub first_set_camera: usize,
    /// the camera in SET B; 0 = OFF
    pub second_set_camera: usize,
    /// the PTZ preset recalled on the camera when the GPI comes on, 1 … 6; 0 = none
    pub ptz_preset: usize,
}

impl GpiSettings {
    /// The defaults of GPI `number`: turret n, camera n in SET A, camera n + 8 in SET B (#226).
    pub fn default_for(number: usize) -> GpiSettings {
        GpiSettings {
            detector: Detector::Turret(number),
            threshold_decibels: -40.0,
            attack_milliseconds: 150.0,
            release_milliseconds: 800.0,
            hold_off_seconds: 1.5,
            first_set_camera: number,
            second_set_camera: number + GPIS,
            ptz_preset: 0,
        }
    }
    /// The camera of `set`, with the other set standing in when it is OFF. Why: B stands in for an OFF A (and A for B).
    pub fn camera(&self, set: CameraSet) -> (usize, usize) {
        match set {
            CameraSet::A => (self.first_set_camera, self.second_set_camera),
            CameraSet::B => (self.second_set_camera, self.first_set_camera),
        }
    }
}

/// The detector of one GPI as it runs. Why: the ATTACK and RELEASE timers and the lamp.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpiRunning {
    /// the lamp: the announcer talks
    pub on: bool,
    /// when the lamp came on (seconds on the follow's clock)
    pub on_since: f64,
    /// when the raw state last turned true (None: it is false)
    raw_since: Option<f64>,
    /// when the raw state last turned false (None: it is true)
    quiet_since: Option<f64>,
    /// the last level of a turret's microphone flow, dBFS (None: silence or not a turret)
    pub level_decibels: Option<f64>,
}

/// What the follow asks of the mixer (and the PTZ engine). Why: lib.rs carries them out; the tests read them.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// put mixer source n on preset
    Preview(usize),
    /// take mixer source n to programme (it goes on preset first when it is not there)
    Take(usize, Take),
    /// recall PTZ preset `preset` (1-based) on the camera of mixer source `source`
    RecallPreset { source: usize, preset: usize },
}

/// The whole AUDIO FOLLOW: the settings and what runs. Why: one state for the API, the tallies and the thread.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioFollow {
    pub gpis: Vec<GpiSettings>,
    pub auto_follow: bool,
    pub set: CameraSet,
    pub take: Take,
    /// the WIDE camera taken when all are quiet (0: stay on the last camera)
    pub wide: usize,
    pub wide_after_seconds: f64,
    pub running: Vec<GpiRunning>,
    /// the GPI whose camera the follow took last (1-based; 0 none)
    pub followed: usize,
    /// when the follow last took a camera
    last_take: Option<f64>,
    /// when the last GPI went off (None: one is on)
    all_quiet_since: Option<f64>,
}

impl Default for AudioFollow {
    fn default() -> AudioFollow {
        AudioFollow {
            gpis: (1..=GPIS).map(GpiSettings::default_for).collect(),
            auto_follow: false,
            set: CameraSet::A,
            take: Take::Cut,
            wide: 0,
            wide_after_seconds: 5.0,
            running: vec![GpiRunning::default(); GPIS],
            followed: 0,
            last_take: None,
            all_quiet_since: Some(0.0),
        }
    }
}

/// Reads a number in a range (clamped). Why: every knob of the body.
fn number_in(value: &Value, what: &str, (minimum, maximum): (f64, f64)) -> Result<f64, String> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        .filter(|number| number.is_finite())
        .map(|number| number.clamp(minimum, maximum))
        .ok_or_else(|| format!("{what}: {minimum} … {maximum}"))
}
/// Reads a whole number 0 … `maximum`. Why: the camera rings and the preset ring.
fn pick_in(value: &Value, what: &str, maximum: usize) -> Result<usize, String> {
    match value.as_f64().or_else(|| value.as_str().and_then(|text| text.trim().parse().ok())) {
        Some(number) if number >= 0.0 && number.round() as usize <= maximum => Ok(number.round() as usize),
        _ => Err(format!("{what}: 0 … {maximum}")),
    }
}
/// Reads a switch (true / false / 1 / 0).
fn switch(value: &Value, what: &str) -> Result<bool, String> {
    match value {
        Value::Bool(state) => Ok(*state),
        Value::Number(number) => Ok(number.as_f64().unwrap_or(0.0) != 0.0),
        _ => Err(format!("{what}: true or false")),
    }
}

impl AudioFollow {
    /// The settings and the lamps as GET /api/vmix gives them under "follow". Why: the face, the parameters and the
    /// STATEBASE read them here.
    pub fn json(&self) -> Value {
        json!({
            "auto_follow": self.auto_follow,
            "set": if self.set == CameraSet::A { "A" } else { "B" },
            "take": if self.take == Take::Cut { "cut" } else { "auto" },
            "wide": self.wide, "wide_after_s": self.wide_after_seconds, "followed": self.followed,
            "detectors": Detector::every().into_iter().map(|detector| json!([detector.word(), detector.label()])).collect::<Vec<_>>(),
            "gpis": self.gpis.iter().zip(&self.running).enumerate().map(|(index, (settings, running))| json!({
                "n": index + 1, "on": running.on, "source": settings.detector.word(), "label": settings.detector.label(),
                "threshold_db": settings.threshold_decibels, "attack_ms": settings.attack_milliseconds,
                "release_ms": settings.release_milliseconds, "hold_off_s": settings.hold_off_seconds,
                "camera_a": settings.first_set_camera, "camera_b": settings.second_set_camera, "preset": settings.ptz_preset,
                "level_db": running.level_decibels.map(|level| (level * 10.0).round() / 10.0),
            })).collect::<Vec<_>>(),
        })
    }

    /// The settings alone (no lamps), for vmix.json and the STATEBASE. Why: what is kept is only what a person set.
    pub fn settings_json(&self) -> Value {
        let mut whole = self.json();
        if let Some(object) = whole.as_object_mut() {
            object.remove("detectors");
            object.remove("followed");
        }
        for gpi in whole["gpis"].as_array_mut().into_iter().flatten() {
            if let Some(object) = gpi.as_object_mut() {
                object.remove("on");
                object.remove("label");
                object.remove("level_db");
                object.remove("n");
            }
        }
        whole
    }

    /// Reads kept settings over the defaults; anything missing or wrong keeps its default. Why: vmix.json and the
    /// STATEBASE (a hand-edited or older .WBS console file must not stop the mixer).
    pub fn from_settings(value: &Value) -> AudioFollow {
        let mut follow = AudioFollow::default();
        let mut body = value.as_object().cloned().unwrap_or_default();
        let gpis = body.remove("gpis");
        let _ = follow.apply_one(&body);
        for (index, gpi) in gpis.as_ref().and_then(Value::as_array).into_iter().flatten().enumerate().take(GPIS) {
            if let Some(object) = gpi.as_object() {
                // each key alone, so one bad key keeps only its own default
                for (key, setting) in object {
                    let mut single = serde_json::Map::new();
                    single.insert("gpi".into(), json!(index + 1));
                    single.insert(key.clone(), setting.clone());
                    let _ = follow.apply_one(&single);
                }
            }
        }
        follow
    }

    /// Applies one POST body's follow keys, checked on a copy first (an error changes nothing). Gives true when a
    /// setting changed. Why: the face, the parameters and a macro set the follow through POST /api/vmix.
    ///
    /// Keys: {"gpi": n, "source" | "threshold_db" | "attack_ms" | "release_ms" | "hold_off_s" | "camera_a" |
    /// "camera_b" | "preset"} for one GPI; {"auto_follow", "follow_set": "A" | "B", "follow_take": "cut" | "auto",
    /// "wide", "wide_after_s"} for the module.
    pub fn apply(&mut self, body: &serde_json::Map<String, Value>) -> Result<bool, String> {
        let mut next = self.clone();
        let changed = next.apply_one(body)?;
        *self = next;
        Ok(changed)
    }

    fn apply_one(&mut self, body: &serde_json::Map<String, Value>) -> Result<bool, String> {
        let before = (self.gpis.clone(), self.auto_follow, self.set, self.take, self.wide, self.wide_after_seconds);
        let get = |key: &str| body.get(key).filter(|value| !value.is_null());
        if let Some(value) = get("auto_follow") {
            self.auto_follow = switch(value, "auto_follow")?;
        }
        if let Some(value) = get("follow_set").or_else(|| get("set")) {
            self.set = match value.as_str().map(str::to_ascii_uppercase).as_deref() {
                Some("A") => CameraSet::A,
                Some("B") => CameraSet::B,
                _ => return Err("follow_set: A or B".into()),
            };
        }
        if let Some(value) = get("follow_take").or_else(|| get("take")) {
            self.take = match value.as_str().map(str::to_ascii_lowercase).as_deref() {
                Some("cut") => Take::Cut,
                Some("auto") => Take::Auto,
                _ => return Err("follow_take: cut or auto".into()),
            };
        }
        if let Some(value) = get("wide") {
            self.wide = pick_in(value, "wide", crate::SOURCES)?;
        }
        if let Some(value) = get("wide_after_s") {
            self.wide_after_seconds = number_in(value, "wide_after_s", WIDE_AFTER_RANGE)?;
        }
        if let Some(value) = get("gpi") {
            let number = pick_in(value, "gpi", GPIS).ok().filter(|number| *number >= 1).ok_or(format!("gpi: 1 … {GPIS}"))?;
            let settings = &mut self.gpis[number - 1];
            if let Some(value) = get("source") {
                settings.detector = value.as_str().and_then(Detector::parse).ok_or("source: off, turret-1 … 8, presence-1 … 8 or automix-1 … 8")?;
            }
            if let Some(value) = get("threshold_db") {
                settings.threshold_decibels = number_in(value, "threshold_db", THRESHOLD_RANGE)?;
            }
            if let Some(value) = get("attack_ms") {
                settings.attack_milliseconds = number_in(value, "attack_ms", ATTACK_RANGE)?;
            }
            if let Some(value) = get("release_ms") {
                settings.release_milliseconds = number_in(value, "release_ms", RELEASE_RANGE)?;
            }
            if let Some(value) = get("hold_off_s") {
                settings.hold_off_seconds = number_in(value, "hold_off_s", HOLD_OFF_RANGE)?;
            }
            if let Some(value) = get("camera_a") {
                settings.first_set_camera = pick_in(value, "camera_a", crate::SOURCES)?;
            }
            if let Some(value) = get("camera_b") {
                settings.second_set_camera = pick_in(value, "camera_b", crate::SOURCES)?;
            }
            if let Some(value) = get("preset") {
                settings.ptz_preset = pick_in(value, "preset", PTZ_PRESETS)?;
            }
        }
        Ok(before != (self.gpis.clone(), self.auto_follow, self.set, self.take, self.wide, self.wide_after_seconds))
    }

    /// Takes the settings of `kept`, keeping what runs (the lamps, the timers). Why: the STATEBASE restore.
    pub fn take_settings(&mut self, kept: &AudioFollow) {
        self.gpis = kept.gpis.clone();
        self.auto_follow = kept.auto_follow;
        self.set = kept.set;
        self.take = kept.take;
        self.wide = kept.wide;
        self.wide_after_seconds = kept.wide_after_seconds;
    }

    /// True when the body has a follow key. Why: lib.rs sends such a body here and not to the mixer.
    pub fn is_follow_body(body: &serde_json::Map<String, Value>) -> bool {
        ["gpi", "auto_follow", "follow_set", "follow_take", "wide", "wide_after_s"].iter().any(|key| body.contains_key(*key))
    }

    /// The camera GPI `number` (1-based) cuts to now: the lit set's camera, the other set's when that one is OFF or
    /// not `ready` (0: none). Why: SET A / SET B, and B standing in for a PTZ still on its way.
    pub fn camera_of(&self, number: usize, ready: &dyn Fn(usize) -> bool) -> usize {
        let (first, other) = self.gpis[number - 1].camera(self.set);
        match (first, other) {
            (0, other) => other,
            (first, 0) => first,
            (first, other) if !ready(first) && ready(other) => other,
            (first, _) => first,
        }
    }

    /// One step of the detectors and the follow at `now` (seconds), with each GPI's raw state (`raw[n-1]`: the
    /// detector says talking). `program` is the mixer's programme source; `ready` tells whether a camera (mixer source) is still
    /// (a PTZ that is not moving). Gives the lamps that changed and what the mixer must do.
    ///
    /// Why: the thread calls it each tick with the flows' levels; the tests call it with fake states.
    pub fn step(&mut self, now: f64, raw: &[bool], program: usize, ready: &dyn Fn(usize) -> bool) -> (Vec<usize>, Vec<Action>) {
        let mut changed = Vec::new();
        let mut actions = Vec::new();
        for index in 0..GPIS {
            let settings = &self.gpis[index];
            let running = &mut self.running[index];
            let talking = settings.detector != Detector::Off && raw.get(index).copied().unwrap_or(false);
            if talking {
                running.quiet_since = None;
                let since = *running.raw_since.get_or_insert(now);
                if !running.on && now - since >= settings.attack_milliseconds / 1000.0 - 1e-9 {
                    running.on = true;
                    running.on_since = now;
                    changed.push(index + 1);
                }
            } else {
                running.raw_since = None;
                let since = *running.quiet_since.get_or_insert(now);
                if running.on && now - since >= settings.release_milliseconds / 1000.0 - 1e-9 {
                    running.on = false;
                    changed.push(index + 1);
                }
            }
        }
        let any_on = self.running.iter().any(|running| running.on);
        if any_on {
            self.all_quiet_since = None;
        } else if self.all_quiet_since.is_none() {
            self.all_quiet_since = Some(now);
        }
        if !self.auto_follow {
            return (changed, actions);
        }
        // a GPI that just came on: its camera to preset, its PTZ preset recalled
        for &number in changed.iter().filter(|number| self.running[**number - 1].on) {
            let (first, other) = self.gpis[number - 1].camera(self.set);
            let camera = if first > 0 { first } else { other };
            if camera == 0 {
                continue;
            }
            let preset = self.gpis[number - 1].ptz_preset;
            if preset > 0 {
                actions.push(Action::RecallPreset { source: camera, preset });
            }
            if camera != program {
                actions.push(Action::Preview(camera));
            }
        }
        // the last announcer to start talking wins, once on for its HOLD-OFF
        let latest = (1..=GPIS).filter(|number| self.running[number - 1].on).max_by(|left, right| {
            self.running[left - 1].on_since.total_cmp(&self.running[right - 1].on_since).then(right.cmp(left))
        });
        if let Some(number) = latest {
            let hold_off = self.gpis[number - 1].hold_off_seconds;
            let held = now - self.running[number - 1].on_since >= hold_off - 1e-9;
            let rested = self.last_take.is_none_or(|last| now - last >= hold_off - 1e-9);
            let camera = self.camera_of(number, ready);
            if held && rested && camera > 0 {
                if camera != program {
                    actions.push(Action::Take(camera, self.take));
                    self.last_take = Some(now);
                }
                self.followed = number;
            }
        } else if let Some(quiet) = self.all_quiet_since {
            if self.wide > 0 && self.wide != program && now - quiet >= self.wide_after_seconds - 1e-9 {
                actions.push(Action::Take(self.wide, self.take));
                self.last_take = Some(now);
                self.followed = 0;
            }
        }
        (changed, actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Every camera ready. Why: most tests have no PTZ moving.
    fn every_camera_ready(_source: usize) -> bool {
        true
    }

    /// Runs the follow from `from` to `to` seconds in 50 milliseconds ticks with the same raw states; gives the actions.
    fn run(follow: &mut AudioFollow, from: f64, to: f64, raw: &[bool], program: &mut usize) -> Vec<Action> {
        let mut all = Vec::new();
        let mut now = from;
        while now <= to + 1e-9 {
            let (_, actions) = follow.step(now, raw, *program, &every_camera_ready);
            for action in &actions {
                if let Action::Take(source, _) = action {
                    *program = *source;
                }
            }
            all.extend(actions);
            now += 0.05;
        }
        all
    }

    /// The defaults of #225 / #226: GPI n = turret n, camera n in SET A, n + 8 in SET B; AUTO-FOLLOW off.
    #[test]
    fn defaults() {
        let follow = AudioFollow::default();
        assert_eq!(follow.gpis[2].detector, Detector::Turret(3));
        assert_eq!((follow.gpis[2].first_set_camera, follow.gpis[2].second_set_camera), (3, 11));
        assert!(!follow.auto_follow);
        assert_eq!(Detector::every().len(), 25);
        assert_eq!(Detector::parse("presence-8"), Some(Detector::Presence(8)));
        assert_eq!(Detector::parse("turret-9"), None);
    }

    /// The lamp comes on after the ATTACK, goes off after the RELEASE; a short gap keeps it on.
    #[test]
    fn attack_and_release() {
        let mut follow = AudioFollow::default();
        let mut program = 1;
        let talking = [true, false, false, false, false, false, false, false];
        run(&mut follow, 0.0, 0.10, &talking, &mut program);
        assert!(!follow.running[0].on, "not before the 150 ms ATTACK");
        run(&mut follow, 0.15, 0.20, &talking, &mut program);
        assert!(follow.running[0].on);
        run(&mut follow, 0.25, 0.80, &[false; 8], &mut program);
        assert!(follow.running[0].on, "a gap under the 800 ms RELEASE");
        run(&mut follow, 0.85, 1.0, &talking, &mut program);
        run(&mut follow, 1.05, 2.0, &[false; 8], &mut program);
        assert!(!follow.running[0].on);
    }

    /// #225 done-when: turrets 1 and 2 talking in turn light GPI 1 and 2 in turn; with AUTO-FOLLOW off nothing cuts.
    #[test]
    fn two_announcers_light_their_gpis_in_turn_and_nothing_cuts_without_auto_follow() {
        let mut follow = AudioFollow::default();
        let mut program = 20;
        let one = [true, false, false, false, false, false, false, false];
        let two = [false, true, false, false, false, false, false, false];
        let mut actions = run(&mut follow, 0.0, 3.0, &one, &mut program);
        assert!(follow.running[0].on && !follow.running[1].on);
        actions.extend(run(&mut follow, 3.05, 6.0, &two, &mut program));
        assert!(!follow.running[0].on && follow.running[1].on);
        assert!(actions.is_empty(), "AUTO-FOLLOW off: lamps only, the director cuts: {actions:?}");
        assert_eq!(program, 20);
    }

    /// #226 done-when: announcer 1 → camera 1 after the HOLD-OFF, announcer 2 → camera 2, SET B → camera 9.
    #[test]
    fn announcers_cut_to_their_cameras_after_the_hold_off() {
        let mut follow = AudioFollow { auto_follow: true, ..Default::default() };
        let mut program = 20;
        let one = [true, false, false, false, false, false, false, false];
        let two = [false, true, false, false, false, false, false, false];
        // on at 0.15 s; HOLD-OFF 1.5 s: preset at once, the take at 1.65 s
        let actions = run(&mut follow, 0.0, 1.6, &one, &mut program);
        assert_eq!(actions, vec![Action::Preview(1)]);
        assert_eq!(program, 20, "not before the HOLD-OFF");
        let actions = run(&mut follow, 1.65, 3.0, &one, &mut program);
        assert_eq!(actions, vec![Action::Take(1, Take::Cut)]);
        assert_eq!(follow.followed, 1);
        let actions = run(&mut follow, 3.05, 6.0, &two, &mut program);
        assert_eq!(actions, vec![Action::Preview(2), Action::Take(2, Take::Cut)]);
        // SET B, AUTO: announcer 1 now cuts to its B camera (1 + 8)
        follow.apply(json!({"follow_set": "B", "follow_take": "auto"}).as_object().unwrap()).unwrap();
        let actions = run(&mut follow, 6.05, 10.0, &one, &mut program);
        assert_eq!(actions, vec![Action::Preview(9), Action::Take(9, Take::Auto)]);
        assert_eq!(program, 9);
    }

    /// A cough (on for less than the HOLD-OFF) does not cut; a take comes no sooner than the HOLD-OFF after the last.
    #[test]
    fn hold_off_is_honoured() {
        let mut follow = AudioFollow { auto_follow: true, ..Default::default() };
        follow.gpis[1].release_milliseconds = 0.0;
        let mut program = 1;
        let two = [false, true, false, false, false, false, false, false];
        // a cough on turret 2: 0.5 s of sound, then quiet
        let mut actions = run(&mut follow, 0.0, 0.5, &two, &mut program);
        actions.extend(run(&mut follow, 0.55, 3.0, &[false; 8], &mut program));
        assert!(!actions.iter().any(|action| matches!(action, Action::Take(..))), "a cough must not cut: {actions:?}");
        assert_eq!(program, 1);
        // now a real talk on 2: cut at on + 1.5 s
        let actions = run(&mut follow, 3.05, 5.0, &two, &mut program);
        assert!(actions.contains(&Action::Take(2, Take::Cut)));
        // turret 1 starts at once and talks over: its take waits for 1.5 s on, and 1.5 s after the last take
        let both = [true, true, false, false, false, false, false, false];
        let actions = run(&mut follow, 5.05, 6.5, &both, &mut program);
        assert!(!actions.iter().any(|action| matches!(action, Action::Take(..))), "{actions:?}");
        let actions = run(&mut follow, 6.55, 8.0, &both, &mut program);
        assert!(actions.contains(&Action::Take(1, Take::Cut)), "the last to talk wins: {actions:?}");
    }

    /// B stands in when the A camera is OFF or not ready; all quiet goes to the WIDE camera.
    #[test]
    fn stand_in_and_wide() {
        let mut follow = AudioFollow { auto_follow: true, wide: 17, wide_after_seconds: 2.0, ..Default::default() };
        follow.gpis[0].ptz_preset = 3;
        // camera 1 still moving to its preset: camera 9 (SET B) stands in
        let not_one = |source: usize| source != 1;
        let one = [true, false, false, false, false, false, false, false];
        let mut actions = Vec::new();
        let mut now = 0.0;
        while now < 2.0 {
            actions.extend(follow.step(now, &one, 20, &not_one).1);
            now += 0.05;
        }
        assert_eq!(actions, vec![Action::RecallPreset { source: 1, preset: 3 }, Action::Preview(1), Action::Take(9, Take::Cut)]);
        follow.apply(json!({"gpi": 1, "camera_a": 0}).as_object().unwrap()).unwrap();
        assert_eq!(follow.camera_of(1, &every_camera_ready), 9, "A OFF: B");
        // all quiet: WIDE after 2 s (the RELEASE first)
        let mut program = 9;
        let actions = run(&mut follow, 2.0, 3.5, &[false; 8], &mut program);
        assert!(actions.is_empty(), "{actions:?}");
        let actions = run(&mut follow, 3.55, 5.0, &[false; 8], &mut program);
        assert_eq!(actions, vec![Action::Take(17, Take::Cut)]);
    }

    /// The settings come back the same; bad keys keep their defaults; a bad body changes nothing.
    #[test]
    fn settings_round_trip_and_errors() {
        let mut follow = AudioFollow::default();
        follow.apply(json!({"gpi": 4, "source": "automix-2", "camera_b": 22, "hold_off_s": 3, "preset": 2}).as_object().unwrap()).unwrap();
        follow.apply(json!({"auto_follow": true, "wide": 24, "follow_set": "b"}).as_object().unwrap()).unwrap();
        let back = AudioFollow::from_settings(&follow.settings_json());
        assert_eq!(back.gpis, follow.gpis);
        assert_eq!((back.auto_follow, back.set, back.wide), (true, CameraSet::B, 24));
        let before = follow.clone();
        assert!(follow.apply(json!({"gpi": 4, "camera_a": 5, "source": "nobody"}).as_object().unwrap()).is_err());
        assert_eq!(follow, before);
        let partial = AudioFollow::from_settings(&json!({"gpis": [{"source": "x", "camera_a": 7}]}));
        assert_eq!((partial.gpis[0].detector, partial.gpis[0].first_set_camera), (Detector::Turret(1), 7));
    }
}
