// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Where each shading value goes: to the camera's head over VISCA (Video System Control Architecture), onto its flow through the mxl-color-corrector, or
//! nowhere yet (held in the Tap until a link can take it).
//!
//! Why: issue #194: "camera paint over its own protocol where it has one; else applied on the flow by
//! mxl-color-corrector". The rule, per control:
//!
//! Which controls a camera's head takes over VISCA depends on the model it is named as (head.rs). With no model named:
//!
//! | Control | VISCA (first) | colour corrector (else) |
//! |---|---|---|
//! | IRIS, SHUTTER | iris, shutter | — (a flow has no iris) |
//! | M.GAIN | gain | `gain` = 100 + M.GAIN % |
//! | M.BLACK | — | `pedestal` |
//! | R / B GAIN | R / B gain (WB manual) | `white.r` / `white.b` |
//! | G GAIN | — | `white.g` |
//! | R / G / B BLACK | — | `black.r` / `.g` / `.b` |
//! | SATURATION | colour gain | `saturation` |
//! | GAMUT CLIP | — | `rgb_clip` |
//! | GAMMA, BARS | — | — (held: no common VISCA command, none in the corrector 1.x) |
//! | AUTO WB | one-push WB | — |
//!
//! A named Sony model adds M.BLACK, GAMMA or BARS at the camera, or takes some away (head.rs).

use crate::head::Head;
use crate::model::{Link, Paint, CONTROLS, SWITCHES};
use crate::{http, visca};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{json, Map, Value};

/// Where one control goes. Why: the face dims a control that goes nowhere; the tooltip names the path.
#[derive(Serialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    /// to the camera's head over VISCA
    Visca,
    /// onto the flow through the mxl-color-corrector
    Cc,
    /// held in the Tap: no link takes it
    Held,
}

/// The head of a camera. Why: an unknown name in an edited ccu.json is taken as no model named.
fn head_of(link: &Link) -> Head {
    Head::parse(&link.model).unwrap_or(Head::Standard)
}
/// The controls the colour corrector applies on the flow. Why: the table above.
const CC_KEYS: &[&str] = &["m_gain", "m_black", "r_gain", "g_gain", "b_gain", "r_black", "g_black", "b_black", "saturation", "gamut_clip"];

/// Gives where control `key` of a camera with `link` goes. Why: VISCA first, then the corrector, else held.
pub fn via(key: &str, link: &Link) -> Via {
    if !link.visca.trim().is_empty() && head_of(link).takes(key) {
        Via::Visca
    } else if !link.cc.trim().is_empty() && CC_KEYS.contains(&key) {
        Via::Cc
    } else {
        Via::Held
    }
}

/// Every control key, numbers then switches. Why: a scene recall or a new link sends them all.
pub fn all_keys() -> Vec<&'static str> {
    CONTROLS.iter().map(|control| control.key).chain(SWITCHES.iter().map(|switch| switch.0)).collect()
}

/// What one change sends: the VISCA commands, in order, and the PATCH body of the corrector (None: nothing to it).
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub visca: Vec<Vec<u8>>,
    pub cc: Option<Value>,
}

/// Gives what to send for the controls `keys` of `paint` on `link`; `auto_white_balance` adds the one-push white balance.
///
/// Why: the API (Application Programming Interface) sends only what changed; a scene recall sends the whole paint. Pure, so the tests read the bytes and the
/// body without a camera.
pub fn plan(paint: &Paint, link: &Link, keys: &[&str], auto_white_balance: bool) -> Plan {
    let mut plan_out = Plan::default();
    let mut exposure_manual_sent = false;
    let mut white_balance_manual_sent = false;
    let mut cc = Map::new();
    let trim = |cc: &mut Map<String, Value>, group: &str, channel: &str, value: f64| {
        let group_entry = cc.entry(group.to_string()).or_insert_with(|| json!({}));
        group_entry[channel] = json!(value);
    };
    for key in keys {
        match via(key, link) {
            Via::Visca => {
                if matches!(*key, "iris" | "shutter_hz" | "m_gain") && !exposure_manual_sent {
                    exposure_manual_sent = true;
                    plan_out.visca.push(visca::exposure_manual());
                }
                if matches!(*key, "r_gain" | "b_gain") && !white_balance_manual_sent {
                    white_balance_manual_sent = true;
                    plan_out.visca.push(visca::white_balance_manual());
                }
                plan_out.visca.extend(head_of(link).command(key, paint));
            }
            Via::Cc => {
                let value = paint.get(key).unwrap_or(0.0);
                match *key {
                    "m_gain" => {
                        cc.insert("gain".into(), json!(100.0 + value));
                    }
                    "m_black" => {
                        cc.insert("pedestal".into(), json!(value));
                    }
                    "saturation" => {
                        cc.insert("saturation".into(), json!(value));
                    }
                    "gamut_clip" => {
                        cc.insert("rgb_clip".into(), json!(paint.gamut_clip));
                    }
                    other_key => {
                        let (channel, group) = other_key.split_once('_').unwrap_or(("r", "gain"));
                        trim(&mut cc, if group == "gain" { "white" } else { "black" }, channel, value);
                    }
                }
            }
            Via::Held => {}
        }
    }
    if auto_white_balance && !link.visca.trim().is_empty() {
        plan_out.visca.extend(head_of(link).auto_white_balance());
    }
    if !cc.is_empty() {
        plan_out.cc = Some(Value::Object(cc));
    }
    plan_out
}

/// Sends a plan to the camera and to the corrector. Gives the first error. Why: the API's background apply calls it.
pub fn send(link: &Link, plan: &Plan) -> Result<(), String> {
    let mut first_error = None;
    if !plan.visca.is_empty() {
        if let Err(error) = visca::send(link.visca.trim(), &plan.visca) {
            first_error = Some(error);
        }
    }
    if let Some(body) = &plan.cc {
        let url = http::join(link.cc.trim(), &format!("/api/v1/channels/{}/controls", link.cc_channel.max(1)));
        if let Err(error) = http::send("PATCH", &url, Some(body)) {
            first_error.get_or_insert(format!("COLOUR CORRECTOR: {error}"));
        }
    }
    first_error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera with VISCA paints IRIS at its head; without it, IRIS is held and M.GAIN goes to the corrector.
    #[test]
    fn visca_first_then_the_corrector() {
        let both = Link { visca: "10.0.0.20:52381".into(), cc: "http://127.0.0.1:8140".into(), cc_channel: 1, ..Link::default() };
        let cc_only = Link { visca: String::new(), ..both.clone() };
        assert_eq!(via("iris", &both), Via::Visca);
        assert_eq!(via("iris", &cc_only), Via::Held);
        assert_eq!(via("m_gain", &cc_only), Via::Cc);
        assert_eq!(via("g_gain", &both), Via::Cc);
        assert_eq!(via("gamma", &both), Via::Held);
        assert_eq!(via("m_black", &Link::default()), Via::Held);
        let named_camera = Link { model: "sony-brc-x400".into(), ..both.clone() };
        assert_eq!(via("gamma", &named_camera), Via::Visca);
        assert_eq!(via("bars", &named_camera), Via::Visca);
        assert_eq!(via("m_black", &named_camera), Via::Visca);
        assert_eq!(via("g_gain", &named_camera), Via::Cc);
    }

    /// The corrector's body: gain is 100 + M.GAIN, the trims grouped as white / black.
    #[test]
    fn corrector_body_maps_the_shading() {
        let link = Link { cc: "http://x".into(), cc_channel: 2, ..Link::default() };
        let paint = Paint { master_gain: 10.0, red_gain: 4.0, blue_black: -2.0, gamut_clip: true, ..Paint::default() };
        let plan = plan(&paint, &link, &["m_gain", "r_gain", "b_black", "gamut_clip", "iris"], false);
        assert!(plan.visca.is_empty());
        assert_eq!(plan.cc.unwrap(), json!({"gain": 110.0, "white": {"r": 4.0}, "black": {"b": -2.0}, "rgb_clip": true}));
    }

    /// VISCA: AE manual once before iris and gain, WB manual before R gain, auto WB last.
    #[test]
    fn visca_plan_puts_the_modes_first() {
        let link = Link { visca: "cam:1259".into(), ..Link::default() };
        let plan = plan(&Paint::default(), &link, &["iris", "m_gain", "r_gain"], true);
        assert_eq!(plan.visca[0], visca::exposure_manual());
        assert_eq!(plan.visca[1][3], 0x4B);
        assert_eq!(plan.visca[2][3], 0x4C);
        assert_eq!(plan.visca[3], visca::white_balance_manual());
        assert_eq!(plan.visca.last().unwrap()[3], 0x10);
        assert!(plan.cc.is_none());
    }
}
