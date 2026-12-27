// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CONDITIONING engine: applies a POST to the settings, keeps what each function still needs, folds in what the
//! functions say (the poll), and gives the reply. No I/O.
//!
//! Why: lib.rs holds one behind a lock and does the HTTP (HyperText Transfer Protocol) from worker threads; the tests make their own.
//!
//! What goes where:
//! - FRAME SYNC n → PATCH {cc}/api/v1/channels/{ch}/controls {bypass, gain, pedestal = BLACK, saturation = SAT}.
//!   DELAY is the corrector's CC_READ_OFFSET_GRAINS (at its start: `read_offset_grains`); REFERENCE and HUE are held
//!   in the Tap (the corrector 1.x has no reference input and no hue).
//! - COLOUR CORRECT n → PATCH the same, with {bypass, gain, pedestal, saturation, rgb_clip, clip}.
//! - FRAME RATE → PUT {frc}/api/v1/config {"FRC_MODE": …} (at once), {"FRC_OUTPUT_RATE": …}, {"FRC_DELAY_MS": …}
//!   (at its restart: `restart`).
//!
//! What waits for a start is restarted by APPLY (apply.rs).

use crate::apply::Job;
use crate::model::{self, clean_name, Settings, CC_UNITS, FRAME_SYNC_UNITS};
use crate::types::{CcState, ChannelLive, ConditioningPost, ConditioningState, FrameRateConverterLive, FrameRateConverterState, FrameSyncState, Unit};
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
    pub cc: Option<(Vec<ChannelLive>, String)>,
    pub frame_rate_converter: Option<FrameRateConverterLive>,
    /// what the corrector was started with: (CC_READ_OFFSET_GRAINS, CC_SIMD), from its GET /api/v1/config
    pub corrector_start: Option<(u32, String)>,
}

/// The engine. Why: one state for the API (Application Programming Interface), the sender and the poll.
#[derive(Clone, Debug)]
pub struct Engine {
    pub settings: Settings,
    /// the units with settings not yet sent
    pub dirty: BTreeSet<Unit>,
    /// the FRAME RATE configuration keys not yet sent
    pub frame_rate_converter_keys: BTreeSet<&'static str>,
    /// the last send's error of each unit: file, then cc, then frame
    pub faults: Vec<String>,
    /// a restart-only setting was changed and the converter has not restarted since
    pub restart: bool,
    pub live: Live,
    /// an APPLY is running
    pub applying: bool,
    /// the last APPLY's error ("" = none)
    pub apply_fault: String,
}

/// The index of a unit in `faults`.
fn slot(unit: Unit) -> usize {
    match unit {
        Unit::FrameSync(index) => index,
        Unit::Cc(index) => FRAME_SYNC_UNITS + index,
        Unit::FrameRateConverter => FRAME_SYNC_UNITS + CC_UNITS,
    }
}

impl Engine {
    /// Makes the engine of (loaded) settings; every unit is to be sent once. Why: after a Tap restart the functions
    /// get the console's settings again.
    pub fn new(mut settings: Settings) -> Engine {
        settings.mend();
        let dirty = (0..FRAME_SYNC_UNITS).map(Unit::FrameSync).chain((0..CC_UNITS).map(Unit::Cc)).collect();
        Engine { settings, dirty, frame_rate_converter_keys: ["mode"].into_iter().collect(), faults: vec![String::new(); FRAME_SYNC_UNITS + CC_UNITS + 1], restart: false, live: Live::default(), applying: false, apply_fault: String::new() }
    }

    /// Applies a parsed POST. Why: one place for every change (the face, IS-12, LOGIC).
    pub fn apply(&mut self, body: &ConditioningPost, unit: Option<Unit>) {
        if let Some(links_set) = &body.links {
            if let Some(value) = &links_set.cc {
                self.settings.links.cc = value.trim().to_string();
                self.dirty.extend((0..FRAME_SYNC_UNITS).map(Unit::FrameSync).chain((0..CC_UNITS).map(Unit::Cc)));
            }
            if let Some(value) = &links_set.frame_rate_converter {
                self.settings.links.frame_rate_converter = value.trim().to_string();
                self.frame_rate_converter_keys.insert("mode");
            }
            if let Some(value) = &links_set.simd {
                self.settings.links.simd = value.clone();
            }
        }
        if body.resend == Some(true) {
            self.dirty.extend((0..FRAME_SYNC_UNITS).map(Unit::FrameSync).chain((0..CC_UNITS).map(Unit::Cc)));
            self.frame_rate_converter_keys.insert("mode");
        }
        let Some(picked_unit) = unit else { return };
        if let Some(name) = &body.name {
            let cleaned = clean_name(name);
            match picked_unit {
                Unit::FrameSync(index) => self.settings.frame_syncs[index].name = cleaned,
                Unit::Cc(index) => self.settings.cc[index].name = cleaned,
                Unit::FrameRateConverter => self.settings.frame_rate_converter.name = cleaned,
            }
        }
        let Some(set) = &body.set else { return };
        match picked_unit {
            Unit::FrameSync(index) => {
                let frame_sync = &mut self.settings.frame_syncs[index];
                for (key, value) in [("delay_ms", set.delay_milliseconds), ("gain", set.gain), ("black", set.black), ("sat", set.sat), ("hue", set.hue)] {
                    if let Some(value) = value {
                        frame_sync.set(key, value);
                    }
                }
                if let Some(value) = set.bypass {
                    frame_sync.bypass = value;
                }
                if let Some(value) = &set.reference {
                    frame_sync.reference = value.clone();
                }
                if let Some(value) = set.cc_channel {
                    frame_sync.cc_channel = value;
                }
                self.dirty.insert(picked_unit);
            }
            Unit::Cc(index) => {
                let colour_correct = &mut self.settings.cc[index];
                for (key, value) in [("gain", set.gain), ("pedestal", set.pedestal), ("saturation", set.saturation)] {
                    if let Some(value) = value {
                        colour_correct.set(key, value);
                    }
                }
                if let Some(value) = set.bypass {
                    colour_correct.bypass = value;
                }
                if let Some(value) = set.gamut_clip {
                    colour_correct.gamut_clip = value;
                }
                if let Some(value) = &set.clip {
                    colour_correct.clip = value.clone();
                }
                if let Some(value) = set.cc_channel {
                    colour_correct.cc_channel = value;
                }
                self.dirty.insert(picked_unit);
            }
            Unit::FrameRateConverter => {
                if let Some(value) = &set.rate {
                    self.settings.frame_rate_converter.rate = value.clone();
                    self.frame_rate_converter_keys.insert("rate");
                }
                if let Some(value) = &set.mode {
                    self.settings.frame_rate_converter.mode = value.clone();
                    self.frame_rate_converter_keys.insert("mode");
                }
                if let Some(value) = set.delay_milliseconds {
                    self.settings.frame_rate_converter.delay_milliseconds = model::clamp(&model::FRAME_RATE_CONVERTER_DELAY, value);
                    self.frame_rate_converter_keys.insert("delay_ms");
                }
            }
        }
    }

    /// Gives the corrector's PATCH body of unit `unit`. Why: the whole channel each time, so a lost send is mended by
    /// the next.
    pub fn cc_body(&self, unit: Unit) -> Value {
        match unit {
            Unit::FrameSync(index) => {
                let frame_sync = &self.settings.frame_syncs[index];
                json!({"bypass": frame_sync.bypass, "gain": frame_sync.gain, "pedestal": frame_sync.black, "saturation": frame_sync.sat})
            }
            Unit::Cc(index) => {
                let colour_correct = &self.settings.cc[index];
                json!({"bypass": colour_correct.bypass, "gain": colour_correct.gain, "pedestal": colour_correct.pedestal, "saturation": colour_correct.saturation, "rgb_clip": colour_correct.gamut_clip, "clip": colour_correct.clip})
            }
            Unit::FrameRateConverter => Value::Null,
        }
    }

    /// Takes what is to be sent, the lists emptied. Why: the worker sends them in order.
    pub fn take_sends(&mut self) -> Vec<Request> {
        let mut requests = Vec::new();
        for unit in std::mem::take(&mut self.dirty) {
            let channel = match unit {
                Unit::FrameSync(index) => self.settings.frame_syncs[index].cc_channel,
                Unit::Cc(index) => self.settings.cc[index].cc_channel,
                Unit::FrameRateConverter => continue,
            };
            let url = crate::http::join(&self.settings.links.cc, &format!("/api/v1/channels/{channel}/controls"));
            requests.push(Request { unit, method: "PATCH", url, body: self.cc_body(unit) });
        }
        let keys = std::mem::take(&mut self.frame_rate_converter_keys);
        if !keys.is_empty() {
            let mut configuration = Map::new();
            for key in keys {
                let (name, value) = match key {
                    "rate" => ("FRC_OUTPUT_RATE", self.settings.frame_rate_converter.rate.clone()),
                    "delay_ms" => ("FRC_DELAY_MS", format!("{}", self.settings.frame_rate_converter.delay_milliseconds.round() as i64)),
                    _ => ("FRC_MODE", self.settings.frame_rate_converter.mode.clone()),
                };
                configuration.insert(name.into(), json!(value));
            }
            requests.push(Request { unit: Unit::FrameRateConverter, method: "PUT", url: crate::http::join(&self.settings.links.frame_rate_converter, "/api/v1/config"), body: Value::Object(configuration) });
        }
        requests
    }

    /// Notes the result of a send: its fault, and the converter's "restart needed". Why: the face shows both.
    pub fn sent(&mut self, request: &Request, result: &Result<Value, String>) {
        self.faults[slot(request.unit)] = result.as_ref().err().cloned().unwrap_or_default();
        if let (Unit::FrameRateConverter, Ok(answer)) = (request.unit, result) {
            if answer["restart_required"].as_bool() == Some(true) {
                self.restart = true;
            }
        }
    }

    /// CC_READ_OFFSET_GRAINS wanted: the most of the FRAME SYNCs' grains, at their channels' rates.
    fn read_offset_grains(&self) -> u32 {
        self.settings.frame_syncs.iter().map(|frame_sync| model::grains(frame_sync.delay_milliseconds, self.channel_live(frame_sync.cc_channel).map_or(0.0, |channel_live| channel_live.rate))).max().unwrap_or(1)
    }

    /// Whether the running corrector was started with another read offset or SIMD (Single Instruction Multiple Data)
    /// code than the console asks for. False while it does not say.
    fn corrector_restart(&self) -> bool {
        self.live.corrector_start.as_ref().is_some_and(|(grains, simd)| *grains != self.read_offset_grains() || *simd != self.settings.links.simd)
    }

    /// Gives the restarts APPLY must run and marks it running. Err when nothing waits or one is running already.
    pub fn start_apply(&mut self) -> Result<Vec<Job>, String> {
        if self.applying {
            return Err("APPLY is running".into());
        }
        let mut jobs = Vec::new();
        if self.corrector_restart() {
            jobs.push(Job { function: "color-corrector", environment: vec![("CC_READ_OFFSET_GRAINS", self.read_offset_grains().to_string()), ("CC_SIMD", self.settings.links.simd.clone())] });
        }
        if self.restart {
            jobs.push(Job { function: "frame-rate-converter", environment: Vec::new() });
        }
        if jobs.is_empty() {
            return Err("nothing waits for a restart".into());
        }
        self.applying = true;
        self.apply_fault.clear();
        Ok(jobs)
    }

    /// Notes the end of one restart: what it restarted no longer waits, or its error is kept.
    pub fn applied(&mut self, job: &Job, result: Result<(), String>) {
        match result {
            Ok(()) if job.function == "frame-rate-converter" => self.restart = false,
            // the next poll reads what the corrector started with
            Ok(()) => self.live.corrector_start = None,
            Err(error) => self.apply_fault = error,
        }
    }

    /// Folds in a poll. Why: the reply shows each channel's state; a converter that went away and came back has
    /// restarted, so it runs the saved rate and delay (the RESTART lamp goes out).
    pub fn polled(&mut self, live: Live) {
        if self.live.frame_rate_converter.is_none() && live.frame_rate_converter.is_some() {
            self.restart = false;
        }
        if self.live.cc.is_none() && live.cc.is_some() {
            // the corrector (re)started: it forgot nothing (its state.json), but send the console's settings again
            self.dirty.extend((0..FRAME_SYNC_UNITS).map(Unit::FrameSync).chain((0..CC_UNITS).map(Unit::Cc)));
        }
        self.live = live;
    }

    /// Gives the corrector's view of channel `channel`, if it answered.
    fn channel_live(&self, channel: u32) -> Option<ChannelLive> {
        self.live.cc.as_ref()?.0.iter().find(|channel_live| channel_live.channel == channel).cloned()
    }

    /// Gives the GET /api/conditioning reply.
    pub fn reply(&self) -> ConditioningState {
        let frame_syncs: Vec<FrameSyncState> = self
            .settings
            .frame_syncs
            .iter()
            .enumerate()
            .map(|(index, frame_sync)| {
                let live = self.channel_live(frame_sync.cc_channel);
                let rate = live.as_ref().map(|channel_live| channel_live.rate).unwrap_or(0.0);
                FrameSyncState { unit: frame_sync.clone(), grains: model::grains(frame_sync.delay_milliseconds, rate), live, fault: self.faults[slot(Unit::FrameSync(index))].clone() }
            })
            .collect();
        ConditioningState {
            cc: self.settings.cc.iter().enumerate().map(|(index, colour_correct)| CcState { unit: colour_correct.clone(), live: self.channel_live(colour_correct.cc_channel), fault: self.faults[slot(Unit::Cc(index))].clone() }).collect(),
            frame_syncs,
            frame_rate_converter: FrameRateConverterState { unit: self.settings.frame_rate_converter.clone(), live: self.live.frame_rate_converter.clone(), restart: self.restart, alignment_milliseconds: crate::conversion::alignment_milliseconds(self.live.frame_rate_converter.as_ref()), fault: self.faults[slot(Unit::FrameRateConverter)].clone() },
            links: self.settings.links.clone(),
            cc_up: self.live.cc.is_some(),
            frame_rate_converter_up: self.live.frame_rate_converter.is_some(),
            simd_running: self.live.cc.as_ref().map(|colour_correct| colour_correct.1.clone()).unwrap_or_default(),
            read_offset_grains: self.read_offset_grains(),
            cc_restart: self.corrector_restart(),
            applying: self.applying,
            apply_fault: self.apply_fault.clone(),
            apply_available: crate::apply::program().is_some(),
        }
    }
}

/// Reads the corrector's GET /api/v1/channels reply (an array of channel views). Why: the poll gives it here.
pub fn channels_of(answer: &Value) -> Vec<ChannelLive> {
    answer.as_array()
        .into_iter()
        .flatten()
        .map(|channel_entry| {
            let (numerator, denominator) = (channel_entry["rate_num"].as_f64().unwrap_or(0.0), channel_entry["rate_den"].as_f64().unwrap_or(0.0));
            ChannelLive {
                channel: channel_entry["channel"].as_u64().unwrap_or(0) as u32,
                state: channel_entry["state"].as_str().unwrap_or("").into(),
                rate: if denominator > 0.0 { numerator / denominator } else { 0.0 },
                interlaced: channel_entry["interlaced"].as_bool().unwrap_or(false),
                clipped_ratio: channel_entry["clipped_ratio"].as_f64().unwrap_or(0.0),
            }
        })
        .collect()
}

/// Reads what the corrector was started with from its GET /api/v1/config reply ({settings: [{key, value}]}).
pub fn corrector_start_of(answer: &Value) -> Option<(u32, String)> {
    let value_of = |key: &str| answer["settings"].as_array()?.iter().find(|setting| setting["key"] == key)?["value"].as_str().map(str::to_string);
    Some((value_of("CC_READ_OFFSET_GRAINS")?.parse().ok()?, value_of("CC_SIMD")?))
}

/// Reads the converter's GET /api/v1/status reply. Why: the poll gives it here.
pub fn frame_rate_converter_of(answer: &Value) -> FrameRateConverterLive {
    let text_at = |pointer: &str| answer.pointer(pointer).and_then(Value::as_str).unwrap_or("").to_string();
    FrameRateConverterLive {
        input_state: text_at("/input/state"),
        input_format: text_at("/input/format"),
        output_format: text_at("/output/format"),
        conversion: text_at("/converter/conversion"),
        mode_effective: text_at("/converter/mode_effective"),
        deinterlace: text_at("/converter/deinterlace"),
        delay_milliseconds: answer.pointer("/converter/delay_ms").and_then(Value::as_f64).unwrap_or(0.0),
        gpu: text_at("/converter/gpu"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::parse;

    fn post(engine: &mut Engine, body_value: Value) {
        let (body, unit) = parse(&body_value).unwrap();
        engine.apply(&body, unit);
    }

    /// At the start every corrector channel and the converter's mode are sent once.
    #[test]
    fn everything_is_sent_once_at_the_start() {
        let mut engine = Engine::new(Settings::default());
        let requests = engine.take_sends();
        assert_eq!(requests.len(), FRAME_SYNC_UNITS + CC_UNITS + 1);
        assert_eq!(requests[0].url, "http://127.0.0.1:8140/api/v1/channels/1/controls");
        assert_eq!(requests.last().unwrap().body, json!({"FRC_MODE": "motion"}));
        assert!(engine.take_sends().is_empty());
    }

    /// FRAME SYNC's BLACK and SAT go out as the corrector's pedestal and saturation; GAIN is clamped to 50-150.
    #[test]
    fn frame_sync_maps_to_the_corrector() {
        let mut engine = Engine::new(Settings::default());
        engine.take_sends();
        post(&mut engine, json!({"unit": "fs2", "set": {"black": 4, "sat": 90, "gain": 400, "hue": 10, "reference": "input"}}));
        let requests = engine.take_sends();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "PATCH");
        assert!(requests[0].url.ends_with("/channels/2/controls"));
        assert_eq!(requests[0].body, json!({"bypass": false, "gain": 150.0, "pedestal": 4.0, "saturation": 90.0}));
        assert_eq!(engine.settings.frame_syncs[1].reference, "input");
    }

    /// FRAME RATE: the rate and delay are configuration keys that ask for a restart; the lamp goes out when it came back.
    #[test]
    fn frame_rate_configuration_and_restart() {
        let mut engine = Engine::new(Settings::default());
        engine.take_sends();
        post(&mut engine, json!({"unit": "frc", "set": {"rate": "59.94", "delay_ms": 80}}));
        let requests = engine.take_sends();
        assert_eq!(requests[0].body, json!({"FRC_OUTPUT_RATE": "59.94", "FRC_DELAY_MS": "80"}));
        engine.sent(&requests[0], &Ok(json!({"ok": true, "restart_required": true})));
        assert!(engine.reply().frame_rate_converter.restart);
        engine.polled(Live { frame_rate_converter: Some(FrameRateConverterLive::default()), ..Live::default() });
        assert!(!engine.reply().frame_rate_converter.restart);
    }

    /// APPLY restarts only what waits: the corrector when it was started with another read offset or SIMD code, the
    /// converter after a restart-only change; a failure is kept and the setting still waits.
    #[test]
    fn apply_restarts_what_waits() {
        let mut engine = Engine::new(Settings::default());
        engine.take_sends();
        let start = corrector_start_of(&json!({"settings": [{"key": "CC_READ_OFFSET_GRAINS", "value": "1"}, {"key": "CC_SIMD", "value": "auto"}]})).unwrap();
        engine.polled(Live { cc: Some((Vec::new(), "avx2".into())), corrector_start: Some(start), ..Live::default() });
        assert!(!engine.reply().cc_restart);
        assert!(engine.start_apply().unwrap_err().contains("nothing waits"));
        post(&mut engine, json!({"unit": "fs1", "set": {"delay_ms": 100}}));
        assert!(engine.reply().cc_restart);
        let jobs = engine.start_apply().unwrap();
        assert_eq!(jobs, [Job { function: "color-corrector", environment: vec![("CC_READ_OFFSET_GRAINS", "5".into()), ("CC_SIMD", "auto".into())] }]);
        assert!(engine.start_apply().unwrap_err().contains("running"));
        engine.applied(&jobs[0], Err("APPLY color-corrector: no docker".into()));
        engine.applying = false;
        assert!(engine.reply().cc_restart && engine.reply().apply_fault.contains("no docker"));
        engine.restart = true;
        let jobs = engine.start_apply().unwrap();
        assert_eq!(jobs.len(), 2);
        for job in &jobs {
            engine.applied(job, Ok(()));
        }
        assert!(!engine.restart && !engine.reply().cc_restart && engine.reply().apply_fault.is_empty());
    }

    /// A unit refuses another unit's controls, and the lists are checked.
    #[test]
    fn bad_bodies_are_refused() {
        for body_value in [json!({"unit": "frc", "set": {"gain": 1}}), json!({"unit": "cc1", "set": {"hue": 1}}), json!({"unit": "fs3", "set": {}}), json!({"set": {"gain": 1}}), json!({"unit": "fs1", "set": {"reference": "gps"}}), json!({"links": {"simd": "sse"}})] {
            assert!(parse(&body_value).is_err(), "{body_value}");
        }
    }

    /// The poll's replies are read as the functions document them; FRAME SYNC's grains use the channel's rate.
    #[test]
    fn poll_replies_are_read() {
        let mut engine = Engine::new(Settings::default());
        let channels = channels_of(&json!([{"channel": 1, "state": "running", "rate_num": 60000, "rate_den": 1001, "interlaced": false, "clipped_ratio": 0.01}]));
        let frame_rate_converter = frame_rate_converter_of(&json!({"input": {"state": "no_signal", "format": "1080i59.94"}, "converter": {"deinterlace": "motion_adaptive", "delay_ms": 100, "mode_effective": "motion"}, "output": {"format": "1920x1080p50"}}));
        engine.polled(Live { cc: Some((channels, "avx2".into())), frame_rate_converter: Some(frame_rate_converter), ..Live::default() });
        post(&mut engine, json!({"unit": "fs1", "set": {"delay_ms": 33}}));
        let reply_value = engine.reply();
        assert_eq!(reply_value.frame_syncs[0].grains, 2);
        assert_eq!(reply_value.read_offset_grains, 2);
        assert_eq!(reply_value.simd_running, "avx2");
        assert_eq!(reply_value.frame_rate_converter.live.as_ref().unwrap().deinterlace, "motion_adaptive");
        assert!(reply_value.frame_syncs[1].live.is_none());
        assert_eq!(reply_value.frame_rate_converter.alignment_milliseconds, 0.0);
        let running = frame_rate_converter_of(&json!({"input": {"state": "running"}, "converter": {"delay_ms": 100}}));
        engine.polled(Live { frame_rate_converter: Some(running), ..Live::default() });
        assert_eq!(engine.reply().frame_rate_converter.alignment_milliseconds, 100.0);
    }
}
