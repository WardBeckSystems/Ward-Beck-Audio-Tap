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

/// One RCP (Remote Control Panel). Why: CAM picks which camera its four modules paint.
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
    #[serde(rename = "n")]
    pub number: u32,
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
    #[serde(rename = "m_black")]
    pub master_black: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "m_gain")]
    pub master_gain: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gamma: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "shutter_hz")]
    pub shutter_hertz: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "r_gain")]
    pub red_gain: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "g_gain")]
    pub green_gain: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "b_gain")]
    pub blue_gain: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "r_black")]
    pub red_black: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "g_black")]
    pub green_black: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "b_black")]
    pub blue_black: Option<f64>,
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
        let numbers = [
            ("iris", self.iris), ("m_black", self.master_black), ("m_gain", self.master_gain), ("gamma", self.gamma),
            ("shutter_hz", self.shutter_hertz), ("r_gain", self.red_gain), ("g_gain", self.green_gain), ("b_gain", self.blue_gain),
            ("r_black", self.red_black), ("g_black", self.green_black), ("b_black", self.blue_black), ("saturation", self.saturation),
        ];
        let switches = [("bars", self.bars), ("gamut_clip", self.gamut_clip)];
        (numbers.into_iter().filter_map(|(key, value)| value.map(|value| (key, value))).collect(), switches.into_iter().filter_map(|(key, value)| value.map(|value| (key, value))).collect())
    }
}

/// A new link for a camera (each optional).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LinkSet {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visca: Option<String>,
    /// `standard`, `sony-brc-x400`, `sony-brc-x1000` or `sony-ilme-fr7`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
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
    #[serde(rename = "auto_wb")]
    pub auto_white_balance: Option<bool>,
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
pub fn parse(body_value: &serde_json::Value) -> Result<CcuPost, String> {
    let body: CcuPost = serde_json::from_value(body_value.clone()).map_err(|error| error.to_string())?;
    let needs_cam = body.set.is_some() || body.auto_white_balance.is_some() || body.scene.is_some() || body.name.is_some() || body.link.is_some() || body.resend.is_some();
    match body.cam {
        Some(camera) if !(1..=crate::model::CAMS as u32).contains(&camera) => return Err(format!("cam: {camera} is not 1-8")),
        None if needs_cam => return Err("cam: 1-8".into()),
        _ => {}
    }
    if let Some(scene) = body.scene {
        if !(1..=crate::model::SCENES as u32).contains(&scene) {
            return Err(format!("scene: {scene} is not 1-4"));
        }
    }
    if body.rcp.is_some() != body.pick.is_some() {
        return Err("rcp and pick go together".into());
    }
    if let Some(panel) = &body.rcp {
        if !crate::model::RCPS.contains(&panel.to_uppercase().as_str()) {
            return Err(format!("rcp: {panel} is not A | B"));
        }
    }
    if let Some(pick) = body.pick {
        if !(1..=crate::model::CAMS as u32).contains(&pick) {
            return Err(format!("pick: {pick} is not 1-8"));
        }
    }
    if let Some(name) = body.link.as_ref().and_then(|link| link.model.as_deref()) {
        if crate::head::Head::parse(name).is_none() {
            return Err(format!("model: {name} is not {}", crate::head::HEADS.map(crate::head::Head::name).join(" | ")));
        }
    }
    if let Some(channel) = body.link.as_ref().and_then(|link| link.cc_channel) {
        if !(1..=16).contains(&channel) {
            return Err(format!("cc_channel: {channel} is not 1-16"));
        }
    }
    Ok(body)
}
