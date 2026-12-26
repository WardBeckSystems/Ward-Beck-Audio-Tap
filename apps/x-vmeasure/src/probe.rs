// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The X777 VIDEO SIGNAL PROBE (XTM (Ward-Beck XTM console) #285): BLACK, FREEZE and LOSS of the picture the X775
//! meters, each an alarm after its hold time, and one list of the video and audio alarms.
//!
//! Where each condition comes from:
//! - BLACK: the average luma of the meter's mxl-scopes, below BLACK LEVEL.
//! - FREEZE: the `freeze` alarm of the multiviewer (/api/mv) on the tile input that carries the same flow.
//! - LOSS: the scope says the flow does not advance (holding, `no_signal`, waiting), or the multiviewer says `no_signal`.
//! - AUDIO: the alarms of the M458S Signal Presence (/api/signal-presence), for the one list.
//!
//! Encoding artefacts are not scored here: that needs an outside analyser, not yet chosen (XTM #285).
//!
//! Why a separate file: the alarm rules are one job with no input or output, so they are tested on their own.

use serde_json::{json, Value};

/// The range of BLACK LEVEL, % of luma, and of the hold and return times, seconds. Why: the face's rings.
pub const BLACK_PERCENT: (f64, f64) = (1.0, 20.0);
pub const SECONDS: (f64, f64) = (0.0, 60.0);

/// The conditions, in the order of the lamps.
pub const CONDITIONS: [&str; 3] = ["black", "freeze", "loss"];
const BLACK: usize = 0;
const FREEZE: usize = 1;
const LOSS: usize = 2;

/// The knobs of the probe.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// a picture with a lower average luma, %, is black
    pub black_percent: f64,
    /// a condition must hold this long before its alarm, seconds; in the order of `CONDITIONS`
    pub hold_seconds: [f64; 3],
    /// a condition must be clear this long before its alarm clears, seconds
    pub return_seconds: f64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { black_percent: 3.0, hold_seconds: [2.0, 2.0, 1.0], return_seconds: 2.0 }
    }
}

/// The alarm of one condition.
#[derive(Clone, Debug, Default)]
pub struct Latch {
    pub alarm: bool,
    /// what the last read said; None: nothing could tell
    pub input: Option<bool>,
    /// when the input started to differ from the alarm
    since: Option<f64>,
}

impl Latch {
    /// Takes one read at `time` (seconds). Why: raise after the hold time, clear after the return time; a read that
    /// cannot tell keeps the alarm as it is, so that a blind probe never clears one.
    pub fn step(&mut self, input: Option<bool>, time: f64, hold_seconds: f64, return_seconds: f64) {
        self.input = input;
        match input {
            Some(present) if present != self.alarm => {
                let since = *self.since.get_or_insert(time);
                if time - since >= if present { hold_seconds } else { return_seconds } {
                    self.alarm = present;
                    self.since = None;
                }
            }
            _ => self.since = None,
        }
    }
}

/// What the multiviewer says of the probed flow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    pub freeze: bool,
    pub no_signal: bool,
}

/// What one read knows of the picture.
#[derive(Clone, Copy, Debug)]
pub struct Evidence<'a> {
    /// the meter's scope answers
    pub online: bool,
    /// its input state
    pub state: &'a str,
    /// its average luma, %
    pub luma: Option<f64>,
    /// None: no multiviewer carries the flow
    pub multiviewer: Option<Seen>,
}

/// Gives the three inputs of `evidence`, in the order of `CONDITIONS`; None where nothing can tell.
pub fn inputs(evidence: &Evidence, black_percent: f64) -> [Option<bool>; 3] {
    let state = if evidence.online { evidence.state } else { "offline" };
    let black = match state {
        "running" => evidence.luma.map(|luma| luma < black_percent),
        // no picture is loss, not black
        "no_signal" | "waiting" => Some(false),
        _ => None,
    };
    let scope_loss = match state {
        "holding" | "no_signal" | "waiting" => Some(true),
        "running" => Some(false),
        _ => None,
    };
    let multiviewer_loss = evidence.multiviewer.map(|seen| seen.no_signal);
    let loss = match (scope_loss, multiviewer_loss) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (None, None) => None,
        _ => Some(false),
    };
    [black, evidence.multiviewer.map(|seen| seen.freeze), loss]
}

/// The probe: the latches, the flow they guard, and what the last slow read found.
#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub settings: Settings,
    pub latches: [Latch; 3],
    /// the flow that the meter's scope was last routed to; kept while the scope does not answer
    pub flow_id: String,
    pub multiviewer: Option<Seen>,
    /// the audio alarms of the last read
    pub audio: Vec<Alarm>,
}

/// One line of the alarm list.
#[derive(Clone, Debug, PartialEq)]
pub struct Alarm {
    pub medium: &'static str,
    pub source: String,
    pub condition: &'static str,
}

impl Probe {
    /// Starts the alarms again (a new source, or unrouted). Why: an alarm belongs to the flow that raised it.
    pub fn reset(&mut self, flow_id: &str) {
        self.latches = Default::default();
        self.multiviewer = None;
        self.flow_id = flow_id.to_string();
    }

    /// Takes one read at `time` (seconds). `flow_id`: the flow that the scope says it is routed to ("" not known).
    pub fn step(&mut self, evidence: Evidence, flow_id: &str, time: f64) {
        if evidence.online && evidence.state == "not_routed" {
            self.reset("");
            return;
        }
        if !flow_id.is_empty() && flow_id != self.flow_id {
            self.reset(flow_id);
        }
        // nothing routed yet: nothing to guard
        if self.flow_id.is_empty() {
            return;
        }
        let evidence = Evidence { multiviewer: self.multiviewer, ..evidence };
        let inputs = inputs(&evidence, self.settings.black_percent);
        for ((latch, input), hold_seconds) in self.latches.iter_mut().zip(inputs).zip(self.settings.hold_seconds) {
            latch.step(input, time, hold_seconds, self.settings.return_seconds);
        }
    }

    /// Gives the one list: the video alarms of the probe, then the audio alarms. `source_label`: the probed flow's name.
    pub fn alarms(&self, source_label: &str) -> Vec<Alarm> {
        [BLACK, FREEZE, LOSS].into_iter()
            .filter(|&condition| self.latches[condition].alarm)
            .map(|condition| Alarm { medium: "video", source: source_label.to_string(), condition: CONDITIONS[condition] })
            .chain(self.audio.iter().cloned())
            .collect()
    }

    /// Gives the `probe` part of GET /api/vmeasure.
    pub fn status(&self, model: &str, source_label: &str) -> Value {
        let alarms = self.alarms(source_label);
        let condition = |number: usize| json!({"alarm": self.latches[number].alarm, "input": self.latches[number].input, "hold_seconds": self.settings.hold_seconds[number]});
        json!({
            "model": model, "source": self.flow_id, "source_label": source_label,
            "black_percent": self.settings.black_percent, "return_seconds": self.settings.return_seconds,
            "multiviewer": self.multiviewer.is_some(),
            "black": condition(BLACK), "freeze": condition(FREEZE), "loss": condition(LOSS),
            "alarm_count": alarms.len(),
            "alarm_list": alarms.iter().map(|alarm| format!("{} {}", alarm.source, alarm.condition.to_uppercase().replace('_', " "))).collect::<Vec<_>>().join(", "),
            "alarms": alarms.iter().map(|alarm| json!({"medium": alarm.medium, "source": alarm.source, "condition": alarm.condition})).collect::<Vec<_>>(),
        })
    }
}

/// Gives what the multiviewer (GET /api/mv) says of `flow_id`; None when it does not answer or no input carries it.
pub fn multiviewer_seen(reply: &Value, flow_id: &str) -> Option<Seen> {
    if reply["ok"].as_bool() != Some(true) || flow_id.is_empty() {
        return None;
    }
    let tile = reply["tiles"].as_array()?.iter().find(|tile| tile["video"]["flow_id"].as_str() == Some(flow_id))?;
    let raised = tile["alarms"].as_array()?;
    let has = |name: &str| raised.iter().any(|alarm| alarm.as_str() == Some(name));
    Some(Seen { freeze: has("freeze"), no_signal: has("no_signal") })
}

/// Gives the audio alarms of the Signal Presence (GET /api/signal-presence). Why: one list for video and audio.
pub fn audio_alarms(reply: &Value) -> Vec<Alarm> {
    const AUDIO: [&str; 5] = ["dead_air", "dead_channel", "clip", "phase", "loudness"];
    let mut alarms = Vec::new();
    for detector in reply["detectors"].as_array().into_iter().flatten() {
        let source = ["label", "flow_label", "flow"].iter()
            .find_map(|key| detector[*key].as_str().filter(|text| !text.is_empty()))
            .map_or_else(|| format!("M458S {}", detector["n"]), String::from);
        for condition in AUDIO {
            if detector[condition].as_bool() == Some(true) {
                alarms.push(Alarm { medium: "audio", source: source.clone(), condition });
            }
        }
    }
    alarms
}
