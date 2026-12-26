// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The typed GET /api/conditioning reply and POST body (XTM.WBSps.ca#22).
//!
//! Why: the face's types come from these structs (schema/conditioning.schema.json and conditioning-post.schema.json),
//! so a field renamed here fails the face's type check.

use crate::model::{self, ColourCorrect, FrameRate, FrameSync, Links};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What the corrector says about one of its channels (GET /api/v1/channels).
#[derive(Serialize, JsonSchema, Clone, Debug, Default, PartialEq)]
pub struct ChannelLive {
    pub channel: u32,
    /// running | whole_grain | holding | no_signal | unsupported | waiting
    pub state: String,
    /// frames a second of its input (rate_num / rate_den), 0 when not known
    pub rate: f64,
    pub interlaced: bool,
    /// the share of samples clipped (0 … 1)
    pub clipped_ratio: f64,
}

/// What the converter says (GET /api/v1/status).
#[derive(Serialize, JsonSchema, Clone, Debug, Default, PartialEq)]
pub struct FrameRateConverterLive {
    /// input.state
    pub input_state: String,
    /// input.format, e.g. 1080i59.94
    pub input_format: String,
    /// output.format, e.g. 1920x1080p50
    pub output_format: String,
    /// converter.conversion, e.g. 1080i59.94 → 1080p50
    pub conversion: String,
    /// converter.mode_effective (blend without a GPU (Graphics Processing Unit))
    pub mode_effective: String,
    /// converter.deinterlace: motion_adaptive, line_average or "" (progressive input)
    pub deinterlace: String,
    /// converter.delay_ms: the delay D that runs
    #[serde(rename = "delay_ms")]
    pub delay_milliseconds: f64,
    /// converter.gpu ("" = none)
    pub gpu: String,
}

/// One FRAME SYNC in the reply.
#[derive(Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct FrameSyncState {
    pub unit: FrameSync,
    /// DELAY as the corrector's whole-grain read offset at its input's rate
    pub grains: u32,
    /// its channel as the corrector says it (none when the corrector does not answer)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<ChannelLive>,
    /// the last send's error ("" = none)
    pub fault: String,
}

/// One COLOUR CORRECT in the reply.
#[derive(Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct CcState {
    pub unit: ColourCorrect,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<ChannelLive>,
    pub fault: String,
}

/// The FRAME RATE in the reply.
#[derive(Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct FrameRateConverterState {
    pub unit: FrameRate,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<FrameRateConverterLive>,
    /// a setting changed that the converter takes only at its restart (FRC_OUTPUT_RATE, FRC_DELAY_MS)
    pub restart: bool,
    /// the audio delay that matches the picture: the converter's reported delay while it passes one, else 0
    pub alignment_milliseconds: f64,
    pub fault: String,
}

/// The GET /api/conditioning reply.
#[derive(Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ConditioningState {
    #[serde(rename = "fs")]
    pub frame_syncs: Vec<FrameSyncState>,
    pub cc: Vec<CcState>,
    #[serde(rename = "frc")]
    pub frame_rate_converter: FrameRateConverterState,
    pub links: Links,
    /// the corrector answers
    pub cc_up: bool,
    /// the converter answers
    #[serde(rename = "frc_up")]
    pub frame_rate_converter_up: bool,
    /// the corrector's CPU (Central Processing Unit) code now (status simd.level; "" when not known)
    pub simd_running: String,
    /// CC_READ_OFFSET_GRAINS for the corrector's next start: the most of the FRAME SYNCs' grains
    pub read_offset_grains: u32,
    /// the corrector was started with another read offset or SIMD (Single Instruction Multiple Data) code: it waits for a restart
    pub cc_restart: bool,
    /// an APPLY is running
    pub applying: bool,
    /// the last APPLY's error ("" = none)
    pub apply_fault: String,
    /// the installer gave a program that restarts the functions
    pub apply_available: bool,
}

/// A change to one unit (each key optional; a key the unit does not have is an error).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UnitSet {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bypass: Option<bool>,
    /// FRAME SYNC: house | input | freerun
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// FRAME SYNC 0-1000, FRAME RATE 40-200
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "delay_ms")]
    pub delay_milliseconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gain: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub black: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sat: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hue: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pedestal: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saturation: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gamut_clip: Option<bool>,
    /// COLOUR CORRECT: legal | extended | off
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    /// FRAME RATE: 23.98 … 60
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate: Option<String>,
    /// FRAME RATE: motion | blend | nearest
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// FRAME SYNC / COLOUR CORRECT: the corrector's channel 1-16
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cc_channel: Option<u32>,
}

impl UnitSet {
    /// Gives the keys that were sent. Why: each unit checks them against its own list.
    pub fn keys(&self) -> Vec<&'static str> {
        let all: [(&'static str, bool); 14] = [
            ("bypass", self.bypass.is_some()), ("reference", self.reference.is_some()), ("delay_ms", self.delay_milliseconds.is_some()),
            ("gain", self.gain.is_some()), ("black", self.black.is_some()), ("sat", self.sat.is_some()), ("hue", self.hue.is_some()),
            ("pedestal", self.pedestal.is_some()), ("saturation", self.saturation.is_some()), ("gamut_clip", self.gamut_clip.is_some()),
            ("clip", self.clip.is_some()), ("rate", self.rate.is_some()), ("mode", self.mode.is_some()), ("cc_channel", self.cc_channel.is_some()),
        ];
        all.into_iter().filter(|(_, sent)| *sent).map(|(key, _)| key).collect()
    }
}

/// New addresses of the functions, and the corrector's CPU code for its next start.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LinksSet {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "frc")]
    pub frame_rate_converter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub simd: Option<String>,
}

/// The POST /api/conditioning body.
///
/// - `{"unit": "fs1", "set": {"gain": 104}}` (units fs1 fs2 cc1 cc2 frame)
/// - `{"unit": "cc2", "name": "TRUCK"}`
/// - `{"links": {"cc": "http://10.0.0.5:8140"}}`
/// - `{"resend": true}`: send every unit again (after a function restarted)
/// - `{"apply": true}`: restart what waits for a start (apply.rs)
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConditioningPost {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set: Option<UnitSet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<LinksSet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resend: Option<bool>,
    /// restart the functions that wait for a start (the face asks twice before it sends this)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apply: Option<bool>,
}

/// A unit of the bucket. Why: a body names one; the engine works on its index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unit {
    FrameSync(usize),
    Cc(usize),
    FrameRateConverter,
}

/// Gives the unit named `name` (fs1 fs2 cc1 cc2 frame).
pub fn unit_of(name: &str) -> Option<Unit> {
    let name = name.to_lowercase();
    if name == "frc" {
        return Some(Unit::FrameRateConverter);
    }
    let number: usize = name.get(2..)?.parse().ok()?;
    match &name[..2] {
        "fs" if (1..=model::FRAME_SYNC_UNITS).contains(&number) => Some(Unit::FrameSync(number - 1)),
        "cc" if (1..=model::CC_UNITS).contains(&number) => Some(Unit::Cc(number - 1)),
        _ => None,
    }
}

/// The keys each kind of unit takes.
const FRAME_SYNC_KEYS: &[&str] = &["bypass", "reference", "delay_ms", "gain", "black", "sat", "hue", "cc_channel"];
const CC_KEYS: &[&str] = &["bypass", "gain", "pedestal", "saturation", "gamut_clip", "clip", "cc_channel"];
const FRAME_RATE_CONVERTER_KEYS: &[&str] = &["rate", "mode", "delay_ms"];

/// Reads a POST body whole, before anything changes. Errors: the field that is wrong.
pub fn parse(body_value: &serde_json::Value) -> Result<(ConditioningPost, Option<Unit>), String> {
    let body: ConditioningPost = serde_json::from_value(body_value.clone()).map_err(|error| error.to_string())?;
    let unit = match &body.unit {
        Some(unit_value) => Some(unit_of(unit_value).ok_or(format!("unit: {unit_value} is not fs1 | fs2 | cc1 | cc2 | frc"))?),
        None if body.set.is_some() || body.name.is_some() => return Err("unit: fs1 | fs2 | cc1 | cc2 | frc".into()),
        None => None,
    };
    if let (Some(set), Some(unit_value)) = (&body.set, unit) {
        let allowed = match unit_value {
            Unit::FrameSync(_) => FRAME_SYNC_KEYS,
            Unit::Cc(_) => CC_KEYS,
            Unit::FrameRateConverter => FRAME_RATE_CONVERTER_KEYS,
        };
        if let Some(key) = set.keys().into_iter().find(|key| !allowed.contains(key)) {
            return Err(format!("{key}: not a control of {}", body.unit.as_deref().unwrap_or("")));
        }
        let pick = |name: &str, body_value: &Option<String>, list: &[&str]| -> Result<(), String> {
            match body_value {
                Some(picked) if !list.contains(&picked.as_str()) => Err(format!("{name}: {picked} is not {}", list.join(" | "))),
                _ => Ok(()),
            }
        };
        pick("reference", &set.reference, model::REFERENCES)?;
        pick("clip", &set.clip, model::CLIPS)?;
        pick("rate", &set.rate, model::RATES)?;
        pick("mode", &set.mode, model::MODES)?;
        if let Some(channel) = set.cc_channel {
            if !(1..=16).contains(&channel) {
                return Err(format!("cc_channel: {channel} is not 1-16"));
            }
        }
    }
    if let Some(simd) = body.links.as_ref().and_then(|links| links.simd.as_ref()) {
        if !model::SIMDS.contains(&simd.as_str()) {
            return Err(format!("simd: {simd} is not {}", model::SIMDS.join(" | ")));
        }
    }
    Ok((body, unit))
}
