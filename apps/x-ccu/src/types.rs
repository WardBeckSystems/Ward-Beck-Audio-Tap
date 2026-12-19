// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The typed GET /api/ccu reply and POST body (XTM.WBSps.ca#22: one typed state schema for the face and the crate).
//!
//! Why: the face's types come from these structs (schema/ccu.schema.json and ccu-post.schema.json, written by the
//! tests `schema_is_current` / `post_schema_is_current`), so a field renamed here fails the face's type check.

use crate::model::{Link, Paint};
use crate::route::Via;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The GET /api/ccu reply. Why: the face paints the two RCPs from it; the parameters read it.
#[derive(Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct CcuState {
    /// The two RCPs and the camera each paints.
    pub rcps: Vec<RcpState>,
    /// The eight cameras.
    pub cams: Vec<CamState>,
}

/// One RCP. Why: CAM picks which camera its four modules paint.
#[derive(Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct RcpState {
    /// "A" or "B"
    pub id: String,
    /// The camera it paints, 1-8.
    pub cam: u32,
}

/// One camera. Why: the RCP modules show its paint, where each control goes and its scenes.
#[derive(Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct CamState {
    /// 1-8
    pub n: u32,
    /// The yellow user label ("" = CAM n).
    pub name: String,
    pub paint: Paint,
    pub link: Link,
    /// SCENE 1-4: true when stored.
    pub scenes: Vec<bool>,
    /// Where each control goes now: visca, cc or held.
    pub via: BTreeMap<String, Via>,
    /// The last send's error ("" = none): a dot alarm on the face.
    pub fault: String,
}

/// The numbers and switches a POST may set (each optional: a key not sent is no change). Values are clamped.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PaintSet {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iris: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub m_black: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub m_gain: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gamma: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shutter_hz: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r_gain: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub g_gain: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub b_gain: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r_black: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub g_black: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub b_black: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saturation: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bars: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gamut_clip: Option<bool>,
}

impl PaintSet {
    /// Gives the (key, number) and (key, switch) pairs that were sent. Why: `apply` sets them one by one.
    pub fn pairs(&self) -> (Vec<(&'static str, f64)>, Vec<(&'static str, bool)>) {
        let n = [
            ("iris", self.iris), ("m_black", self.m_black), ("m_gain", self.m_gain), ("gamma", self.gamma),
            ("shutter_hz", self.shutter_hz), ("r_gain", self.r_gain), ("g_gain", self.g_gain), ("b_gain", self.b_gain),
            ("r_black", self.r_black), ("g_black", self.g_black), ("b_black", self.b_black), ("saturation", self.saturation),
        ];
        let s = [("bars", self.bars), ("gamut_clip", self.gamut_clip)];
        (n.into_iter().filter_map(|(k, v)| v.map(|v| (k, v))).collect(), s.into_iter().filter_map(|(k, v)| v.map(|v| (k, v))).collect())
    }
}

/// A new link for a camera (each optional).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LinkSet {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visca: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cc_channel: Option<u32>,
}

/// The POST /api/ccu body. Why: the face's knobs and keys and the IS-12 parameters send it.
///
/// - `{"cam": 1, "set": {"iris": 60}}`: paint (sent on at once)
/// - `{"cam": 1, "auto_wb": true}`: one-push white balance at the camera
/// - `{"cam": 1, "scene": 2, "store": true}` / `{"cam": 1, "scene": 2}`: SCENE store / recall
/// - `{"cam": 1, "name": "WIDE"}`: the yellow label
/// - `{"cam": 1, "link": {"visca": "10.0.0.20:52381", "cc": "http://127.0.0.1:8140", "cc_channel": 1}}`
/// - `{"rcp": "A", "pick": 3}`: RCP A paints camera 3
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CcuPost {
    /// The camera, 1-8 (for everything but `rcp`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cam: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set: Option<PaintSet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_wb: Option<bool>,
    /// SCENE 1-4: recall, or store with `store: true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkSet>,
    /// "A" or "B" with `pick`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rcp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pick: Option<u32>,
    /// true: send the whole paint again (after the camera or the corrector restarted).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resend: Option<bool>,
}

/// Reads a POST body whole, before anything changes. Errors: the field that is wrong.
///
/// Why: a bad key leaves the state as it was; an unknown key is an error, not a silent no-op.
pub fn parse(v: &serde_json::Value) -> Result<CcuPost, String> {
    let b: CcuPost = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    let needs_cam = b.set.is_some() || b.auto_wb.is_some() || b.scene.is_some() || b.name.is_some() || b.link.is_some() || b.resend.is_some();
    match b.cam {
        Some(c) if !(1..=crate::model::CAMS as u32).contains(&c) => return Err(format!("cam: {c} is not 1-8")),
        None if needs_cam => return Err("cam: 1-8".into()),
        _ => {}
    }
    if let Some(s) = b.scene {
        if !(1..=crate::model::SCENES as u32).contains(&s) {
            return Err(format!("scene: {s} is not 1-4"));
        }
    }
    if b.rcp.is_some() != b.pick.is_some() {
        return Err("rcp and pick go together".into());
    }
    if let Some(r) = &b.rcp {
        if !crate::model::RCPS.contains(&r.to_uppercase().as_str()) {
            return Err(format!("rcp: {r} is not A | B"));
        }
    }
    if let Some(p) = b.pick {
        if !(1..=crate::model::CAMS as u32).contains(&p) {
            return Err(format!("pick: {p} is not 1-8"));
        }
    }
    if let Some(ch) = b.link.as_ref().and_then(|l| l.cc_channel) {
        if !(1..=16).contains(&ch) {
            return Err(format!("cc_channel: {ch} is not 1-16"));
        }
    }
    Ok(b)
}
