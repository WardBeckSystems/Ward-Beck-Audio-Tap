// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The POD-33's four reference tones, each its own generator and its own flow (user, 2026-12-09: "none of these
//! should work in partnership with one another", "they should start on"): REF 1 wbs-flow-ref-tone, REF 2 … 4
//! wbs-flow-ref-tone-2 … -4. Each plays its own setting (apps/patchbay's /api/test_tone {ref, …} hands it over
//! through services::Mxl::set_ref_tone), silent while it is off. All four start on: 1 kHz, −18 dBFS, stereo.
//! Written by the engine's tone worker on the MXL clock, L on the odd channels (L C Ls), R on the even (R LFE Rs).

use serde_json::Value;
use std::sync::Mutex;

pub const REFS: usize = 4;

pub fn flow_id(n: usize) -> String {
    if n == 0 { "wbs-flow-ref-tone".into() } else { format!("wbs-flow-ref-tone-{}", n + 1) }
}

pub fn label(n: usize) -> String {
    if n == 0 { "Ward-Beck POD-33 Precision Tone Flow (Float32 5.1)".into() } else { format!("Ward-Beck POD-33 REF {} Tone Flow (Float32 5.1)", n + 1) }
}

/// One REF's setting, as /api/test_tone takes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub freq: f64,
    pub freq_r: Option<f64>,
    pub level_db: f64,
    pub channel: String,
    pub beep_hz: f64,
    pub beep_left: bool,
    pub pps: f64,
}

impl Default for Spec {
    fn default() -> Self {
        Spec { freq: 1000.0, freq_r: None, level_db: -18.0, channel: "stereo".into(), beep_hz: 0.0, beep_left: false, pps: 0.0 }
    }
}

impl Spec {
    pub fn from_json(v: &Value) -> Spec {
        let d = Spec::default();
        let f = |k: &str| v.get(k).and_then(|x| x.as_f64());
        Spec {
            freq: f("freq").unwrap_or(d.freq),
            freq_r: f("freq_r").filter(|x| *x > 0.0),
            level_db: f("level_db").unwrap_or(d.level_db),
            channel: v.get("channel").and_then(|x| x.as_str()).unwrap_or("stereo").to_string(),
            beep_hz: f("beep_hz").unwrap_or(0.0),
            beep_left: v.get("beep_left").and_then(|x| x.as_bool()).unwrap_or(false),
            pps: f("pps").unwrap_or(0.0),
        }
    }
}

/// What each REF plays (None: off).
static SPECS: Mutex<[Option<Spec>; REFS]> = Mutex::new([None, None, None, None]);
static STARTED: std::sync::Once = std::sync::Once::new();

fn specs() -> std::sync::MutexGuard<'static, [Option<Spec>; REFS]> {
    STARTED.call_once(|| {
        let mut s = SPECS.lock().unwrap_or_else(|e| e.into_inner());
        for x in s.iter_mut() { *x = Some(Spec::default()); }
    });
    SPECS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Is REF n set to play (not off)?
pub fn is_on(n: usize) -> bool {
    specs().get(n).is_some_and(Option::is_some)
}

/// REF n on (its setting) or off.
pub fn set(n: usize, spec: Option<Value>) {
    if n < REFS { specs()[n] = spec.as_ref().map(Spec::from_json); }
}

/// One REF's synth: its phases and the sample count from the UTC second (beeps and pulses on the clock).
pub struct Gen { pl: f64, pr: f64, k: u64, spec: Option<Spec> }

impl Default for Gen {
    fn default() -> Gen { Gen::new() }
}

impl Gen {
    pub fn new() -> Gen { Gen { pl: 0.0, pr: 0.0, k: 0, spec: None } }

    /// Fill L / R with REF n's tone (silence while it is off).
    pub fn fill(&mut self, n: usize, l: &mut [f64], r: &mut [f64]) {
        let now = specs()[n].clone();
        if now != self.spec { self.spec = now; }
        let Some(s) = self.spec.as_ref() else {
            l.iter_mut().for_each(|v| *v = 0.0);
            r.iter_mut().for_each(|v| *v = 0.0);
            return;
        };
        if s.beep_hz > 0.0 || s.pps > 0.0 {
            let ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().subsec_nanos();
            let want = u64::from(ns) * 48 / 1_000_000;
            let drift = (want as i64 - (self.k % 48000) as i64).rem_euclid(48000);
            if drift.min(48000 - drift) > 96 { self.k = want; }
        }
        let tau = std::f64::consts::TAU;
        let amp = if s.level_db <= -90.0 { 0.0 } else { 10f64.powf(s.level_db / 20.0) };
        let (sl, sr) = (tau * s.freq / 48000.0, tau * s.freq_r.unwrap_or(s.freq) / 48000.0);
        for i in 0..l.len().min(r.len()) {
            let (mut a, mut b) = if s.freq > 0.0 { (amp * self.pl.sin(), amp * self.pr.sin()) } else { (0.0, 0.0) };
            let t = self.k as f64 / 48000.0;
            if s.pps > 0.0 {
                let sq = if (t * 400.0).fract() < 0.5 { amp } else { -amp };
                a = sq;
                if !s.beep_left { b = sq; }
            }
            let off = if s.pps > 0.0 { (t * s.pps).fract() >= 0.010 * s.pps } else if s.beep_hz > 0.0 { (t * s.beep_hz).fract() >= 0.5 } else { false };
            if off {
                a = 0.0;
                if !s.beep_left { b = 0.0; }
            }
            match s.channel.as_str() {
                "left" => b = 0.0,
                "right" => a = 0.0,
                "invert" => b = -b,
                _ => {}
            }
            l[i] = a;
            r[i] = b;
            self.k += 1;
            self.pl = (self.pl + sl) % tau;
            self.pr = (self.pr + sr) % tau;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_ref_its_own() {
        set(1, Some(json!({"freq": 400, "level_db": -20})));
        set(2, None);
        let (mut l, mut r) = (vec![0.0; 4800], vec![0.0; 4800]);
        let mut g = Gen::new();
        g.fill(2, &mut l, &mut r);
        assert!(l.iter().all(|v| *v == 0.0), "REF 3 off: silence");
        g = Gen::new();
        g.fill(1, &mut l, &mut r);
        let peak = l.iter().fold(0f64, |p, v| p.max(v.abs()));
        assert!((peak - 0.1).abs() < 0.002, "REF 2 at -20 dBFS: {peak}");
        let mut g0 = Gen::new();
        g0.fill(0, &mut l, &mut r);
        let p0 = l.iter().fold(0f64, |p, v| p.max(v.abs()));
        assert!((p0 - 0.1259).abs() < 0.002, "REF 1 untouched by REF 2: {p0}");
    }
}
