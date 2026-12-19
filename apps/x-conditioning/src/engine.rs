// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CONDITIONING engine: applies a POST to the settings, keeps what each function still needs, folds in what the
//! functions say (the poll), and gives the reply. No I/O.
//!
//! Why: lib.rs holds one behind a lock and does the HTTP from worker threads; the tests make their own.
//!
//! What goes where:
//! - FRAME SYNC n → PATCH {cc}/api/v1/channels/{ch}/controls {bypass, gain, pedestal = BLACK, saturation = SAT}.
//!   DELAY is the corrector's CC_READ_OFFSET_GRAINS (at its start: `read_offset_grains`); REFERENCE and HUE are held
//!   in the Tap (the corrector 1.x has no reference input and no hue).
//! - COLOUR CORRECT n → PATCH the same, with {bypass, gain, pedestal, saturation, rgb_clip, clip}.
//! - FRAME RATE → PUT {frc}/api/v1/config {"FRC_MODE": …} (at once), {"FRC_OUTPUT_RATE": …}, {"FRC_DELAY_MS": …}
//!   (at its restart: `restart`).

use crate::model::{self, clean_name, Settings, CC_UNITS, FS_UNITS};
use crate::types::{CcState, ChanLive, CondPost, CondState, FrcLive, FrcState, FsState, Unit};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// One request for a function. Why: the worker sends them; the tests read them.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    /// the unit it is for (its fault goes there)
    pub unit: Unit,
    pub method: &'static str,
    pub url: String,
    pub body: Value,
}

/// What the poll last read from the two functions. Why: the reply shows it; None = the function does not answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    pub cc: Option<(Vec<ChanLive>, String)>,
    pub frc: Option<FrcLive>,
}

/// The engine. Why: one state for the API, the sender and the poll.
#[derive(Clone, Debug)]
pub struct Engine {
    pub s: Settings,
    /// the units with settings not yet sent
    pub dirty: BTreeSet<Unit>,
    /// the FRAME RATE config keys not yet sent
    pub frc_keys: BTreeSet<&'static str>,
    /// the last send's error of each unit: fs, then cc, then frc
    pub faults: Vec<String>,
    /// a restart-only setting was changed and the converter has not restarted since
    pub restart: bool,
    pub live: Live,
}

/// The index of a unit in `faults`.
fn slot(u: Unit) -> usize {
    match u {
        Unit::Fs(i) => i,
        Unit::Cc(i) => FS_UNITS + i,
        Unit::Frc => FS_UNITS + CC_UNITS,
    }
}

impl Engine {
    /// Makes the engine of (loaded) settings; every unit is to be sent once. Why: after a Tap restart the functions
    /// get the console's settings again.
    pub fn new(mut s: Settings) -> Engine {
        s.mend();
        let dirty = (0..FS_UNITS).map(Unit::Fs).chain((0..CC_UNITS).map(Unit::Cc)).collect();
        Engine { s, dirty, frc_keys: ["mode"].into_iter().collect(), faults: vec![String::new(); FS_UNITS + CC_UNITS + 1], restart: false, live: Live::default() }
    }

    /// Applies a parsed POST. Why: one place for every change (the face, IS-12, LOGIC).
    pub fn apply(&mut self, b: &CondPost, unit: Option<Unit>) {
        if let Some(l) = &b.links {
            if let Some(v) = &l.cc {
                self.s.links.cc = v.trim().to_string();
                self.dirty.extend((0..FS_UNITS).map(Unit::Fs).chain((0..CC_UNITS).map(Unit::Cc)));
            }
            if let Some(v) = &l.frc {
                self.s.links.frc = v.trim().to_string();
                self.frc_keys.insert("mode");
            }
            if let Some(v) = &l.simd {
                self.s.links.simd = v.clone();
            }
        }
        if b.resend == Some(true) {
            self.dirty.extend((0..FS_UNITS).map(Unit::Fs).chain((0..CC_UNITS).map(Unit::Cc)));
            self.frc_keys.insert("mode");
        }
        let Some(u) = unit else { return };
        if let Some(name) = &b.name {
            let n = clean_name(name);
            match u {
                Unit::Fs(i) => self.s.fs[i].name = n,
                Unit::Cc(i) => self.s.cc[i].name = n,
                Unit::Frc => self.s.frc.name = n,
            }
        }
        let Some(set) = &b.set else { return };
        match u {
            Unit::Fs(i) => {
                let f = &mut self.s.fs[i];
                for (k, v) in [("delay_ms", set.delay_ms), ("gain", set.gain), ("black", set.black), ("sat", set.sat), ("hue", set.hue)] {
                    if let Some(v) = v {
                        f.set(k, v);
                    }
                }
                if let Some(v) = set.bypass {
                    f.bypass = v;
                }
                if let Some(v) = &set.reference {
                    f.reference = v.clone();
                }
                if let Some(v) = set.cc_channel {
                    f.cc_channel = v;
                }
                self.dirty.insert(u);
            }
            Unit::Cc(i) => {
                let c = &mut self.s.cc[i];
                for (k, v) in [("gain", set.gain), ("pedestal", set.pedestal), ("saturation", set.saturation)] {
                    if let Some(v) = v {
                        c.set(k, v);
                    }
                }
                if let Some(v) = set.bypass {
                    c.bypass = v;
                }
                if let Some(v) = set.gamut_clip {
                    c.gamut_clip = v;
                }
                if let Some(v) = &set.clip {
                    c.clip = v.clone();
                }
                if let Some(v) = set.cc_channel {
                    c.cc_channel = v;
                }
                self.dirty.insert(u);
            }
            Unit::Frc => {
                if let Some(v) = &set.rate {
                    self.s.frc.rate = v.clone();
                    self.frc_keys.insert("rate");
                }
                if let Some(v) = &set.mode {
                    self.s.frc.mode = v.clone();
                    self.frc_keys.insert("mode");
                }
                if let Some(v) = set.delay_ms {
                    self.s.frc.delay_ms = model::clamp(&model::FRC_DELAY, v);
                    self.frc_keys.insert("delay_ms");
                }
            }
        }
    }

    /// Gives the corrector's PATCH body of unit `u`. Why: the whole channel each time, so a lost send is mended by
    /// the next.
    pub fn cc_body(&self, u: Unit) -> Value {
        match u {
            Unit::Fs(i) => {
                let f = &self.s.fs[i];
                json!({"bypass": f.bypass, "gain": f.gain, "pedestal": f.black, "saturation": f.sat})
            }
            Unit::Cc(i) => {
                let c = &self.s.cc[i];
                json!({"bypass": c.bypass, "gain": c.gain, "pedestal": c.pedestal, "saturation": c.saturation, "rgb_clip": c.gamut_clip, "clip": c.clip})
            }
            Unit::Frc => Value::Null,
        }
    }

    /// Takes what is to be sent, the lists emptied. Why: the worker sends them in order.
    pub fn take_sends(&mut self) -> Vec<Request> {
        let mut out = Vec::new();
        for u in std::mem::take(&mut self.dirty) {
            let ch = match u {
                Unit::Fs(i) => self.s.fs[i].cc_channel,
                Unit::Cc(i) => self.s.cc[i].cc_channel,
                Unit::Frc => continue,
            };
            let url = crate::http::join(&self.s.links.cc, &format!("/api/v1/channels/{ch}/controls"));
            out.push(Request { unit: u, method: "PATCH", url, body: self.cc_body(u) });
        }
        let keys = std::mem::take(&mut self.frc_keys);
        if !keys.is_empty() {
            let mut m = Map::new();
            for k in keys {
                let (name, v) = match k {
                    "rate" => ("FRC_OUTPUT_RATE", self.s.frc.rate.clone()),
                    "delay_ms" => ("FRC_DELAY_MS", format!("{}", self.s.frc.delay_ms.round() as i64)),
                    _ => ("FRC_MODE", self.s.frc.mode.clone()),
                };
                m.insert(name.into(), json!(v));
            }
            out.push(Request { unit: Unit::Frc, method: "PUT", url: crate::http::join(&self.s.links.frc, "/api/v1/config"), body: Value::Object(m) });
        }
        out
    }

    /// Notes the result of a send: its fault, and the converter's "restart needed". Why: the face shows both.
    pub fn sent(&mut self, s: &Request, r: &Result<Value, String>) {
        self.faults[slot(s.unit)] = r.as_ref().err().cloned().unwrap_or_default();
        if let (Unit::Frc, Ok(v)) = (s.unit, r) {
            if v["restart_required"].as_bool() == Some(true) {
                self.restart = true;
            }
        }
    }

    /// Folds in a poll. Why: the reply shows each channel's state; a converter that went away and came back has
    /// restarted, so it runs the saved rate and delay (the RESTART lamp goes out).
    pub fn polled(&mut self, live: Live) {
        if self.live.frc.is_none() && live.frc.is_some() {
            self.restart = false;
        }
        if self.live.cc.is_none() && live.cc.is_some() {
            // the corrector (re)started: it forgot nothing (its state.json), but send the console's settings again
            self.dirty.extend((0..FS_UNITS).map(Unit::Fs).chain((0..CC_UNITS).map(Unit::Cc)));
        }
        self.live = live;
    }

    /// Gives the corrector's view of channel `ch`, if it answered.
    fn chan(&self, ch: u32) -> Option<ChanLive> {
        self.live.cc.as_ref()?.0.iter().find(|c| c.channel == ch).cloned()
    }

    /// Gives the GET /api/conditioning reply.
    pub fn reply(&self) -> CondState {
        let fs: Vec<FsState> = self
            .s
            .fs
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let live = self.chan(f.cc_channel);
                let rate = live.as_ref().map(|l| l.rate).unwrap_or(0.0);
                FsState { unit: f.clone(), grains: model::grains(f.delay_ms, rate), live, fault: self.faults[slot(Unit::Fs(i))].clone() }
            })
            .collect();
        let read_offset_grains = fs.iter().map(|f| f.grains).max().unwrap_or(1);
        CondState {
            cc: self.s.cc.iter().enumerate().map(|(i, c)| CcState { unit: c.clone(), live: self.chan(c.cc_channel), fault: self.faults[slot(Unit::Cc(i))].clone() }).collect(),
            fs,
            frc: FrcState { unit: self.s.frc.clone(), live: self.live.frc.clone(), restart: self.restart, fault: self.faults[slot(Unit::Frc)].clone() },
            links: self.s.links.clone(),
            cc_up: self.live.cc.is_some(),
            frc_up: self.live.frc.is_some(),
            simd_running: self.live.cc.as_ref().map(|c| c.1.clone()).unwrap_or_default(),
            read_offset_grains,
        }
    }
}

/// Reads the corrector's GET /api/v1/channels reply (an array of channel views). Why: the poll gives it here.
pub fn chans_of(v: &Value) -> Vec<ChanLive> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let (n, d) = (c["rate_num"].as_f64().unwrap_or(0.0), c["rate_den"].as_f64().unwrap_or(0.0));
            ChanLive {
                channel: c["channel"].as_u64().unwrap_or(0) as u32,
                state: c["state"].as_str().unwrap_or("").into(),
                rate: if d > 0.0 { n / d } else { 0.0 },
                interlaced: c["interlaced"].as_bool().unwrap_or(false),
                clipped_ratio: c["clipped_ratio"].as_f64().unwrap_or(0.0),
            }
        })
        .collect()
}

/// Reads the converter's GET /api/v1/status reply. Why: the poll gives it here.
pub fn frc_of(v: &Value) -> FrcLive {
    let s = |p: &str| v.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
    FrcLive {
        input_state: s("/input/state"),
        input_format: s("/input/format"),
        output_format: s("/output/format"),
        conversion: s("/converter/conversion"),
        mode_effective: s("/converter/mode_effective"),
        deinterlace: s("/converter/deinterlace"),
        delay_ms: v.pointer("/converter/delay_ms").and_then(Value::as_f64).unwrap_or(0.0),
        gpu: s("/converter/gpu"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::parse;

    fn post(e: &mut Engine, v: Value) {
        let (b, u) = parse(&v).unwrap();
        e.apply(&b, u);
    }

    /// At the start every corrector channel and the converter's mode are sent once.
    #[test]
    fn everything_is_sent_once_at_the_start() {
        let mut e = Engine::new(Settings::default());
        let s = e.take_sends();
        assert_eq!(s.len(), FS_UNITS + CC_UNITS + 1);
        assert_eq!(s[0].url, "http://127.0.0.1:8140/api/v1/channels/1/controls");
        assert_eq!(s.last().unwrap().body, json!({"FRC_MODE": "motion"}));
        assert!(e.take_sends().is_empty());
    }

    /// FRAME SYNC's BLACK and SAT go out as the corrector's pedestal and saturation; GAIN is clamped to 50-150.
    #[test]
    fn frame_sync_maps_to_the_corrector() {
        let mut e = Engine::new(Settings::default());
        e.take_sends();
        post(&mut e, json!({"unit": "fs2", "set": {"black": 4, "sat": 90, "gain": 400, "hue": 10, "reference": "input"}}));
        let s = e.take_sends();
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].method, "PATCH");
        assert!(s[0].url.ends_with("/channels/2/controls"));
        assert_eq!(s[0].body, json!({"bypass": false, "gain": 150.0, "pedestal": 4.0, "saturation": 90.0}));
        assert_eq!(e.s.fs[1].reference, "input");
    }

    /// FRAME RATE: the rate and delay are config keys that ask for a restart; the lamp goes out when it came back.
    #[test]
    fn frame_rate_config_and_restart() {
        let mut e = Engine::new(Settings::default());
        e.take_sends();
        post(&mut e, json!({"unit": "frc", "set": {"rate": "59.94", "delay_ms": 80}}));
        let s = e.take_sends();
        assert_eq!(s[0].body, json!({"FRC_OUTPUT_RATE": "59.94", "FRC_DELAY_MS": "80"}));
        e.sent(&s[0], &Ok(json!({"ok": true, "restart_required": true})));
        assert!(e.reply().frc.restart);
        e.polled(Live { cc: None, frc: Some(FrcLive::default()) });
        assert!(!e.reply().frc.restart);
    }

    /// A unit refuses another unit's controls, and the lists are checked.
    #[test]
    fn bad_bodies_are_refused() {
        for v in [json!({"unit": "frc", "set": {"gain": 1}}), json!({"unit": "cc1", "set": {"hue": 1}}), json!({"unit": "fs3", "set": {}}), json!({"set": {"gain": 1}}), json!({"unit": "fs1", "set": {"reference": "gps"}}), json!({"links": {"simd": "sse"}})] {
            assert!(parse(&v).is_err(), "{v}");
        }
    }

    /// The poll's replies are read as the functions document them; FRAME SYNC's grains use the channel's rate.
    #[test]
    fn poll_replies_are_read() {
        let mut e = Engine::new(Settings::default());
        let chans = chans_of(&json!([{"channel": 1, "state": "running", "rate_num": 60000, "rate_den": 1001, "interlaced": false, "clipped_ratio": 0.01}]));
        let frc = frc_of(&json!({"input": {"state": "ok", "format": "1080i59.94"}, "converter": {"deinterlace": "motion_adaptive", "delay_ms": 100, "mode_effective": "motion"}, "output": {"format": "1920x1080p50"}}));
        e.polled(Live { cc: Some((chans, "avx2".into())), frc: Some(frc) });
        post(&mut e, json!({"unit": "fs1", "set": {"delay_ms": 33}}));
        let r = e.reply();
        assert_eq!(r.fs[0].grains, 2);
        assert_eq!(r.read_offset_grains, 2);
        assert_eq!(r.simd_running, "avx2");
        assert_eq!(r.frc.live.as_ref().unwrap().deinterlace, "motion_adaptive");
        assert!(r.fs[1].live.is_none());
    }
}
