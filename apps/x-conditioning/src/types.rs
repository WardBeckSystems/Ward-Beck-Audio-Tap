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
pub struct ChanLive {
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
pub struct FrcLive {
    /// input.state
    pub input_state: String,
    /// input.format, e.g. 1080i59.94
    pub input_format: String,
    /// output.format, e.g. 1920x1080p50
    pub output_format: String,
    /// converter.conversion, e.g. 1080i59.94 → 1080p50
    pub conversion: String,
    /// converter.mode_effective (blend without a GPU)
    pub mode_effective: String,
    /// converter.deinterlace: motion_adaptive, line_average or "" (progressive input)
    pub deinterlace: String,
    /// converter.delay_ms: the delay D that runs
    pub delay_ms: f64,
    /// converter.gpu ("" = none)
    pub gpu: String,
}

/// One FRAME SYNC in the reply.
#[derive(Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct FsState {
    pub unit: FrameSync,
    /// DELAY as the corrector's whole-grain read offset at its input's rate
    pub grains: u32,
    /// its channel as the corrector says it (none when the corrector does not answer)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<ChanLive>,
    /// the last send's error ("" = none)
    pub fault: String,
}

/// One COLOUR CORRECT in the reply.
#[derive(Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct CcState {
    pub unit: ColourCorrect,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<ChanLive>,
    pub fault: String,
}

/// The FRAME RATE in the reply.
#[derive(Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct FrcState {
    pub unit: FrameRate,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<FrcLive>,
    /// a setting changed that the converter takes only at its restart (FRC_OUTPUT_RATE, FRC_DELAY_MS)
    pub restart: bool,
    pub fault: String,
}

/// The GET /api/conditioning reply.
#[derive(Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct CondState {
    pub fs: Vec<FsState>,
    pub cc: Vec<CcState>,
    pub frc: FrcState,
    pub links: Links,
    /// the corrector answers
    pub cc_up: bool,
    /// the converter answers
    pub frc_up: bool,
    /// the corrector's CPU code now (status simd.level; "" when not known)
    pub simd_running: String,
    /// CC_READ_OFFSET_GRAINS for the corrector's next start: the most of the FRAME SYNCs' grains
    pub read_offset_grains: u32,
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
    pub delay_ms: Option<f64>,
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
            ("bypass", self.bypass.is_some()), ("reference", self.reference.is_some()), ("delay_ms", self.delay_ms.is_some()),
            ("gain", self.gain.is_some()), ("black", self.black.is_some()), ("sat", self.sat.is_some()), ("hue", self.hue.is_some()),
            ("pedestal", self.pedestal.is_some()), ("saturation", self.saturation.is_some()), ("gamut_clip", self.gamut_clip.is_some()),
            ("clip", self.clip.is_some()), ("rate", self.rate.is_some()), ("mode", self.mode.is_some()), ("cc_channel", self.cc_channel.is_some()),
        ];
        all.into_iter().filter(|(_, s)| *s).map(|(k, _)| k).collect()
    }
}

/// New addresses of the functions, and the corrector's CPU code for its next start.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LinksSet {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub simd: Option<String>,
}

/// The POST /api/conditioning body.
///
/// - `{"unit": "fs1", "set": {"gain": 104}}` (units fs1 fs2 cc1 cc2 frc)
/// - `{"unit": "cc2", "name": "TRUCK"}`
/// - `{"links": {"cc": "http://10.0.0.5:8140"}}`
/// - `{"resend": true}`: send every unit again (after a function restarted)
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CondPost {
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
}

/// A unit of the bucket. Why: a body names one; the engine works on its index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unit {
    Fs(usize),
    Cc(usize),
    Frc,
}

/// Gives the unit named `s` (fs1 fs2 cc1 cc2 frc).
pub fn unit_of(s: &str) -> Option<Unit> {
    let s = s.to_lowercase();
    if s == "frc" {
        return Some(Unit::Frc);
    }
    let n: usize = s.get(2..)?.parse().ok()?;
    match &s[..2] {
        "fs" if (1..=model::FS_UNITS).contains(&n) => Some(Unit::Fs(n - 1)),
        "cc" if (1..=model::CC_UNITS).contains(&n) => Some(Unit::Cc(n - 1)),
        _ => None,
    }
}

/// The keys each kind of unit takes.
const FS_KEYS: &[&str] = &["bypass", "reference", "delay_ms", "gain", "black", "sat", "hue", "cc_channel"];
const CC_KEYS: &[&str] = &["bypass", "gain", "pedestal", "saturation", "gamut_clip", "clip", "cc_channel"];
const FRC_KEYS: &[&str] = &["rate", "mode", "delay_ms"];

/// Reads a POST body whole, before anything changes. Errors: the field that is wrong.
pub fn parse(v: &serde_json::Value) -> Result<(CondPost, Option<Unit>), String> {
    let b: CondPost = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    let unit = match &b.unit {
        Some(u) => Some(unit_of(u).ok_or(format!("unit: {u} is not fs1 | fs2 | cc1 | cc2 | frc"))?),
        None if b.set.is_some() || b.name.is_some() => return Err("unit: fs1 | fs2 | cc1 | cc2 | frc".into()),
        None => None,
    };
    if let (Some(set), Some(u)) = (&b.set, unit) {
        let allowed = match u {
            Unit::Fs(_) => FS_KEYS,
            Unit::Cc(_) => CC_KEYS,
            Unit::Frc => FRC_KEYS,
        };
        if let Some(k) = set.keys().into_iter().find(|k| !allowed.contains(k)) {
            return Err(format!("{k}: not a control of {}", b.unit.as_deref().unwrap_or("")));
        }
        let pick = |name: &str, v: &Option<String>, list: &[&str]| -> Result<(), String> {
            match v {
                Some(x) if !list.contains(&x.as_str()) => Err(format!("{name}: {x} is not {}", list.join(" | "))),
                _ => Ok(()),
            }
        };
        pick("reference", &set.reference, model::REFERENCES)?;
        pick("clip", &set.clip, model::CLIPS)?;
        pick("rate", &set.rate, model::RATES)?;
        pick("mode", &set.mode, model::MODES)?;
        if let Some(ch) = set.cc_channel {
            if !(1..=16).contains(&ch) {
                return Err(format!("cc_channel: {ch} is not 1-16"));
            }
        }
    }
    if let Some(s) = b.links.as_ref().and_then(|l| l.simd.as_ref()) {
        if !model::SIMDS.contains(&s.as_str()) {
            return Err(format!("simd: {s} is not {}", model::SIMDS.join(" | ")));
        }
    }
    Ok((b, unit))
}
